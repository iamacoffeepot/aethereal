//! Pure-Rust WAV decoder, cubic resampler, WAV-backed convolution IR, SFZ parser, and `SampleBank` unit tests
//! (ADR-0073 §4).

use crate::engine::offline::{encode_wav_f32, encode_wav_pcm16};
use crate::engine::reverb::{ConvolverIr, PartitionedConvolver};
use crate::engine::sfz::{SampleBank, SampleLoadError, SampleTrigger, SfzParseError, parse_sfz, resolve_sample_path};
use crate::engine::wav::{DecodedAudio, WavDecodeError, decode_wav, resample_stereo};
use aethereal_data::{Str, text};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::TAU;

fn build_wav(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    for &(id, payload) in chunks {
        body.extend_from_slice(id);
        let size = u32::try_from(payload.len()).expect("test chunk fits in u32");
        body.extend_from_slice(&size.to_le_bytes());
        body.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            body.push(0);
        }
    }

    let riff_size = u32::try_from(4 + body.len()).expect("test RIFF fits in u32");
    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(&body);

    out
}

fn fmt_chunk(format_tag: u16, channels: u16, sample_rate_hertz: u32, bits_per_sample: u16) -> Vec<u8> {
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate_hertz * u32::from(block_align);
    let mut payload = Vec::with_capacity(16);
    payload.extend_from_slice(&format_tag.to_le_bytes());
    payload.extend_from_slice(&channels.to_le_bytes());
    payload.extend_from_slice(&sample_rate_hertz.to_le_bytes());
    payload.extend_from_slice(&byte_rate.to_le_bytes());
    payload.extend_from_slice(&block_align.to_le_bytes());
    payload.extend_from_slice(&bits_per_sample.to_le_bytes());

    payload
}

fn extensible_fmt_chunk(subformat_tag: u16, channels: u16, sample_rate_hertz: u32, bits_per_sample: u16) -> Vec<u8> {
    let mut payload = fmt_chunk(0xFFFE, channels, sample_rate_hertz, bits_per_sample);
    payload.extend_from_slice(&22_u16.to_le_bytes());
    payload.extend_from_slice(&bits_per_sample.to_le_bytes());
    payload.extend_from_slice(&3_u32.to_le_bytes());
    payload.extend_from_slice(&subformat_tag.to_le_bytes());
    payload.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71]);

    payload
}

#[test]
fn wav_round_trips_pcm16_and_ieee_f32_encoders() {
    // Catches sign, endianness, channel interleaving, or scaling drift between the WAV encoder and decoder.
    let interleaved = [0.0_f32, -0.5, 0.25, 0.75, -1.0, 0.99, 0.125, -0.125];

    let pcm16_bytes = encode_wav_pcm16(&interleaved, 48_000);
    let pcm16 = decode_wav(&pcm16_bytes).expect("PCM16 WAV decodes cleanly");
    assert_eq!(pcm16.sample_rate_hertz, 48_000);
    assert_eq!(pcm16.frame_count(), 4);
    for frame in 0..4 {
        assert!((pcm16.left[frame] - interleaved[frame * 2]).abs() < 2e-4);
        assert!((pcm16.right[frame] - interleaved[frame * 2 + 1]).abs() < 2e-4);
    }

    let f32_bytes = encode_wav_f32(&interleaved, 44_100);
    let f32_audio = decode_wav(&f32_bytes).expect("IEEE f32 WAV decodes cleanly");
    assert_eq!(f32_audio.sample_rate_hertz, 44_100);
    assert_eq!(f32_audio.left, vec![0.0, 0.25, -1.0, 0.125]);
    assert_eq!(f32_audio.right, vec![-0.5, 0.75, 0.99, -0.125]);
}

#[test]
fn wav_decodes_pcm8_pcm24_mono_upmix_junk_chunks_and_extensible_headers() {
    // Catches broken unsigned-8 offset, 24-bit sign extension, mono-to-stereo duplication, odd-byte chunk pad
    // skipping, multichannel stride handling, or WAVE_FORMAT_EXTENSIBLE subformat GUID parsing.
    let pcm8_fmt = fmt_chunk(1, 1, 22_050, 8);
    let pcm8_data = [0_u8, 128_u8, 255_u8];
    let odd_junk = b"12345";
    let list_chunk = b"INFOINAMTest";
    let pcm8_wav =
        build_wav(&[(b"JUNK", odd_junk), (b"fmt ", &pcm8_fmt), (b"LIST", list_chunk), (b"data", &pcm8_data)]);
    let decoded8 = decode_wav(&pcm8_wav).expect("PCM8 mono with JUNK/LIST chunks decodes cleanly");
    assert_eq!(decoded8.sample_rate_hertz, 22_050);
    assert_eq!(decoded8.left, decoded8.right);
    assert!((decoded8.left[0] + 1.0).abs() < 1e-6);
    assert!(decoded8.left[1].abs() < 1e-6);
    assert!((decoded8.left[2] - 127.0 / 128.0).abs() < 1e-6);

    let pcm24_fmt = extensible_fmt_chunk(1, 3, 96_000, 24);
    let mut pcm24_data = Vec::new();
    // Frame 0: L = +4_194_304 (+0.5), R = -4_194_304 (-0.5), Ch2 = ignored (+0.25)
    pcm24_data.extend_from_slice(&4_194_304_i32.to_le_bytes()[..3]);
    pcm24_data.extend_from_slice(&(-4_194_304_i32).to_le_bytes()[..3]);
    pcm24_data.extend_from_slice(&2_097_152_i32.to_le_bytes()[..3]);
    // Frame 1: L = -8_388_608 (-1.0), R = 0, Ch2 = ignored
    pcm24_data.extend_from_slice(&(-8_388_608_i32).to_le_bytes()[..3]);
    pcm24_data.extend_from_slice(&0_i32.to_le_bytes()[..3]);
    pcm24_data.extend_from_slice(&0_i32.to_le_bytes()[..3]);

    let pcm24_wav = build_wav(&[(b"fmt ", &pcm24_fmt), (b"data", &pcm24_data)]);
    let decoded24 = decode_wav(&pcm24_wav).expect("extensible 3-channel PCM24 decodes cleanly");
    assert_eq!(decoded24.sample_rate_hertz, 96_000);
    assert_eq!(decoded24.frame_count(), 2);
    assert!((decoded24.left[0] - 0.5).abs() < 1e-6);
    assert!((decoded24.right[0] + 0.5).abs() < 1e-6);
    assert!((decoded24.left[1] + 1.0).abs() < 1e-6);
    assert!(decoded24.right[1].abs() < 1e-6);

    let ext_f32_fmt = extensible_fmt_chunk(3, 2, 48_000, 32);
    let mut ext_f32_data = Vec::new();
    ext_f32_data.extend_from_slice(&0.375_f32.to_le_bytes());
    ext_f32_data.extend_from_slice(&(-0.625_f32).to_le_bytes());
    let ext_f32_wav = build_wav(&[(b"fmt ", &ext_f32_fmt), (b"data", &ext_f32_data)]);
    let decoded_ext_f32 = decode_wav(&ext_f32_wav).expect("extensible IEEE f32 decodes cleanly");
    assert_eq!(decoded_ext_f32.left, vec![0.375]);
    assert_eq!(decoded_ext_f32.right, vec![-0.625]);
}

#[test]
fn wav_rejects_corrupt_and_truncated_inputs_without_panicking() {
    // Catches out-of-bounds slices, arithmetic overflows, or invalid metadata acceptance on malformed WAV files.
    assert_eq!(decode_wav(b""), Err(WavDecodeError::InvalidHeader));
    assert_eq!(decode_wav(b"RIFF\x04\x00\x00\x00NOPE"), Err(WavDecodeError::InvalidHeader));

    let valid = encode_wav_pcm16(&[0.5, -0.5, 0.25, -0.25], 48_000);
    for truncate_len in 0..valid.len() {
        let _ = decode_wav(&valid[..truncate_len]);
    }
    assert_eq!(decode_wav(&valid[..valid.len() - 1]), Err(WavDecodeError::TruncatedChunk));

    let bad_rate_fmt = fmt_chunk(1, 2, 500_000, 16);
    let bad_rate_wav = build_wav(&[(b"fmt ", &bad_rate_fmt), (b"data", &[0_u8; 8])]);
    assert_eq!(decode_wav(&bad_rate_wav), Err(WavDecodeError::InvalidSampleRate(500_000)));

    let zero_chan_fmt = fmt_chunk(1, 0, 48_000, 16);
    let zero_chan_wav = build_wav(&[(b"fmt ", &zero_chan_fmt), (b"data", &[0_u8; 8])]);
    assert_eq!(decode_wav(&zero_chan_wav), Err(WavDecodeError::InvalidChannelCount(0)));

    let empty_data_fmt = fmt_chunk(1, 2, 48_000, 16);
    let empty_data_wav = build_wav(&[(b"fmt ", &empty_data_fmt), (b"data", &[])]);
    assert_eq!(decode_wav(&empty_data_wav), Err(WavDecodeError::EmptyAudio));

    let unsupported_fmt = fmt_chunk(6, 2, 48_000, 16);
    let unsupported_wav = build_wav(&[(b"fmt ", &unsupported_fmt), (b"data", &[0_u8; 8])]);
    assert_eq!(decode_wav(&unsupported_wav), Err(WavDecodeError::UnsupportedFormatTag(6)));
}

#[test]
fn cubic_resampler_preserves_length_ratio_and_linear_ramp() {
    // Catches wrong output frame counts or Catmull-Rom polynomial coefficient bugs during sample-rate conversion.
    let source = DecodedAudio {
        sample_rate_hertz: 24_000,
        left: (0_u16..240).map(|index| f32::from(index) / 240.0).collect(),
        right: vec![0.42; 240],
    };

    let same = resample_stereo(&source, 24_000);
    assert_eq!(same, source);

    let upsampled = resample_stereo(&source, 48_000);
    assert_eq!(upsampled.sample_rate_hertz, 48_000);
    assert_eq!(upsampled.frame_count(), 480);
    for frame in 4_u16..470 {
        let expected_left = (f32::from(frame) * 0.5) / 240.0;
        let idx = usize::from(frame);
        assert!((upsampled.left[idx] - expected_left).abs() < 1e-4, "left ramp mismatch at frame {frame}");
        assert!((upsampled.right[idx] - 0.42).abs() < 1e-5, "right DC mismatch at frame {frame}");
    }
}

#[test]
#[allow(clippy::cast_possible_truncation)]
fn convolver_ir_from_wav_bytes_matches_time_domain_impulse_and_respects_partition_cap() {
    // Catches broken WAV-to-IR decoding, resampling, unit-energy normalization, or partition-cap truncation in
    // `ConvolverIr::from_wav_bytes`.
    let mut impulse_interleaved = vec![0.0_f32; 64 * 2];
    impulse_interleaved[0] = 0.8;
    impulse_interleaved[1] = 0.4;
    impulse_interleaved[10 * 2] = 0.25;
    impulse_interleaved[10 * 2 + 1] = -0.5;
    let wav_bytes = encode_wav_f32(&impulse_interleaved, 48_000);

    let ir = Arc::new(
        ConvolverIr::from_wav_bytes(&wav_bytes, 48_000, 32, 4).expect("WAV IR decodes and partitions cleanly"),
    );
    assert_eq!(ir.sample_rate_hertz(), 48_000);
    assert_eq!(ir.partition_count(), 2);

    let mut convolver = PartitionedConvolver::new(48_000, 32, 4);
    let _ = convolver.swap_ir(Some(ir));

    let mut left = vec![0.0_f32; 96];
    let mut right = vec![0.0_f32; 96];
    left[0] = 1.0;
    right[0] = 1.0;
    convolver.process_stereo(&mut left, &mut right, 0.0);

    // Uniform partitioned convolution introduces one partition (32 frames) of block latency; `from_wav_bytes` scales
    // both channels by `1.0 / max(energy_left, energy_right)` (`energy_left = sqrt(0.8^2 + 0.25^2)`).
    let expected_scale = (1.0 / (0.8_f64 * 0.8 + 0.25 * 0.25).sqrt()) as f32;
    assert!((left[32] - 0.8 * expected_scale).abs() < 1e-4);
    assert!((right[32] - 0.4 * expected_scale).abs() < 1e-4);
    assert!((left[42] - 0.25 * expected_scale).abs() < 1e-4);
    assert!((right[42] + 0.5 * expected_scale).abs() < 1e-4);

    let capped = ConvolverIr::from_wav_bytes(&wav_bytes, 48_000, 32, 1).expect("capped WAV IR builds cleanly");
    assert_eq!(capped.partition_count(), 1);
}

fn channel_l2_energy(samples: &[f32]) -> f64 {
    samples.iter().map(|&sample| f64::from(sample) * f64::from(sample)).sum::<f64>().sqrt()
}

#[allow(clippy::cast_precision_loss)]
fn channel_rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }

    (samples.iter().map(|&sample| f64::from(sample) * f64::from(sample)).sum::<f64>() / samples.len() as f64).sqrt()
}

#[test]
#[allow(clippy::cast_precision_loss)]
fn convolver_ir_from_wav_bytes_normalizes_hall_ir_to_unit_energy_without_clipping() {
    // Catches peak-normalized real-world hall IR WAV files injecting +20..+28 dB of unintended wet convolution gain.
    let sample_rate_hertz = 48_000_u32;
    let hall_frames = 72_000_usize;
    let partition_frames = 512_usize;
    let max_partitions = 160_usize;

    let mut raw_left = Vec::with_capacity(hall_frames);
    let mut raw_right = Vec::with_capacity(hall_frames);
    let mut state_left = 0x1234_5678_9ABC_DEF1_u64;
    let mut state_right = 0xCAFE_BABE_DEAD_BEEF_u64;
    let mut peak = 0.0_f32;
    for frame in 0..hall_frames {
        state_left = state_left.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        state_right = state_right.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let noise_left = ((state_left >> 40) as f32 / (1_u32 << 24) as f32) * 2.0 - 1.0;
        let noise_right = ((state_right >> 40) as f32 / (1_u32 << 24) as f32) * 2.0 - 1.0;
        let envelope = (-6.9078 * frame as f32 / hall_frames as f32).exp();
        let left_sample = noise_left * envelope;
        let right_sample = noise_right * envelope;
        peak = peak.max(left_sample.abs()).max(right_sample.abs());
        raw_left.push(left_sample);
        raw_right.push(right_sample);
    }

    let peak_scale = 0.7 / peak;
    let mut interleaved = Vec::with_capacity(hall_frames * 2);
    for frame in 0..hall_frames {
        raw_left[frame] *= peak_scale;
        raw_right[frame] *= peak_scale;
        interleaved.push(raw_left[frame]);
        interleaved.push(raw_right[frame]);
    }
    let raw_max_energy = channel_l2_energy(&raw_left).max(channel_l2_energy(&raw_right));
    assert!(raw_max_energy > 10.0, "test fixture hall IR must exceed 10.0 raw energy, got {raw_max_energy}");

    let wav_bytes = encode_wav_pcm16(&interleaved, sample_rate_hertz);
    let ir = Arc::new(
        ConvolverIr::from_wav_bytes(&wav_bytes, sample_rate_hertz, partition_frames, max_partitions)
            .expect("hall IR WAV decodes and partitions cleanly"),
    );

    let mut convolver = PartitionedConvolver::new(sample_rate_hertz, partition_frames, max_partitions);
    let _ = convolver.swap_ir(Some(ir));

    // Verify recovered impulse response energy is unit-normalized.
    let probe_frames = hall_frames + partition_frames * 2;
    let mut ir_left = vec![0.0_f32; probe_frames];
    let mut ir_right = vec![0.0_f32; probe_frames];
    ir_left[0] = 1.0;
    ir_right[0] = 1.0;
    convolver.process_stereo(&mut ir_left, &mut ir_right, 0.0);
    let normalized_energy = channel_l2_energy(&ir_left).max(channel_l2_energy(&ir_right));
    assert!(
        (normalized_energy - 1.0).abs() < 1e-3,
        "decoded hall IR must normalize to unit L2 energy, got {normalized_energy}"
    );

    // Convolve a steady multi-harmonic piano chord and verify bounded, unity-calibrated wet output.
    convolver.reset_state();
    let signal_frames = 16_384_usize;
    let mut wet_left = Vec::with_capacity(signal_frames);
    let mut wet_right = Vec::with_capacity(signal_frames);
    for frame in 0..signal_frames {
        let time_seconds = frame as f32 / sample_rate_hertz as f32;
        let chord = 0.14 * (TAU * 261.63 * time_seconds).sin()
            + 0.12 * (TAU * 329.63 * time_seconds).sin()
            + 0.12 * (TAU * 392.00 * time_seconds).sin()
            + 0.08 * (TAU * 523.25 * time_seconds).sin();
        wet_left.push(chord);
        wet_right.push(chord);
    }
    let dry_rms = channel_rms(&wet_left);
    convolver.process_stereo(&mut wet_left, &mut wet_right, 0.0);

    let mut wet_peak = 0.0_f32;
    for (&left_sample, &right_sample) in wet_left.iter().zip(&wet_right) {
        assert!(left_sample.is_finite() && right_sample.is_finite(), "hall convolution output must stay finite");
        wet_peak = wet_peak.max(left_sample.abs()).max(right_sample.abs());
    }
    let wet_rms = channel_rms(&wet_left[4_096..]).max(channel_rms(&wet_right[4_096..]));
    assert!(wet_peak < 1.0, "unit-energy hall IR must not clip wet chord output (wet_peak={wet_peak})");
    assert!(
        wet_rms > dry_rms * 0.25 && wet_rms < dry_rms * 2.5,
        "wet hall RMS must remain unity-calibrated relative to dry RMS (wet_rms={wet_rms}, dry_rms={dry_rms})"
    );
}

#[test]
fn convolver_ir_from_wav_bytes_keeps_unit_dirac_unity_and_silent_ir_zero() {
    // Catches unit-Dirac gain drift, uncalibrated quiet IRs, or division-by-zero NaNs on silent WAV IRs.
    let partition_frames = 32_usize;

    let mut dirac = vec![0.0_f32; 64 * 2];
    dirac[0] = 1.0;
    dirac[1] = 1.0;
    let dirac_wav = encode_wav_f32(&dirac, 48_000);
    let dirac_ir = Arc::new(
        ConvolverIr::from_wav_bytes(&dirac_wav, 48_000, partition_frames, 4).expect("unit Dirac WAV loads cleanly"),
    );

    let mut convolver = PartitionedConvolver::new(48_000, partition_frames, 4);
    let _ = convolver.swap_ir(Some(dirac_ir));
    let mut left = vec![0.0_f32; 96];
    let mut right = vec![0.0_f32; 96];
    left[0] = 1.0;
    right[0] = 1.0;
    convolver.process_stereo(&mut left, &mut right, 0.0);
    assert!((left[partition_frames] - 1.0).abs() < 1e-5);
    assert!((right[partition_frames] - 1.0).abs() < 1e-5);
    for frame in 0..left.len() {
        if frame != partition_frames {
            assert!(left[frame].abs() < 1e-5 && right[frame].abs() < 1e-5);
        }
    }

    // Quiet -18 dB impulse calibrates to the same 0 dB unity reference as a full-scale Dirac.
    let mut quiet = vec![0.0_f32; 64 * 2];
    quiet[0] = 0.125;
    quiet[1] = 0.125;
    let quiet_wav = encode_wav_f32(&quiet, 48_000);
    let quiet_ir = Arc::new(
        ConvolverIr::from_wav_bytes(&quiet_wav, 48_000, partition_frames, 4).expect("quiet WAV IR loads cleanly"),
    );
    let _ = convolver.swap_ir(Some(quiet_ir));
    let mut quiet_left = vec![0.0_f32; 96];
    let mut quiet_right = vec![0.0_f32; 96];
    quiet_left[0] = 1.0;
    quiet_right[0] = 1.0;
    convolver.process_stereo(&mut quiet_left, &mut quiet_right, 0.0);
    assert!((quiet_left[partition_frames] - 1.0).abs() < 1e-5);
    assert!((quiet_right[partition_frames] - 1.0).abs() < 1e-5);

    // All-zero silent WAV IR stays strictly silent with zero NaNs or infinities.
    let silent = vec![0.0_f32; 64 * 2];
    let silent_wav = encode_wav_f32(&silent, 48_000);
    let silent_ir = Arc::new(
        ConvolverIr::from_wav_bytes(&silent_wav, 48_000, partition_frames, 4).expect("silent WAV IR loads cleanly"),
    );
    let _ = convolver.swap_ir(Some(silent_ir));
    let mut out_left = vec![0.5_f32; 96];
    let mut out_right = vec![-0.5_f32; 96];
    convolver.process_stereo(&mut out_left, &mut out_right, 0.0);
    for (&left_sample, &right_sample) in out_left.iter().zip(&out_right) {
        assert!(left_sample.is_finite() && right_sample.is_finite());
        assert_eq!(left_sample, 0.0);
        assert_eq!(right_sample, 0.0);
    }
}

#[test]
fn convolver_ir_from_wav_bytes_preserves_stereo_balance_ratio() {
    // Catches independent per-channel normalization destroying the left/right stereo balance of an asymmetric IR.
    let partition_frames = 32_usize;
    let tap_frames = [0_usize, 3, 7, 11, 15, 19, 23, 27];
    let mut asymmetric = vec![0.0_f32; 64 * 2];
    for &tap in &tap_frames {
        asymmetric[tap * 2] = 0.5;
        asymmetric[tap * 2 + 1] = 0.25;
    }
    let wav_bytes = encode_wav_f32(&asymmetric, 48_000);
    let ir = Arc::new(
        ConvolverIr::from_wav_bytes(&wav_bytes, 48_000, partition_frames, 4).expect("asymmetric WAV IR loads cleanly"),
    );

    let mut convolver = PartitionedConvolver::new(48_000, partition_frames, 4);
    let _ = convolver.swap_ir(Some(ir));
    let mut left = vec![0.0_f32; 96];
    let mut right = vec![0.0_f32; 96];
    left[0] = 1.0;
    right[0] = 1.0;
    convolver.process_stereo(&mut left, &mut right, 0.0);

    let left_energy = channel_l2_energy(&left);
    let right_energy = channel_l2_energy(&right);
    assert!((left_energy - 1.0).abs() < 1e-4, "dominant left channel must normalize to 1.0, got {left_energy}");
    assert!(
        (right_energy - 0.5).abs() < 1e-4,
        "subordinate right channel must preserve 2:1 balance (0.5), got {right_energy}"
    );
    for &tap in &tap_frames {
        let idx = partition_frames + tap;
        let ratio = left[idx] / right[idx];
        assert!((ratio - 2.0).abs() < 1e-4, "stereo balance ratio must remain 2.0 at tap {tap}, got {ratio}");
    }
}

#[test]
fn sfz_parser_resolves_inheritance_note_names_spaces_and_unknown_opcodes() {
    // Catches broken `<global>` -> `<group>` -> `<region>` scoping, note-name math, spaces in sample filenames,
    // comment stripping, or failures on forward-compatible unknown opcodes.
    let sfz = "\
        // Studio piano fixture\n\
        <control>\n\
        default_path=Samples\\Grand Piano\\\n\
        \n\
        <global> ampeg_attack=0.002 ampeg_release=0.45 amp_veltrack=90 unknown_global=123\n\
        \n\
        <group> lovel=0 hivel=63 volume=-3.5 group=1 off_by=2\n\
        <region> key=c4 sample=C4 Soft Layer 1.wav pan=-20 tune=5.5 custom_op=abc\n\
        <region> lokey=a0 hikey=f#3 pitch_keycenter=bb3 sample=Bass Layer.wav offset=12 end=64\n\
        \n\
        <group> trigger=release locc64=64 hicc64=127 ampeg_release=0.25\n\
        <region> lokey=c-1 hikey=g9 pitch_keycenter=c8 sample=Pedal Down Release.wav\n\
    ";

    let doc = parse_sfz(sfz).expect("valid SFZ parses cleanly");
    assert_eq!(doc.default_path.as_str(), "Samples\\Grand Piano\\");
    assert_eq!(doc.regions.len(), 3);

    let r0 = &doc.regions[0];
    assert_eq!(r0.sample_path.as_str(), "C4 Soft Layer 1.wav");
    assert_eq!((r0.region.low_key_midi, r0.region.high_key_midi, r0.region.root_key_midi), (60, 60, 60));
    assert_eq!((r0.region.low_velocity, r0.region.high_velocity), (0, 63));
    assert_eq!(r0.region.amp_velocity_track_percent, 90.0);
    assert_eq!(r0.region.attack_seconds, 0.002);
    assert_eq!(r0.region.release_seconds, 0.45);
    assert_eq!(r0.region.volume_decibels, -3.5);
    assert_eq!(r0.region.pan_percent, -20.0);
    assert_eq!(r0.region.tune_cents, 5.5);
    assert_eq!(r0.region.choke_group, Some(1));
    assert_eq!(r0.region.off_by_group, Some(2));

    let r1 = &doc.regions[1];
    assert_eq!((r1.region.low_key_midi, r1.region.high_key_midi, r1.region.root_key_midi), (21, 54, 58));
    assert_eq!((r1.offset_frames, r1.end_frame), (12, Some(64)));

    // Second `<group>` must reset the first group's `lovel`/`hivel`/`volume`/`group` back to `<global>`.
    let r2 = &doc.regions[2];
    assert_eq!((r2.region.low_key_midi, r2.region.high_key_midi, r2.region.root_key_midi), (0, 127, 108));
    assert_eq!((r2.region.low_velocity, r2.region.high_velocity), (0, 127));
    assert_eq!(r2.region.volume_decibels, 0.0);
    assert_eq!(r2.region.choke_group, None);
    assert_eq!(r2.region.trigger, SampleTrigger::Release);
    assert_eq!((r2.region.low_sustain_cc, r2.region.high_sustain_cc), (64, 127));
    assert_eq!(r2.region.release_seconds, 0.25);

    assert!(matches!(parse_sfz("<region> key=c4"), Err(SfzParseError::MissingSample { .. })));
    assert!(matches!(parse_sfz("<region> key=z9 sample=a.wav"), Err(SfzParseError::InvalidOpcodeValue { .. })));
}

#[test]
fn sample_path_resolution_normalizes_separators_and_rejects_traversal() {
    // Catches directory traversal (`..`) or absolute path escapes when resolving SFZ sample paths.
    let resolved = resolve_sample_path("Samples\\Grand Piano\\", "Soft\\C4 v1.wav").expect("relative path resolves");
    assert_eq!(resolved.as_str(), "Samples/Grand Piano/Soft/C4 v1.wav");

    assert!(matches!(resolve_sample_path("Samples/", "../secret.wav"), Err(SampleLoadError::InvalidPath(_))));
    assert!(matches!(resolve_sample_path("../outside/", "C4.wav"), Err(SampleLoadError::InvalidPath(_))));
    assert!(matches!(resolve_sample_path("", "/etc/passwd"), Err(SampleLoadError::InvalidPath(_))));
    assert!(matches!(resolve_sample_path("", "C:\\Windows\\beep.wav"), Err(SampleLoadError::InvalidPath(_))));
}

#[test]
fn sample_bank_deduplicates_buffers_and_selects_regions_across_all_filters() {
    // Catches duplicate PCM loading, inaccurate memory accounting, or missed velocity/pedal/release/round-robin
    // filters in zero-allocation `SampleBank::select_regions`.
    let wav_48k = encode_wav_pcm16(&[0.5, -0.5, 0.25, -0.25, 0.125, -0.125, 0.0, 0.0], 48_000);
    let wav_24k = encode_wav_pcm16(&[0.2, 0.2, 0.1, 0.1], 24_000);

    let sfz = "\
        <control> default_path=Piano\\\n\
        <region> key=c4 lovel=1 hivel=63 lorand=0.0 hirand=0.5 sample=C4 Soft.wav\n\
        <region> key=c4 lovel=1 hivel=63 lorand=0.5 hirand=1.0 sample=C4 Soft.wav\n\
        <region> key=c4 lovel=64 hivel=127 locc64=0 hicc64=63 sample=C4 Loud.wav\n\
        <region> key=c4 lovel=64 hivel=127 locc64=64 hicc64=127 sample=C4 Loud.wav\n\
        <region> key=c4 trigger=release sample=C4 Soft.wav\n\
    ";

    let mut load_calls = 0_usize;
    let bank = SampleBank::from_sfz(text!("studio-grand"), sfz, 48_000, |path| {
        load_calls += 1;
        match path {
            "Piano/C4 Soft.wav" => Ok(wav_48k.clone()),
            "Piano/C4 Loud.wav" => Ok(wav_24k.clone()),
            other => Err(SampleLoadError::AssetRead { path: Str::copy_str(other), reason: text!("missing") }),
        }
    })
    .expect("SFZ bank loads cleanly");

    assert_eq!(load_calls, 2, "identical resolved sample paths must load and decode only once");
    assert_eq!(bank.buffers.len(), 2);
    assert_eq!(bank.regions.len(), 5);
    assert_eq!(bank.velocity_layers, 2);
    // Buffer 0: 4 stereo frames (8 f32 = 32 bytes); Buffer 1: 2 frames @ 24 kHz resampled to 4 frames @ 48 kHz (32 bytes).
    assert_eq!(bank.buffers[0].frame_count(), 4);
    assert_eq!(bank.buffers[1].frame_count(), 4);
    assert_eq!(bank.memory_bytes, 64);

    let mut matched = [0_usize; 8];

    // Soft attack, round-robin lower half vs upper half (including exact boundary 0.5 and 1.0).
    let count = bank.select_regions(SampleTrigger::Attack, 60, 40, 0, 0.25, &mut matched);
    assert_eq!(&matched[..count], &[0]);
    let count = bank.select_regions(SampleTrigger::Attack, 60, 40, 0, 0.5, &mut matched);
    assert_eq!(&matched[..count], &[1]);
    let count = bank.select_regions(SampleTrigger::Attack, 60, 40, 0, 1.0, &mut matched);
    assert_eq!(&matched[..count], &[1]);

    // Loud attack with sustain pedal up (CC64=0) vs down (CC64=127).
    let count = bank.select_regions(SampleTrigger::Attack, 60, 110, 0, 0.1, &mut matched);
    assert_eq!(&matched[..count], &[2]);
    let count = bank.select_regions(SampleTrigger::Attack, 60, 110, 127, 0.1, &mut matched);
    assert_eq!(&matched[..count], &[3]);

    // Release trigger on C4.
    let count = bank.select_regions(SampleTrigger::Release, 60, 100, 0, 0.0, &mut matched);
    assert_eq!(&matched[..count], &[4]);

    // Non-matching key returns zero hits.
    let count = bank.select_regions(SampleTrigger::Attack, 61, 100, 0, 0.0, &mut matched);
    assert_eq!(count, 0);
}
