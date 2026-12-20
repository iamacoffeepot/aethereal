//! The renderer's tool, `capture_frame` (ADR-0037, ADR-0043): a window's next frame, cut and shrunk as the agent asks,
//! answered as an image.

pub mod encode;
pub mod image;
#[cfg(test)]
mod pacer_tests;
#[cfg(test)]
mod tests;

use crate::Renderer;
use crate::readback::{Pixels, ReadBack, ReadRefused, Readable};
use crate::spec::{CAPTURE_WAIT_NANOS, Capture, Crop};
use crate::texture::TextureFormat;
use aethereal_actor::{
    ActorRef, Answered, Anywhere, Due, Fault, Held, ProtocolRef, Reply, Time, Turn, Unanswered, actor, path,
};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text};
use aethereal_pace::{Pace, PaceRead, Pacer, ReadPace};
use aethereal_tools::{Call, Called, Tool, ToolSheet, Tooling};
use aethereal_window::WindowId;
use encode::{Encode, Encoded, PngEncoder, PngEncoderConfig};
use std::collections::BTreeMap;

/// The most bytes reading an input may take: a window, a crop, and a size.
const INPUT_BYTES: usize = 1024;

/// Effective ADR-0041 deadline for a live `Readable::NextFrame` read: the earlier of `caller` and `now + CAPTURE_WAIT_NANOS`.
fn capture_due(caller: Due, now: Time) -> Due {
    let capped = Time::from_nanos(now.nanos().saturating_add(CAPTURE_WAIT_NANOS));
    match caller {
        Due::Never => Due::Before(capped),
        Due::Before(due) => Due::Before(due.min(capped)),
    }
}

/// The crop of a capture or a clip that names `crop`: the whole frame when it names none.
#[must_use]
pub const fn crop_or_whole(crop: Option<Crop>) -> Crop {
    match crop {
        Some(crop) => crop,
        None => Crop::Whole,
    }
}

/// The most pixels of an image's longer side, of a capture or a clip that names `longest`: when it names none, no
/// bound, so each image is sent at its frame's own size, as none is ever enlarged.
#[must_use]
pub const fn longest_or_frame(longest: Option<u32>) -> u32 {
    match longest {
        Some(longest) => longest,
        None => u32::MAX,
    }
}

/// What the tool keeps for the frame it asked the renderer for: which call it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.capture_reading")]
pub struct Reading {
    number: u64,
}

/// What the tool keeps for its ask of how the clock moves: which call it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.capture_pacing")]
pub struct PaceReading {
    number: u64,
}

/// What the tool keeps for the image a job makes: which call it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.capture_encoding")]
pub struct Encoding {
    number: u64,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.capture_tool_config")]
pub struct CaptureToolConfig;

/// Which renderer readback mode a pending capture call is executing.
#[derive(Bound, Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureRead {
    /// Waiting on `Pacer::ReadPace`.
    CheckingPace,
    /// Waiting on `Readable::NextFrame` while the clock runs.
    NextFrame,
    /// Reading `Readable::Last` while the clock is held.
    Last,
}

/// A call waiting on its frame: of `window`, to cut by `crop` and send at most `longest` across.
#[derive(Bound)]
struct Asked {
    held: Held<Called>,
    window: WindowId,
    crop: Crop,
    longest: u32,
    read: CaptureRead,
}

/// A call waiting on its image, and the text the agent reads beside it.
#[derive(Bound)]
struct Made {
    held: Held<Called>,
    text: Str,
}

/// The tool `capture_frame`: asks the [`Pacer`] how the clock moves, then the [`Renderer`] for the next frame drawn
/// onto a window, or under a held clock the last, which no cycle will follow until the clock is advanced (ADR-0045);
/// then runs a job that cuts it, shrinks it in linear light, and writes it as a PNG, and answers the image with a line
/// of its sizes.
#[derive(Bound)]
#[kind(name = "aether.render.capture_tool")]
pub struct CaptureTool {
    /// The calls waiting on how the clock moves, or on their frame, each by its number.
    reading: BTreeMap<u64, Asked>,
    /// The calls waiting on their image, each by its number.
    encoding: BTreeMap<u64, Made>,
    next: u64,
}

#[actor(parent = Anywhere, depends(Pacer, Renderer), spawns(PngEncoder))]
impl CaptureTool {
    fn begin(_: CaptureToolConfig) -> Result<Self, Fault> {
        Ok(Self { reading: BTreeMap::new(), encoding: BTreeMap::new(), next: 0 })
    }

    /// Holds the call, and asks the pacer how the clock moves: a held clock's capture reads the last frame drawn.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let Ok(capture) = from_bytes::<Capture>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) else {
            return Ok(Reply::Now(refused(text!("that is no capture"))));
        };
        let longest = longest_or_frame(capture.longest);
        if longest == 0 {
            return Ok(Reply::Now(refused(text!("`longest` is at least 1"))));
        }
        let (held, later) = turn.hold();
        let number = self.next;
        self.next += 1;
        turn.to(path::<Pacer>(())).ask(&ReadPace, &PaceReading { number })?;
        let crop = crop_or_whole(capture.crop);
        self.reading
            .insert(number, Asked { held, window: capture.window, crop, longest, read: CaptureRead::CheckingPace });

        Ok(Reply::Later(later))
    }

    /// Asks the renderer for the frame to capture: the last drawn under a held clock, and the next while it runs, or
    /// when the pacer did not answer.
    #[answer]
    fn pace_read(
        &mut self,
        (answered, PaceReading { number }): (Answered<PaceRead>, PaceReading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(answered, Answered::No(Unanswered::Expired)) {
            if let Some(asked) = self.reading.remove(&number) {
                turn.answer(asked.held, &refused(text!("the capture request expired")))?;
            }
            return Ok(());
        }
        let Some(asked) = self.reading.get_mut(&number) else {
            return Ok(());
        };
        let caller_due = asked.held.due();
        let (of, due) = match answered {
            Answered::Yes(PaceRead { pace: Pace::Held }) => {
                asked.read = CaptureRead::Last;
                (Readable::Last(asked.window), caller_due)
            }
            Answered::Yes(PaceRead { pace: Pace::Real }) | Answered::No(_) => {
                asked.read = CaptureRead::NextFrame;
                (Readable::NextFrame(asked.window), capture_due(caller_due, turn.now()))
            }
        };
        turn.to(path::<Renderer>(())).within(due).ask(&ReadBack { of }, &Reading { number })?;

        Ok(())
    }

    #[answer]
    fn pixels(
        &mut self,
        (answered, Reading { number }): (Answered<Pixels>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Asked { held, crop, longest, read, .. }) = self.reading.remove(&number) else {
            return Ok(());
        };
        let (width, height, format, pixels) = match answered {
            Answered::Yes(Pixels::Read { width, height, format, pixels }) => (width, height, format, pixels),
            Answered::Yes(Pixels::Refused(why)) => {
                turn.answer(held, &refused(Str::from_static(unread(why))))?;
                return Ok(());
            }
            Answered::No(Unanswered::Expired) if read == CaptureRead::NextFrame => {
                turn.answer(held, &refused(Str::from_static(unread(ReadRefused::Unshown))))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &Called::Refused(text!("the renderer did not answer: {why:?}")))?;
                return Ok(());
            }
        };
        if !is_shown(format) {
            turn.answer(held, &refused(text!("the frame is of a format no image is written from")))?;
            return Ok(());
        }
        let region = crop.region(width, height);
        if !region.within(width, height) {
            let outside = text!("the crop is not within the frame, which is {width}x{height}");
            turn.answer(held, &Called::Refused(outside))?;
            return Ok(());
        }

        let (sent_width, sent_height) = image::sent_size(region.width, region.height, longest);
        let encode = Encode { pixels, frame_width: width, region, width: sent_width, height: sent_height };
        let Ok(encoder) = turn.spawn::<PngEncoder>(&number, PngEncoderConfig) else {
            turn.answer(held, &refused(text!("the frame encoder could not start")))?;
            return Ok(());
        };
        turn.to(encoder).ask(&encode, &Encoding { number })?;
        let text = said(width, height, crop, sent_width, sent_height);
        self.encoding.insert(number, Made { held, text });

        Ok(())
    }

    #[answer]
    fn encoded(
        &mut self,
        (answered, Encoding { number }): (Answered<Encoded>, Encoding),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Made { held, text }) = self.encoding.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(Encoded { png }) => Called::Image { png, text },
            Answered::No(_) => refused(text!("the frame could not be written as a PNG")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for CaptureTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of_spec::<Capture>()]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// A refusal saying `why`.
fn refused(why: Str) -> Called {
    Called::Refused(why)
}

/// Whether a frame of `format` is as its window shows it, a byte a channel, which is what an image is written from.
#[must_use]
pub const fn is_shown(format: TextureFormat) -> bool {
    match format {
        TextureFormat::Rgba8 | TextureFormat::Rgba8Srgb => true,
        TextureFormat::R8 | TextureFormat::Rgba16Float => false,
    }
}

/// What the agent reads of why the renderer did not read the frame back.
#[must_use]
pub const fn unread(why: ReadRefused) -> &'static str {
    match why {
        ReadRefused::Window => "no window of that number is drawn to",
        ReadRefused::Format => "the window's surface is of a format no image is written from",
        ReadRefused::Uncopied => "the window's surface cannot be copied from",
        ReadRefused::Unmapped => "the GPU did not hand the frame back",
        ReadRefused::Unstored => "the frame is larger than the engine may hold",
        ReadRefused::Undrawn => "no frame has been drawn onto the window to show while the clock is held",
        ReadRefused::Unshown => {
            "the window was not drawn: it is not shown, or the compositor asks for no frame of it, as when it is covered"
        }
        ReadRefused::Texture
        | ReadRefused::Storage
        | ReadRefused::Frame
        | ReadRefused::Target
        | ReadRefused::Multisampled
        | ReadRefused::Outside
        | ReadRefused::Range => "the renderer read back something other than a frame",
    }
}

/// The line the agent reads beside an image `sent_width` by `sent_height` of a frame `frame_width` by `frame_height`
/// cut by `crop`: what it cannot read off the pixels, to map what it sees back to the frame's for the next crop.
fn said(frame_width: u32, frame_height: u32, crop: Crop, sent_width: u32, sent_height: u32) -> Str {
    match crop {
        Crop::Whole => text!("frame {frame_width}x{frame_height}, crop whole, image {sent_width}x{sent_height}"),
        Crop::Region { x, y, width, height } => {
            text!(
                "frame {frame_width}x{frame_height}, crop {width}x{height} at {x},{y}, image {sent_width}x{sent_height}"
            )
        }
    }
}
