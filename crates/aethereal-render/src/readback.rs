//! Reading back: the frame just drawn, a texture, a region of a frame's target, or storage, copied off the GPU and
//! answered as a blob, once the host has mapped the copy (ADR-0019, ADR-0023, ADR-0026, ADR-0048).

use crate::frame::{Frame, Scale, Size, TargetKind, TargetSize};
use crate::storage::StorageId;
use crate::texture::{TextureFormat, TextureId};
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain};
use aethereal_window::WindowId;

/// Asks the renderer for what `of` holds, as bytes. Answered with [`Pixels`] once the GPU has copied it and the host
/// has mapped the copy, a frame or more later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.read_back")]
pub struct ReadBack {
    pub of: Readable,
}

/// What is read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.readable")]
pub enum Readable {
    /// The window's frame drawn on the next `Render` cycle, refused `Unshown` if that cycle draws none for it (used
    /// by `record_clip` under a held clock, where no further cycle runs until answered).
    Frame(WindowId),
    /// The next frame drawn onto the window, buffered across undrawn cycles until the window draws, is hidden
    /// (`Surfaced::Hidden`), closes, or the request's ADR-0041 deadline expires (used by `capture_frame` while the
    /// clock runs).
    NextFrame(WindowId),
    /// A texture the renderer keeps, as it is when the ask is handled.
    Texture(TextureId),
    /// The last frame drawn onto the window, as it was when its pass ended, read when the ask is handled: what a
    /// held clock's window shows, as no frame is drawn until it is advanced (ADR-0045).
    Last(WindowId),
}

/// What the renderer answers [`ReadBack`] with.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.pixels")]
pub enum Pixels {
    /// The pixels, `width` by `height` of `format`, row by row from the top, each row packed tight: a pixel of
    /// `Rgba16Float` is its four 16-bit floats, little-endian, as the GPU holds them.
    Read {
        width: u32,
        height: u32,
        format: TextureFormat,
        pixels: Bytes,
    },
    Refused(ReadRefused),
}

/// Which bytes of a storage buffer [`ReadStorage`] copies back off the GPU (ADR-0026).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.storage_range")]
pub enum StorageRange {
    /// Every byte of the storage buffer.
    Whole,
    /// `bytes` bytes starting at byte `first`: both must be multiples of four (WebGPU's buffer copy alignment),
    /// non-empty, and fit within the storage buffer.
    Slice { first: u64, bytes: u64 },
}

impl StorageRange {
    /// Resolves this range against a storage buffer of `storage_bytes` bytes into `(first, bytes)` aligned to WebGPU's
    /// four-byte copy boundary, or `None` when empty, misaligned, or past the buffer's end.
    #[must_use]
    pub const fn resolve(self, storage_bytes: u64) -> Option<(u64, u64)> {
        match self {
            Self::Whole => Some((0, storage_bytes)),
            Self::Slice { first, bytes } => {
                let aligned = first.is_multiple_of(4) && bytes.is_multiple_of(4);
                let non_empty = bytes > 0;
                let within = match first.checked_add(bytes) {
                    Some(end) => end <= storage_bytes,
                    None => false,
                };
                if aligned && non_empty && within {
                    Some((first, bytes))
                } else {
                    None
                }
            }
        }
    }
}

/// Asks the renderer for bytes `storage` holds, as it is when the ask is handled. Any actor handed it may read it.
/// Answered with [`StorageContents`] once the GPU has copied it and the host has mapped the copy, a frame or more later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.read_storage")]
pub struct ReadStorage {
    pub storage: StorageId,
    pub range: StorageRange,
}

impl ReadStorage {
    /// Reads every byte of `storage`.
    #[must_use]
    pub const fn whole(storage: StorageId) -> Self {
        Self { storage, range: StorageRange::Whole }
    }

    /// Reads `bytes` bytes of `storage` starting at byte `first`.
    #[must_use]
    pub const fn range(storage: StorageId, first: u64, bytes: u64) -> Self {
        Self { storage, range: StorageRange::Slice { first, bytes } }
    }
}

/// What the renderer answers [`ReadStorage`] with.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.storage_contents")]
pub enum StorageContents {
    /// The requested storage bytes, as the GPU holds them.
    Read {
        bytes: Bytes,
    },
    Refused(ReadRefused),
}

/// Asks the renderer for what the target at `target`, its place in the frame's `targets`, holds within `region`, in the
/// pixels of the frame's end, as the last `Render` left it: answered with [`TargetPixels`] once the GPU has copied it
/// and the host has mapped the copy (ADR-0048).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.read_frame_target")]
pub struct ReadFrameTarget {
    pub frame: Frame,
    pub target: u32,
    pub region: Region,
}

/// A rectangle of pixels: its top left, `x` and `y` from the top left, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.region")]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    /// The whole of a frame `width` by `height`.
    #[must_use]
    pub const fn whole(width: u32, height: u32) -> Self {
        Self { x: 0, y: 0, width, height }
    }

    /// Whether this is a part of a frame `width` by `height`: not empty, and not past its edge.
    #[must_use]
    pub fn within(self, width: u32, height: u32) -> bool {
        let is_empty = self.width == 0 || self.height == 0;
        let fits_across = self.x.checked_add(self.width).is_some_and(|right| right <= width);
        let fits_down = self.y.checked_add(self.height).is_some_and(|bottom| bottom <= height);

        !is_empty && fits_across && fits_down
    }

    /// The region of a target of `scale` that covers this one of an end of `end`, cut to the end: each side divided
    /// as the scale divides the end's, the top left rounded down and the far edge up. None when none of it is within
    /// the end.
    #[must_use]
    pub const fn scaled(self, end: Size, scale: Scale) -> Option<Self> {
        let right = min(self.x.saturating_add(self.width), end.width);
        let bottom = min(self.y.saturating_add(self.height), end.height);
        let is_empty = right <= self.x || bottom <= self.y;
        if is_empty {
            return None;
        }
        let by = scale.divisor();
        let (x, y) = (self.x / by, self.y / by);

        Some(Self { x, y, width: right.div_ceil(by) - x, height: bottom.div_ceil(by) - y })
    }

    /// The region of a target of `size` that covers this one: for [`TargetSize::Scaled`], cut to `end` and scaled as
    /// [`Self::scaled`]; for [`TargetSize::Fixed`], cut directly to the target's fixed pixel dimensions.
    #[must_use]
    pub const fn for_target(self, end: Size, size: TargetSize) -> Option<Self> {
        match size {
            TargetSize::Scaled(scale) => self.scaled(end, scale),
            TargetSize::Fixed(fixed) => self.scaled(fixed, Scale::Full),
        }
    }
}

/// The lesser of `a` and `b`, in a `const fn`, where `Ord::min` is not.
const fn min(a: u32, b: u32) -> u32 {
    if a < b {
        a
    } else {
        b
    }
}

/// What the renderer answers [`ReadFrameTarget`] with.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.target_pixels")]
pub enum TargetPixels {
    /// The pixels of `region`, in the target's pixels, row by row from the top, each row packed tight, laid out as
    /// `kind` holds them: a float target's pixel its four 16-bit floats, a whole number's its `u32`, and depth's its
    /// `f32`, from 0 at the near plane to 1 at the far, each little-endian, as the GPU holds them.
    Read {
        region: Region,
        kind: TargetKind,
        pixels: Bytes,
    },
    Refused(ReadRefused),
}

/// Why what was asked for was not read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.read_refused")]
pub enum ReadRefused {
    /// No texture is kept under the id: never made, or released.
    Texture,
    /// No storage is kept under the id: never made, or released.
    Storage,
    /// No window is drawn to under the id: never opened, or closed, before its frame was drawn.
    Window,
    /// The canvas is of a format no answer is laid out in: not four channels of a byte each.
    Format,
    /// The canvas was not opened to be copied from, as the chassis opens it when the GPU lets it.
    Uncopied,
    /// The GPU did not map the copy back.
    Unmapped,
    /// The store refused the bytes, as they are more than this worker may put.
    Unstored,
    /// No frame of the window is kept: none has been drawn onto it, or its surface cannot be copied from.
    Undrawn,
    /// The window is hidden, minimised, covered whole, or of no size, or the cycle its next frame was owed in did not
    /// draw it.
    Unshown,
    /// No frame is the window's main frame, or kept under the id: never made, released, or the window closed.
    Frame,
    /// The frame has no target at the place asked.
    Target,
    /// The target holds four samples of depth, which the GPU copies no texture of.
    Multisampled,
    /// None of the region is within the frame's end.
    Outside,
    /// The requested storage slice is empty, not aligned to four bytes, or extends past the storage buffer's end.
    Range,
}

#[cfg(test)]
mod tests {
    use super::StorageRange;

    #[test]
    fn storage_range_resolve_validates_alignment_non_empty_and_bounds() {
        assert_eq!(StorageRange::Whole.resolve(256), Some((0, 256)));
        assert_eq!(StorageRange::Slice { first: 0, bytes: 16 }.resolve(256), Some((0, 16)));
        assert_eq!(StorageRange::Slice { first: 240, bytes: 16 }.resolve(256), Some((240, 16)));

        assert_eq!(StorageRange::Slice { first: 0, bytes: 0 }.resolve(256), None);
        assert_eq!(StorageRange::Slice { first: 2, bytes: 4 }.resolve(256), None);
        assert_eq!(StorageRange::Slice { first: 4, bytes: 6 }.resolve(256), None);
        assert_eq!(StorageRange::Slice { first: 252, bytes: 8 }.resolve(256), None);
        assert_eq!(StorageRange::Slice { first: u64::MAX - 3, bytes: 4 }.resolve(u64::MAX), None);
    }
}
