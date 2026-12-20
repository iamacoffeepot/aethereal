//! What `capture_frame` does to a frame's pixels: cut to its crop, shrunk in linear light, and written as a PNG
//! (ADR-0043).

use crate::readback::Region;
use core::array;

/// The size an image `width` by `height` is sent at: as it is when its longer side is at most `longest`, and never
/// enlarged; else shrunk to keep its shape, its longer side `longest` and its shorter at least one pixel.
#[must_use]
pub fn sent_size(width: u32, height: u32, longest: u32) -> (u32, u32) {
    let longer = width.max(height);
    if longer <= longest {
        return (width, height);
    }
    let scaled = |side: u32| {
        let rounded = (u64::from(side) * u64::from(longest) + u64::from(longer) / 2) / u64::from(longer);
        u32::try_from(rounded).unwrap_or(longest).max(1)
    };

    (scaled(width), scaled(height))
}

/// The RGB bytes of `region` of `pixels`, a frame's RGBA rows `frame_width` wide, row by row from its top: the alpha
/// dropped, as a frame's alpha is how its pass left it, not what its window shows.
#[must_use]
pub fn cut(pixels: &[u8], frame_width: u32, region: Region) -> Vec<u8> {
    let (row, left, across) = (frame_width as usize * 4, region.x as usize * 4, region.width as usize * 4);
    let mut rgb = vec![0; region.width as usize * region.height as usize * 3];
    let lines = pixels.chunks_exact(row).skip(region.y as usize).take(region.height as usize);
    for (line, out) in lines.zip(rgb.chunks_exact_mut(region.width as usize * 3)) {
        let cut = line.get(left..left + across).unwrap_or_default();
        for (pixel, out) in cut.chunks_exact(4).zip(out.chunks_exact_mut(3)) {
            out.copy_from_slice(&pixel[..3]);
        }
    }

    rgb
}

/// The top of the scale linear light is held on while shrinking: sixteen bits, fine enough that every byte of sRGB,
/// the darkest too, keeps a light of its own.
const LIGHT_TOP: u32 = 65_535;

/// The bits of fraction a line's mean keeps between the two passes of a shrink, so the second does not round the
/// first's means to whole steps of light.
const MEAN_BITS: u32 = 8;

/// `region` of `pixels`, a frame's RGBA rows `frame_width` wide, shrunk to `to_width` by `to_height`, each no larger,
/// as RGB: each pixel the mean, in linear light, of the pixels it covers, each weighted by how much of it is covered,
/// so a thin bright line on a dark ground keeps its brightness rather than darkening as an average of encoded values
/// would. A region of its own size is cut as it is.
///
/// It reads each pixel of the region once, straight from the frame, in whole-number light read from tables, so an
/// unoptimized build shrinks a 5K frame in a fraction of a second: across each line into one row of means, which is
/// added at once into the one or two rows of the image the line covers.
#[must_use]
pub fn shrunk(pixels: &[u8], frame_width: u32, region: Region, to_width: u32, to_height: u32) -> Vec<u8> {
    let is_same = region.width == to_width && region.height == to_height;
    if is_same {
        return cut(pixels, frame_width, region);
    }
    let linear: [u32; 256] = array::from_fn(|byte| lit(decoded(u8::try_from(byte).unwrap_or(u8::MAX))));
    let encoding: Vec<u8> = (0..=LIGHT_TOP).map(|light| encoded(f64::from(light) / f64::from(LIGHT_TOP))).collect();
    let across = spans(region.width, to_width);
    let down = covers(region.height, to_height);
    let (row, left, out_row) = (frame_width as usize * 4, region.x as usize * 4, to_width as usize * 3);

    let mut means = vec![0_u32; out_row];
    let mut sums = vec![0_u64; out_row * to_height as usize];
    let lines = pixels.chunks_exact(row).skip(region.y as usize).take(region.height as usize);
    for (line, covered) in lines.zip(&down) {
        let line = line.get(left..left + region.width as usize * 4).unwrap_or_default();
        for (span, mean) in across.iter().zip(means.chunks_exact_mut(3)) {
            let (mut red, mut green, mut blue) = (0_u64, 0_u64, 0_u64);
            let mut at = span.first * 4;
            for &share in &span.shares {
                red += u64::from(linear[usize::from(line[at])]) * share;
                green += u64::from(linear[usize::from(line[at + 1])]) * share;
                blue += u64::from(linear[usize::from(line[at + 2])]) * share;
                at += 4;
            }
            // Each sum is at most the top of light times the line's width, so its mean, with its fraction, fits.
            #[allow(clippy::cast_possible_truncation)]
            let line_mean = |sum: u64| ((sum << MEAN_BITS) / u64::from(region.width)) as u32;
            mean.copy_from_slice(&[line_mean(red), line_mean(green), line_mean(blue)]);
        }
        for &(out, share) in covered {
            let into = &mut sums[out * out_row..(out + 1) * out_row];
            for (sum, &mean) in into.iter_mut().zip(&means) {
                *sum += u64::from(mean) * share;
            }
        }
    }

    // Every image pixel's shares of lines sum to the region's height, so the mean of its sums is a light on the scale.
    let whole = u64::from(region.height) << MEAN_BITS;
    sums.iter()
        .map(|&sum| {
            let light = usize::try_from((sum + whole / 2) / whole).unwrap_or(usize::MAX);
            encoding.get(light).copied().unwrap_or(u8::MAX)
        })
        .collect()
}

/// One pixel of a shrunk line: the first pixel of the frame's line it covers, and the share of each it covers from
/// there, in units of `1 / to` of a pixel of the line, so each share is a whole number and a pixel's shares sum to the
/// line's length.
struct Span {
    first: usize,
    shares: Vec<u64>,
}

/// For each of `to` pixels across a line of `from`, the pixels of the line it covers and the share of each: pixel `at`
/// of the line spans `[at * to, (at + 1) * to)` and pixel `out` of the result `[out * from, (out + 1) * from)`, in
/// units of `1 / to` of a pixel of the line, so every overlap is a whole number of them.
fn spans(from: u32, to: u32) -> Vec<Span> {
    let (from, to) = (u64::from(from), u64::from(to));
    (0..to)
        .map(|out| {
            let (start, end) = (out * from, (out + 1) * from);
            let (first, last) = (start / to, end.div_ceil(to));
            let shares = (first..last).map(|at| end.min((at + 1) * to) - start.max(at * to)).collect();
            Span { first: usize::try_from(first).unwrap_or(usize::MAX), shares }
        })
        .collect()
}

/// For each of `from` lines of a region shrunk to `to` lines, the lines of the result it covers and its share of each,
/// in the units of [`spans`]: a line is no taller than a line of the result, so it covers one or two.
fn covers(from: u32, to: u32) -> Vec<Vec<(usize, u64)>> {
    let mut covered = vec![Vec::new(); from as usize];
    for (out, span) in spans(from, to).into_iter().enumerate() {
        for (at, share) in (span.first..).zip(span.shares) {
            if let Some(line) = covered.get_mut(at) {
                line.push((out, share));
            }
        }
    }

    covered
}

/// The light a byte of sRGB stands for, from zero to one.
fn decoded(byte: u8) -> f64 {
    let encoded = f64::from(byte) / 255.0;
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// `light`, from zero to one, on the whole-number scale up to [`LIGHT_TOP`].
fn lit(light: f64) -> u32 {
    // Clamped to between zero and the top, so the rounded value fits.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let lit = (light.clamp(0.0, 1.0) * f64::from(LIGHT_TOP)).round() as u32;

    lit
}

/// The byte of sRGB that stands for `light`, from zero to one.
fn encoded(light: f64) -> u8 {
    let light = light.clamp(0.0, 1.0);
    let encoded = if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055f64.mul_add(light.powf(1.0 / 2.4), -0.055)
    };
    // Clamped to between zero and one, so the rounded value is a byte.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = (encoded * 255.0).round() as u8;

    byte
}

/// `rgb`, `width` by `height`, written as a PNG into `buffer`, emptied first: eight bits a channel, marked as sRGB,
/// as a frame's bytes are as its window shows them, at the encoder's fastest compression, each row filtered against
/// the pixel to its left: a frame's flat panels and runs of text compress nearly as well as under a filter chosen
/// row by row, which tries every filter on every row and takes several times as long.
pub fn png(rgb: &[u8], width: u32, height: u32, mut buffer: Vec<u8>) -> Result<Vec<u8>, png::EncodingError> {
    buffer.clear();
    let mut encoder = png::Encoder::new(&mut buffer, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fastest);
    encoder.set_filter(png::Filter::Sub);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgb)?;
    writer.finish()?;

    Ok(buffer)
}
