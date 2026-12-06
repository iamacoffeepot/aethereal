//! What `record_clip` takes and answers (ADR-0045).

use crate::spec::Crop;
use aethereal_data::{FilePath, Plain};
use aethereal_tools::ToolSpec;
use aethereal_window::WindowId;

/// What the agent asks `record_clip` for: `frames` frames drawn onto `window` at `frames_per_second`, each cut by
/// `crop` and its longer side at most `longest` pixels, encoded into the program's saves as `clips/<name>.mp4`. The
/// tool reads a field left out as its fallback, which the field's doc names.
#[derive(Debug, Clone, Plain)]
#[kind(name = "aether.render.record")]
pub struct Record {
    /// The window, by its number.
    #[flag(position)]
    pub window: WindowId,
    /// How many frames to record.
    #[flag(short = 'n')]
    pub frames: u32,
    /// How many frames a second are recorded: none for 60.
    #[flag(long = "fps", short = 'r')]
    pub frames_per_second: Option<u32>,
    /// What of each frame is recorded: none for `whole`.
    #[flag(short = 'c')]
    pub crop: Option<Crop>,
    /// The most pixels of each frame's longer side: none for the frame's own size. Each side is then rounded down to
    /// even.
    #[flag(short = 'l')]
    pub longest: Option<u32>,
    /// The clip's name: it is written as `clips/<name>.mp4` in the program's saves.
    #[flag(position)]
    pub name: FilePath,
}

/// What a clip recorded is: its MP4 file, within the program's saves; how many frames it holds and at what rate; and
/// the size of each, both sides even.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.recorded")]
pub struct Recorded {
    pub file: FilePath,
    pub frames: u32,
    pub frames_per_second: u32,
    pub width: u32,
    pub height: u32,
}

/// `record_clip`. The bounds its description names are its worker's.
impl ToolSpec for Record {
    const NAME: &'static str = "record_clip";
    const DOC: &'static str = "Records frames drawn onto a window as an MP4. It records `frames` frames of the window \
        at `frames_per_second` (60 when left out), encoded as H.264 and written into the program's saves as \
        clips/<name>.mp4. It holds the program's clock and advances it one cycle per frame, each by exactly 1/fps, so \
        the clip plays in exact real time however slowly its frames draw, and two runs of a deterministic program \
        match frame for frame. The clock is left as it was found. `crop` and `longest` cut and shrink each frame as \
        capture_frame's do; each side is then rounded down to even, as H.264 stores colour two by two pixels, so a \
        frame not shrunk loses its last column or row. At most 3600 frames and 240 a second, and the file must fit \
        the engine's budget for blobs. It answers the file, within the save directory the engine was given, and its \
        frames, rate and size. The program must list the pacer and the file capability; a browser's engine has no \
        encoder.";
    type Input = Self;
    type Output = Recorded;
}
