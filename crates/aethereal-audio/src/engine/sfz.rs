//! Pure-Rust `#![forbid(unsafe_code)]` SFZ instrument parser and immutable zero-allocation-queryable [`SampleBank`]
//! (ADR-0073 §4).

use crate::engine::wav::{MAX_WAV_SAMPLE_RATE_HERTZ, WavDecodeError, decode_wav, resample_stereo};
use aethereal_data::Str;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt::{self, Display, Formatter};

/// Whether a sample region fires on key strike or key release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SampleTrigger {
    /// Triggered on note strike (SFZ `trigger=attack`, the default).
    #[default]
    Attack,
    /// Triggered on key/damper release (SFZ `trigger=release`).
    Release,
}

/// Immutable decoded stereo PCM buffer shared across one or more SFZ regions.
#[derive(Debug, Clone)]
pub struct SampleBuffer {
    /// Left channel PCM samples at the owning [`SampleBank`] sample rate.
    pub left: Arc<[f32]>,
    /// Right channel PCM samples at the owning [`SampleBank`] sample rate.
    pub right: Arc<[f32]>,
}

impl SampleBuffer {
    /// Number of stereo sample frames stored in this buffer.
    #[must_use]
    pub fn frame_count(&self) -> usize {
        self.left.len().min(self.right.len())
    }

    /// Resident PCM payload footprint in bytes across both stereo channels.
    #[must_use]
    pub fn memory_bytes(&self) -> u64 {
        let total_samples = self.left.len().saturating_add(self.right.len()) as u64;

        total_samples.saturating_mul(4)
    }
}

/// Resolved, immutable SFZ playback region ready for zero-allocation audio-thread lookup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleRegion {
    /// Index into [`SampleBank::buffers`].
    pub buffer_index: usize,
    /// Inclusive start frame offset inside the referenced buffer.
    pub start_frame: usize,
    /// Exclusive end frame inside the referenced buffer.
    pub end_frame: usize,
    /// Inclusive lowest MIDI key (`0..=127`).
    pub low_key_midi: u8,
    /// Inclusive highest MIDI key (`0..=127`).
    pub high_key_midi: u8,
    /// Unity-pitch MIDI root key (`0..=127`).
    pub root_key_midi: u8,
    /// Inclusive lowest MIDI velocity (`0..=127`).
    pub low_velocity: u8,
    /// Inclusive highest MIDI velocity (`0..=127`).
    pub high_velocity: u8,
    /// Velocity-to-amplitude tracking percentage (`-100.0..=100.0`, default `100.0`).
    pub amp_velocity_track_percent: f32,
    /// Attack or release trigger mode.
    pub trigger: SampleTrigger,
    /// Inclusive lower bound for round-robin random draw (`0.0..=1.0`).
    pub low_random: f32,
    /// Exclusive upper bound for round-robin random draw (`0.0..=1.0`, inclusive when `1.0`).
    pub high_random: f32,
    /// Inclusive lower bound for sustain pedal CC64 (`0..=127`).
    pub low_sustain_cc: u8,
    /// Inclusive upper bound for sustain pedal CC64 (`0..=127`).
    pub high_sustain_cc: u8,
    /// Amplitude envelope attack time in seconds.
    pub attack_seconds: f32,
    /// Amplitude envelope release time in seconds.
    pub release_seconds: f32,
    /// Region gain offset in decibels.
    pub volume_decibels: f32,
    /// Stereo pan offset in percent (`-100.0..=100.0`).
    pub pan_percent: f32,
    /// Fine pitch tuning offset in cents.
    pub tune_cents: f32,
    /// Optional choke group identifier (`group=`).
    pub choke_group: Option<u32>,
    /// Optional choke group whose trigger silences this voice (`off_by=`).
    pub off_by_group: Option<u32>,
}

impl Default for SampleRegion {
    fn default() -> Self {
        Self {
            buffer_index: 0,
            start_frame: 0,
            end_frame: 0,
            low_key_midi: 0,
            high_key_midi: 127,
            root_key_midi: 60,
            low_velocity: 0,
            high_velocity: 127,
            amp_velocity_track_percent: 100.0,
            trigger: SampleTrigger::Attack,
            low_random: 0.0,
            high_random: 1.0,
            low_sustain_cc: 0,
            high_sustain_cc: 127,
            attack_seconds: 0.0,
            release_seconds: 0.0,
            volume_decibels: 0.0,
            pan_percent: 0.0,
            tune_cents: 0.0,
            choke_group: None,
            off_by_group: None,
        }
    }
}

/// Errors returned while parsing an SFZ text definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SfzParseError {
    /// A `<header>` lacked a closing `>` on the same line.
    UnterminatedHeader {
        /// 1-based line number in the SFZ source.
        line: usize,
    },
    /// A token outside a `<header>` did not form a valid `opcode=value` assignment.
    MalformedOpcode {
        /// 1-based line number in the SFZ source.
        line: usize,
    },
    /// A recognized SFZ opcode carried an out-of-range or unparseable value.
    InvalidOpcodeValue {
        /// 1-based line number in the SFZ source.
        line: usize,
        /// Opcode name.
        opcode: Str,
        /// Unparseable raw value.
        value: Str,
    },
    /// A `<region>` finished without an effective `sample=` path.
    MissingSample {
        /// 1-based line number where the region began.
        line: usize,
    },
}

impl Display for SfzParseError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnterminatedHeader { line } => write!(formatter, "unterminated SFZ header at line {line}"),
            Self::MalformedOpcode { line } => write!(formatter, "malformed SFZ opcode at line {line}"),
            Self::InvalidOpcodeValue { line, opcode, value } => {
                write!(formatter, "invalid SFZ value `{value}` for opcode `{opcode}` at line {line}")
            }
            Self::MissingSample { line } => write!(formatter, "SFZ region at line {line} has no sample opcode"),
        }
    }
}

impl Error for SfzParseError {}

/// Errors returned when loading an SFZ instrument into a [`SampleBank`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleLoadError {
    /// SFZ source failed to parse.
    Parse(SfzParseError),
    /// Resolved sample path is empty, absolute, or attempts `..` parent traversal.
    InvalidPath(Str),
    /// Caller-supplied asset loader failed to read a sample file.
    AssetRead {
        /// Normalized relative sample path that failed to load.
        path: Str,
        /// Human-readable error reason from the loader.
        reason: Str,
    },
    /// Decoded sample bytes were not valid RIFF/WAVE PCM audio.
    Decode {
        /// Normalized relative sample path of the invalid file.
        path: Str,
        /// Underlying WAV decoder error.
        error: WavDecodeError,
    },
    /// Target output sample rate is zero or exceeds [`MAX_WAV_SAMPLE_RATE_HERTZ`].
    InvalidSampleRate(u32),
    /// Parsed SFZ document declared zero regions.
    EmptyBank,
}

impl Display for SampleLoadError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(formatter, "SFZ parse error: {error}"),
            Self::InvalidPath(path) => write!(formatter, "invalid SFZ sample path `{path}`"),
            Self::AssetRead { path, reason } => write!(formatter, "failed to read sample `{path}`: {reason}"),
            Self::Decode { path, error } => write!(formatter, "failed to decode WAV `{path}`: {error}"),
            Self::InvalidSampleRate(rate) => write!(formatter, "invalid target sample rate {rate} Hz"),
            Self::EmptyBank => write!(formatter, "SFZ document declared zero regions"),
        }
    }
}

impl Error for SampleLoadError {}

impl From<SfzParseError> for SampleLoadError {
    fn from(error: SfzParseError) -> Self {
        Self::Parse(error)
    }
}

/// Parsed SFZ region specification with `<global>` and `<group>` inheritance applied.
#[derive(Debug, Clone, PartialEq)]
pub struct SfzRegionSpec {
    /// Raw `sample=` path declared on or inherited by this region.
    pub sample_path: Str,
    /// Source-rate sample start offset in frames (`offset=`).
    pub offset_frames: usize,
    /// Optional source-rate exclusive end frame (`end=`).
    pub end_frame: Option<usize>,
    /// Playback parameters resolved from SFZ opcodes (with buffer/frame bounds populated in [`SampleBank::from_sfz`]).
    pub region: SampleRegion,
}

impl Default for SfzRegionSpec {
    fn default() -> Self {
        Self { sample_path: Str::from_static(""), offset_frames: 0, end_frame: None, region: SampleRegion::default() }
    }
}

/// Parsed SFZ instrument document prior to sample decoding.
#[derive(Debug, Clone, PartialEq)]
pub struct SfzDocument {
    /// Optional `default_path` prefix declared under `<control>`.
    pub default_path: Str,
    /// Flattened `<region>` specifications with `<global>` and `<group>` inheritance resolved.
    pub regions: Vec<SfzRegionSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveSection {
    None,
    Control,
    Global,
    Group,
    Region { start_line: usize },
    Ignored,
}

/// Parses an SFZ instrument definition into an [`SfzDocument`].
///
/// Strips `//` line comments, resolves `<control>` (`default_path`), `<global>` → `<group>` → `<region>` inheritance,
/// preserves spaces inside `sample=` and `default_path=` values, parses numeric and named MIDI notes (`c-1`..`g9`),
/// and ignores unrecognized opcodes and headers for SFZ forward-compatibility.
pub fn parse_sfz(source: &str) -> Result<SfzDocument, SfzParseError> {
    let mut default_path = Str::from_static("");
    let mut global_spec = SfzRegionSpec::default();
    let mut group_spec = global_spec.clone();
    let mut current_region: Option<SfzRegionSpec> = None;
    let mut section = ActiveSection::None;
    let mut regions = Vec::new();

    for (line_index, raw_line) in source.lines().enumerate() {
        let line_number = line_index + 1;
        let line = match raw_line.split_once("//") {
            Some((head, _)) => head,
            None => raw_line,
        };

        let mut cursor = 0_usize;
        let bytes = line.as_bytes();
        while cursor < bytes.len() {
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor >= bytes.len() {
                break;
            }

            if bytes[cursor] == b'<' {
                let header_start = cursor + 1;
                let Some(rel_close) = line[header_start..].find('>') else {
                    return Err(SfzParseError::UnterminatedHeader { line: line_number });
                };
                let header_name = line[header_start..header_start + rel_close].trim();
                cursor = header_start + rel_close + 1;

                flush_region(&mut current_region, section, &mut regions)?;
                section =
                    enter_section(header_name, line_number, &mut global_spec, &mut group_spec, &mut current_region);
                continue;
            }

            let (opcode, value, next_cursor) = parse_opcode_pair(line, cursor, line_number)?;
            cursor = next_cursor;

            match section {
                ActiveSection::Control => {
                    if opcode.eq_ignore_ascii_case("default_path") {
                        default_path = Str::copy_str(value);
                    }
                }
                ActiveSection::Global => {
                    apply_opcode(&mut global_spec, opcode, value, line_number)?;
                    group_spec = global_spec.clone();
                }
                ActiveSection::Group => {
                    apply_opcode(&mut group_spec, opcode, value, line_number)?;
                }
                ActiveSection::Region { .. } => {
                    if let Some(region) = current_region.as_mut() {
                        apply_opcode(region, opcode, value, line_number)?;
                    }
                }
                ActiveSection::None | ActiveSection::Ignored => {}
            }
        }
    }

    flush_region(&mut current_region, section, &mut regions)?;

    Ok(SfzDocument { default_path, regions })
}

fn enter_section(
    header_name: &str,
    line_number: usize,
    global_spec: &mut SfzRegionSpec,
    group_spec: &mut SfzRegionSpec,
    current_region: &mut Option<SfzRegionSpec>,
) -> ActiveSection {
    if header_name.eq_ignore_ascii_case("control") {
        ActiveSection::Control
    } else if header_name.eq_ignore_ascii_case("global") {
        *global_spec = SfzRegionSpec::default();
        *group_spec = global_spec.clone();
        ActiveSection::Global
    } else if header_name.eq_ignore_ascii_case("group") {
        *group_spec = global_spec.clone();
        ActiveSection::Group
    } else if header_name.eq_ignore_ascii_case("region") {
        *current_region = Some(group_spec.clone());
        ActiveSection::Region { start_line: line_number }
    } else {
        ActiveSection::Ignored
    }
}

fn flush_region(
    current_region: &mut Option<SfzRegionSpec>,
    section: ActiveSection,
    regions: &mut Vec<SfzRegionSpec>,
) -> Result<(), SfzParseError> {
    let Some(region) = current_region.take() else {
        return Ok(());
    };
    if region.sample_path.is_empty() {
        let start_line = match section {
            ActiveSection::Region { start_line } => start_line,
            _ => 1,
        };
        return Err(SfzParseError::MissingSample { line: start_line });
    }
    regions.push(region);

    Ok(())
}

fn parse_opcode_pair(line: &str, start: usize, line_number: usize) -> Result<(&str, &str, usize), SfzParseError> {
    let rest = &line[start..];
    let Some(eq_rel) = rest.find('=') else {
        return Err(SfzParseError::MalformedOpcode { line: line_number });
    };

    let opcode = &rest[..eq_rel];
    let opcode_invalid = opcode.is_empty() || opcode.bytes().any(|byte| byte.is_ascii_whitespace() || byte == b'<');
    if opcode_invalid {
        return Err(SfzParseError::MalformedOpcode { line: line_number });
    }

    let value_start = start + eq_rel + 1;
    let value_rest = &line[value_start..];
    let value_len = find_value_end(value_rest);
    let value = value_rest[..value_len].trim_end();

    Ok((opcode, value, value_start + value_len))
}

fn find_value_end(rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let mut index = 0_usize;

    while index < bytes.len() {
        if bytes[index] == b'<' {
            return index;
        }
        if bytes[index].is_ascii_whitespace() {
            let mut next = index;
            while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                next += 1;
            }
            if next >= bytes.len() || bytes[next] == b'<' || starts_with_opcode_assignment(&bytes[next..]) {
                return index;
            }
            index = next;
            continue;
        }
        index += 1;
    }

    bytes.len()
}

fn starts_with_opcode_assignment(bytes: &[u8]) -> bool {
    let Some(&first) = bytes.first() else {
        return false;
    };
    let valid_start = first.is_ascii_alphabetic() || first == b'_';
    if !valid_start {
        return false;
    }

    let mut index = 1_usize;
    while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
        index += 1;
    }

    bytes.get(index) == Some(&b'=')
}

fn apply_opcode(spec: &mut SfzRegionSpec, opcode: &str, value: &str, line: usize) -> Result<(), SfzParseError> {
    let invalid =
        || SfzParseError::InvalidOpcodeValue { line, opcode: Str::copy_str(opcode), value: Str::copy_str(value) };

    if opcode.eq_ignore_ascii_case("sample") {
        spec.sample_path = Str::copy_str(value.trim());
    } else if opcode.eq_ignore_ascii_case("key") {
        let note = parse_midi_note(value).ok_or_else(invalid)?;
        spec.region.low_key_midi = note;
        spec.region.high_key_midi = note;
        spec.region.root_key_midi = note;
    } else if opcode.eq_ignore_ascii_case("lokey") {
        spec.region.low_key_midi = parse_midi_note(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("hikey") {
        spec.region.high_key_midi = parse_midi_note(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("pitch_keycenter") {
        spec.region.root_key_midi = parse_midi_note(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("lovel") {
        spec.region.low_velocity = parse_midi_u7(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("hivel") {
        spec.region.high_velocity = parse_midi_u7(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("amp_veltrack") {
        spec.region.amp_velocity_track_percent = parse_finite_f32(value).ok_or_else(invalid)?.clamp(-100.0, 100.0);
    } else if opcode.eq_ignore_ascii_case("trigger") {
        spec.region.trigger = parse_trigger(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("lorand") {
        spec.region.low_random = parse_unit_f32(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("hirand") {
        spec.region.high_random = parse_unit_f32(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("locc64") {
        spec.region.low_sustain_cc = parse_midi_u7(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("hicc64") {
        spec.region.high_sustain_cc = parse_midi_u7(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("ampeg_attack") {
        spec.region.attack_seconds = parse_non_negative_f32(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("ampeg_release") {
        spec.region.release_seconds = parse_non_negative_f32(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("volume") {
        spec.region.volume_decibels = parse_finite_f32(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("pan") {
        spec.region.pan_percent = parse_finite_f32(value).ok_or_else(invalid)?.clamp(-100.0, 100.0);
    } else if opcode.eq_ignore_ascii_case("tune") {
        spec.region.tune_cents = parse_finite_f32(value).ok_or_else(invalid)?;
    } else if opcode.eq_ignore_ascii_case("group") {
        spec.region.choke_group = parse_optional_group(value).map_err(|()| invalid())?;
    } else if opcode.eq_ignore_ascii_case("off_by") {
        spec.region.off_by_group = parse_optional_group(value).map_err(|()| invalid())?;
    } else if opcode.eq_ignore_ascii_case("offset") {
        spec.offset_frames = value.trim().parse::<usize>().map_err(|_| invalid())?;
    } else if opcode.eq_ignore_ascii_case("end") {
        spec.end_frame = Some(value.trim().parse::<usize>().map_err(|_| invalid())?);
    }

    Ok(())
}

fn parse_midi_note(raw: &str) -> Option<u8> {
    let trimmed = raw.trim();
    if let Ok(numeric) = trimmed.parse::<u8>() {
        return (numeric <= 127).then_some(numeric);
    }

    let bytes = trimmed.as_bytes();
    let &letter = bytes.first()?;
    let base_semitone: i16 = match letter.to_ascii_lowercase() {
        b'c' => 0,
        b'd' => 2,
        b'e' => 4,
        b'f' => 5,
        b'g' => 7,
        b'a' => 9,
        b'b' => 11,
        _ => return None,
    };

    let (accidental, octave_start): (i16, usize) = match bytes.get(1).map(u8::to_ascii_lowercase) {
        Some(b'#') => (1, 2),
        Some(b'b') => (-1, 2),
        _ => (0, 1),
    };

    let octave_str = trimmed.get(octave_start..)?;
    let octave = octave_str.parse::<i16>().ok()?;
    let midi = (octave + 1).checked_mul(12)?.checked_add(base_semitone + accidental)?;
    let note = u8::try_from(midi).ok()?;

    (note <= 127).then_some(note)
}

fn parse_midi_u7(raw: &str) -> Option<u8> {
    let value = raw.trim().parse::<u8>().ok()?;

    (value <= 127).then_some(value)
}

fn parse_finite_f32(raw: &str) -> Option<f32> {
    let value = raw.trim().parse::<f32>().ok()?;

    value.is_finite().then_some(value)
}

fn parse_non_negative_f32(raw: &str) -> Option<f32> {
    let value = parse_finite_f32(raw)?;

    (value >= 0.0).then_some(value)
}

fn parse_unit_f32(raw: &str) -> Option<f32> {
    let value = parse_finite_f32(raw)?;

    (0.0..=1.0).contains(&value).then_some(value)
}

fn parse_trigger(raw: &str) -> Option<SampleTrigger> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("attack") {
        Some(SampleTrigger::Attack)
    } else if trimmed.eq_ignore_ascii_case("release") {
        Some(SampleTrigger::Release)
    } else {
        None
    }
}

fn parse_optional_group(raw: &str) -> Result<Option<u32>, ()> {
    let value = raw.trim().parse::<u32>().map_err(|_| ())?;
    if value == 0 {
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

/// Joins an SFZ `default_path` prefix and `sample` path, normalizes `\` separators to `/`, and rejects empty paths,
/// absolute paths, and `..` parent-directory traversal segments.
pub fn resolve_sample_path(default_path: &str, sample_path: &str) -> Result<Str, SampleLoadError> {
    let trimmed_default = default_path.trim();
    let trimmed_sample = sample_path.trim();
    if trimmed_sample.is_empty() {
        return Err(SampleLoadError::InvalidPath(Str::from_static("")));
    }

    if is_absolute_path(trimmed_default) {
        return Err(SampleLoadError::InvalidPath(Str::copy_str(trimmed_default)));
    }
    if is_absolute_path(trimmed_sample) {
        return Err(SampleLoadError::InvalidPath(Str::copy_str(trimmed_sample)));
    }

    let mut normalized = String::with_capacity(trimmed_default.len() + trimmed_sample.len() + 1);
    for segment in [trimmed_default, trimmed_sample] {
        for part in segment.split(['/', '\\']) {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                return Err(SampleLoadError::InvalidPath(Str::copy_str(trimmed_sample)));
            }
            if !normalized.is_empty() {
                normalized.push('/');
            }
            normalized.push_str(part);
        }
    }

    if normalized.is_empty() {
        return Err(SampleLoadError::InvalidPath(Str::copy_str(trimmed_sample)));
    }

    Ok(Str::copy_str(&normalized))
}

fn is_absolute_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let starts_with_sep = matches!(bytes.first(), Some(b'/' | b'\\'));
    let has_drive_prefix = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';

    starts_with_sep || has_drive_prefix
}

/// Immutable, pre-decoded multi-sample instrument bank shared with the real-time audio thread via `Arc<SampleBank>`.
#[derive(Debug, Clone)]
pub struct SampleBank {
    /// Human-readable bank name.
    pub name: Str,
    /// Sample rate in hertz of every decoded buffer in [`Self::buffers`].
    pub sample_rate_hertz: u32,
    /// Deduplicated stereo PCM sample buffers referenced by [`SampleRegion::buffer_index`].
    pub buffers: Vec<SampleBuffer>,
    /// Flat immutable table of resolved SFZ regions queried without allocation on the audio thread.
    pub regions: Vec<SampleRegion>,
    /// Distinct velocity layers across the bank's regions.
    pub velocity_layers: u8,
    /// Resident PCM memory footprint in bytes across [`Self::buffers`].
    pub memory_bytes: u64,
}

impl SampleBank {
    /// Creates an empty placeholder bank carrying summary metadata (useful for bridge/retirement tests).
    #[must_use]
    pub const fn empty_placeholder(name: Str, sample_rate_hertz: u32, velocity_layers: u8, memory_bytes: u64) -> Self {
        Self { name, sample_rate_hertz, buffers: Vec::new(), regions: Vec::new(), velocity_layers, memory_bytes }
    }

    /// Parses `sfz_source`, loads and decodes each unique referenced WAV sample via `load_file`, resamples to
    /// `target_sample_rate_hertz`, and builds an immutable [`SampleBank`] off the audio thread.
    pub fn from_sfz(
        name: Str,
        sfz_source: &str,
        target_sample_rate_hertz: u32,
        load_file: impl FnMut(&str) -> Result<Vec<u8>, SampleLoadError>,
    ) -> Result<Self, SampleLoadError> {
        let document = parse_sfz(sfz_source)?;

        Self::from_document(name, &document, target_sample_rate_hertz, load_file)
    }

    /// Loads and decodes each unique referenced WAV sample in `document` via `load_file`, resamples to
    /// `target_sample_rate_hertz`, and builds an immutable [`SampleBank`] off the audio thread.
    pub fn from_document(
        name: Str,
        document: &SfzDocument,
        target_sample_rate_hertz: u32,
        mut load_file: impl FnMut(&str) -> Result<Vec<u8>, SampleLoadError>,
    ) -> Result<Self, SampleLoadError> {
        let rate_invalid = target_sample_rate_hertz == 0 || target_sample_rate_hertz > MAX_WAV_SAMPLE_RATE_HERTZ;
        if rate_invalid {
            return Err(SampleLoadError::InvalidSampleRate(target_sample_rate_hertz));
        }

        if document.regions.is_empty() {
            return Err(SampleLoadError::EmptyBank);
        }

        let mut loaded_paths: BTreeMap<Str, (usize, u32)> = BTreeMap::new();
        let mut buffers: Vec<SampleBuffer> = Vec::new();
        let mut regions: Vec<SampleRegion> = Vec::with_capacity(document.regions.len());
        let mut memory_bytes = 0_u64;

        for spec in &document.regions {
            let resolved_path = resolve_sample_path(document.default_path.as_str(), spec.sample_path.as_str())?;
            let (buffer_index, source_sample_rate_hertz) =
                if let Some(existing) = loaded_paths.get(&resolved_path).copied() {
                    existing
                } else {
                    let raw_bytes = load_file(resolved_path.as_str())?;
                    let decoded = decode_wav(&raw_bytes)
                        .map_err(|error| SampleLoadError::Decode { path: resolved_path.clone(), error })?;
                    let source_rate = decoded.sample_rate_hertz;
                    let resampled = resample_stereo(&decoded, target_sample_rate_hertz);
                    let buffer = SampleBuffer { left: Arc::from(resampled.left), right: Arc::from(resampled.right) };
                    let buffer_idx = buffers.len();
                    memory_bytes = memory_bytes.saturating_add(buffer.memory_bytes());
                    buffers.push(buffer);
                    loaded_paths.insert(resolved_path, (buffer_idx, source_rate));
                    (buffer_idx, source_rate)
                };

            let buffer_frames = buffers[buffer_index].frame_count();
            let start_frame = scale_frame_index(spec.offset_frames, source_sample_rate_hertz, target_sample_rate_hertz)
                .min(buffer_frames);
            let end_frame = spec.end_frame.map_or(buffer_frames, |raw_end| {
                scale_frame_index(raw_end, source_sample_rate_hertz, target_sample_rate_hertz)
                    .min(buffer_frames)
                    .max(start_frame)
            });

            regions.push(SampleRegion { buffer_index, start_frame, end_frame, ..spec.region });
        }

        let velocity_layers = count_velocity_layers(&regions);

        Ok(Self { name, sample_rate_hertz: target_sample_rate_hertz, buffers, regions, velocity_layers, memory_bytes })
    }

    /// Writes the indices of all matching [`SampleRegion`] entries into caller-provided `out_indices` with zero heap
    /// allocation, returning the number of matched indices written.
    #[must_use]
    pub fn select_regions(
        &self,
        trigger: SampleTrigger,
        pitch_midi: u8,
        velocity_midi: u8,
        sustain_cc: u8,
        random_unit: f32,
        out_indices: &mut [usize],
    ) -> usize {
        if out_indices.is_empty() {
            return 0;
        }

        let random = if random_unit.is_finite() {
            random_unit.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let mut written = 0_usize;
        for (index, region) in self.regions.iter().enumerate() {
            if !region_matches(region, trigger, pitch_midi, velocity_midi, sustain_cc, random) {
                continue;
            }
            out_indices[written] = index;
            written += 1;
            if written == out_indices.len() {
                break;
            }
        }

        written
    }
}

#[inline]
fn region_matches(
    region: &SampleRegion,
    trigger: SampleTrigger,
    pitch_midi: u8,
    velocity_midi: u8,
    sustain_cc: u8,
    random: f32,
) -> bool {
    let playable = region.end_frame > region.start_frame;
    let trigger_ok = region.trigger == trigger;
    let key_ok = pitch_midi >= region.low_key_midi && pitch_midi <= region.high_key_midi;
    let velocity_ok = velocity_midi >= region.low_velocity && velocity_midi <= region.high_velocity;
    let sustain_ok = sustain_cc >= region.low_sustain_cc && sustain_cc <= region.high_sustain_cc;
    let random_high_ok = random < region.high_random || (region.high_random >= 1.0 && random <= 1.0);
    let random_ok = random >= region.low_random && random_high_ok;

    playable && trigger_ok && key_ok && velocity_ok && sustain_ok && random_ok
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn scale_frame_index(frame: usize, source_rate_hertz: u32, target_rate_hertz: u32) -> usize {
    if frame == 0 || source_rate_hertz == target_rate_hertz || source_rate_hertz == 0 {
        return frame;
    }

    ((frame as f64) * f64::from(target_rate_hertz) / f64::from(source_rate_hertz)).round() as usize
}

fn count_velocity_layers(regions: &[SampleRegion]) -> u8 {
    let mut attack_layers: BTreeSet<(u8, u8)> = BTreeSet::new();
    let mut all_layers: BTreeSet<(u8, u8)> = BTreeSet::new();

    for region in regions {
        let range = (region.low_velocity, region.high_velocity);
        all_layers.insert(range);
        if region.trigger == SampleTrigger::Attack {
            attack_layers.insert(range);
        }
    }

    let count = if attack_layers.is_empty() {
        all_layers.len()
    } else {
        attack_layers.len()
    };

    u8::try_from(count).unwrap_or(u8::MAX).max(1)
}
