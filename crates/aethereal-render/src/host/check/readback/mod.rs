//! Host-side readback texture copying and row unpadding (ADR-0021).

#[cfg(test)]
mod tests;

use crate::frame::TargetKind;
use crate::readback::Region;
use crate::texture::TextureFormat;

/// How many bytes a pixel of a target of `kind` takes, as it is copied.
pub const fn target_bytes(kind: TargetKind) -> u32 {
    match kind {
        TargetKind::Float => 8,
        TargetKind::Rgba8 | TargetKind::Uint | TargetKind::Depth => 4,
        TargetKind::Depth16 => 2,
    }
}

/// The order of the channels of a pixel the GPU copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// As the format the answer names lays them out.
    Kept,
    /// Blue, green, red, alpha: the red and blue are swapped into the answer's red, green, blue, alpha.
    Bgra,
}

/// The format a frame drawn to the canvas's `format` is answered in, and the order its channels are copied in: none
/// for a canvas of a format no answer is laid out in.
pub const fn frame_format(format: wgpu::TextureFormat) -> Option<(TextureFormat, Order)> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm => Some((TextureFormat::Rgba8, Order::Kept)),
        wgpu::TextureFormat::Rgba8UnormSrgb => Some((TextureFormat::Rgba8Srgb, Order::Kept)),
        wgpu::TextureFormat::Bgra8Unorm => Some((TextureFormat::Rgba8, Order::Bgra)),
        wgpu::TextureFormat::Bgra8UnormSrgb => Some((TextureFormat::Rgba8Srgb, Order::Bgra)),
        _ => None,
    }
}

/// How a texture is laid out as the GPU copies it into a buffer: its size, the bytes of a pixel, and the bytes of a
/// row in the buffer, padded to the 256 WebGPU copies rows on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Copied {
    pub width: u32,
    pub height: u32,
    pub pixel: u32,
    pub row: u32,
}

impl Copied {
    /// The layout of a texture `width` by `height`, of pixels of `pixel` bytes.
    pub const fn new(width: u32, height: u32, pixel: u32) -> Self {
        let tight = width * pixel;
        let row = tight.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

        Self { width, height, pixel, row }
    }

    /// The bytes of the buffer the texture is copied into.
    pub fn bytes(self) -> u64 {
        u64::from(self.row) * u64::from(self.height)
    }

    /// The pixels of `within`, a region of what was copied so into `mapped`, row by row, each row packed tight.
    pub fn cut(self, mapped: &[u8], within: Region) -> Vec<u8> {
        let pixel = self.pixel as usize;
        let (left, width) = (within.x as usize * pixel, within.width as usize * pixel);

        mapped
            .chunks(self.row as usize)
            .skip(within.y as usize)
            .take(within.height as usize)
            .flat_map(|row| row.iter().skip(left).take(width).copied())
            .collect()
    }

    /// The pixels of `mapped`, the buffer a texture was copied into so, each row cut to its pixels and the channels of
    /// each put in the answer's order.
    pub fn unpad(self, mapped: &[u8], order: Order) -> Vec<u8> {
        let tight = (self.width * self.pixel) as usize;
        let mut pixels: Vec<u8> =
            mapped.chunks(self.row as usize).flat_map(|row| row.iter().take(tight).copied()).collect();
        if order == Order::Bgra {
            for pixel in pixels.chunks_exact_mut(self.pixel as usize) {
                pixel.swap(0, 2);
            }
        }

        pixels
    }
}
