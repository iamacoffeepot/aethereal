//! The renderer's tool `record_clip` (ADR-0045): a window's frames, one held cycle each, encoded as H.264 into one MP4
//! in the program's saves, so a clip plays in exact real time however slowly its frames were drawn.

mod encode;
#[cfg(test)]
mod tests;
mod video;

use crate::Renderer;
use crate::capture::image;
use crate::capture::{crop_or_whole, is_shown, longest_or_frame, unread};
use crate::readback::Region;
use crate::readback::{Pixels, ReadBack, Readable};
use crate::spec::{Record, Recorded};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_data::{Bound, Budget, DecodeError, FilePath, Plain, Str, from_bytes, text, to_bytes};
use aethereal_files::{FileWritten, Files, Namespace, WriteFile, Writes};
use aethereal_pace::{Advance, Advanced, Pace, PaceSet, Pacer, SetPace, Unadvanced};
use aethereal_tools::{Call, Called, Tool, ToolSheet, Tooling};
use core::mem;
use encode::{
    ActiveEncoder, CancelClip, ClipFinished, ClipRecorder, ClipRecorderConfig, EncodeFrame, FinishClip, FrameEncoded,
};
use video::{ClipEncoder, Unencodable, said};

/// The most bytes reading an input may take: a window, counts, a crop, a size, and a name.
const INPUT_BYTES: usize = 2048;

/// The most frames one clip holds: a minute at sixty a second.
pub const MOST_FRAMES: u32 = 3600;

/// The most frames a second a clip is recorded at.
const MOST_FRAMES_PER_SECOND: u32 = 240;

/// The most frames read back and not yet encoded: drawing waits for one to be encoded past it, so a slow encoder
/// bounds the frames the tool holds.
const MOST_IN_FLIGHT: u32 = 4;

/// The frames a second a clip that names none is recorded at.
const FRAMES_PER_SECOND: u32 = 60;

/// A second, in nanoseconds.
const SECOND_NANOS: u64 = 1_000_000_000;

impl Record {
    /// How many frames a second the clip is recorded at, 60 when it names none.
    const fn rate(&self) -> u32 {
        match self.frames_per_second {
            Some(rate) => rate,
            None => FRAMES_PER_SECOND,
        }
    }
}

/// What the tool keeps for its asks of the pacer to hold or set back the clock: which clip it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.record_pacing")]
pub struct Pacing {
    clip: u64,
}

/// What the tool keeps for an advance of one frame: which clip it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.record_stepping")]
pub struct Stepping {
    clip: u64,
}

/// What the tool keeps for a frame read back or encoded: which clip, and which frame of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.record_frame")]
pub struct Framing {
    clip: u64,
    frame: u32,
}

/// What the tool keeps for a clip's MP4 finished or written: which clip it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.record_filing")]
pub struct Filing {
    clip: u64,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.record_tool_config")]
pub struct RecordToolConfig;

/// The tool `record_clip`: holds the program's clock through its [`Pacer`], then for each frame asks the [`Renderer`]
/// for the next frame drawn onto the window and advances the clock one cycle of the frame's delta. Each frame read
/// back is sent in order to a keyed `ClipRecorder` blocking child that owns the clip's `ClipEncoder` across all
/// frames while the next frame draws. Once every frame is encoded, the recorder finishes the MP4 and closes, and
/// [`Files`] writes it. Then it sets the clock back as it found it and answers what it recorded. It records one clip
/// at a time.
#[derive(Bound)]
#[kind(name = "aether.render.record_tool")]
pub struct RecordTool {
    clip: Clipping,
    /// The number of the next clip.
    next: u64,
}

/// Whether a clip is being recorded.
#[derive(Bound)]
enum Clipping {
    Idle,
    Recording(Box<Clip>),
}

/// A clip being recorded: the call it answers, what it asked, its number, and where it stands.
#[derive(Bound)]
struct Clip {
    held: Held<Called>,
    asked: Record,
    number: u64,
    stage: Stage,
}

/// Where a clip stands.
#[derive(Bound)]
enum Stage {
    /// The pacer has been asked to hold the clock, and has not said it has.
    Holding,
    /// The clock is held, and the clip is under way: `was` is how it moved before.
    Held { was: Pace, step: Step },
    /// The pacer has been asked to set the clock back, and the call is answered with this once it has.
    Restoring(Answering),
}

/// How far a clip under a held clock has got.
#[derive(Bound)]
enum Step {
    /// Its frames are drawn and encoded.
    Drawing(Frames),
    /// Every frame is encoded, and `recorder` is finishing its MP4: the clip's frames are of `size`.
    Finishing { size: ClipSize, recorder: ActorRef<ClipRecorder> },
    /// Its MP4 is being written, and the call is answered with this once it is.
    Writing(Recorded),
}

/// How far a clip's frames have got: how many have been asked of the renderer, read back, and encoded; and the
/// blocking recorder actor once the first frame fixes its size.
#[derive(Bound)]
struct Frames {
    asked: u32,
    read: u32,
    encoded: u32,
    encoder: Encoder,
}

/// A clip's blocking recorder child.
#[derive(Bound)]
enum Encoder {
    /// No frame has been read yet: the recorder is spawned at the first frame's size.
    Unmade,
    /// Spawned for frames of `size`, which every frame of the clip must be.
    Made { size: ClipSize, recorder: ActorRef<ClipRecorder> },
}

/// The size a clip's frames are encoded at, each side even.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct ClipSize {
    width: u32,
    height: u32,
}

/// What of a frame a clip's image is: the region cut from it, and the size that is encoded at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cut {
    region: Region,
    size: ClipSize,
}

/// What a clip's call is answered with, once the clock is set back.
#[derive(Bound)]
enum Answering {
    Recorded(Recorded),
    Refused(Str),
}

#[actor(parent = Anywhere, depends(Pacer, Renderer, Files), spawns(ClipRecorder))]
impl RecordTool {
    fn begin(_: RecordToolConfig) -> Result<Self, Fault> {
        Ok(Self { clip: Clipping::Idle, next: 0 })
    }

    /// Checks the call, holds it, and asks the pacer to hold the clock: frames are drawn once it has.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let Ok(asked) = from_bytes::<Record>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) else {
            return Ok(Reply::Now(refused(text!("that is no clip to record"))));
        };
        if let Some(why) = unrecordable(asked.frames, asked.rate(), longest_or_frame(asked.longest)) {
            return Ok(Reply::Now(refused(Str::from_static(why))));
        }
        if !video::ENCODES {
            return Ok(Reply::Now(Called::Refused(said(Unencodable::NoEncoder))));
        }
        let is_named = clip_path(&asked.name).is_ok();
        if !is_named {
            return Ok(Reply::Now(refused(text!("the clip's name makes no file's path"))));
        }
        if let Clipping::Recording(_) = self.clip {
            return Ok(Reply::Now(refused(text!("a clip is being recorded already: record one at a time"))));
        }
        let (held, later) = turn.hold();
        let number = self.next;
        self.next += 1;
        turn.to(path::<Pacer>(())).ask(&SetPace { pace: Pace::Held }, &Pacing { clip: number })?;
        self.clip = Clipping::Recording(Box::new(Clip { held, asked, number, stage: Stage::Holding }));

        Ok(Reply::Later(later))
    }

    /// The pacer held the clock, so the first frame is drawn; or it set the clock back, so the call is answered.
    #[answer]
    fn pace_set(
        &mut self,
        (answered, Pacing { clip }): (Answered<PaceSet>, Pacing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(recording) = self.recording(clip) else {
            return Ok(());
        };
        match (&recording.stage, answered) {
            (Stage::Holding, Answered::Yes(PaceSet { was })) => {
                let frames = Frames { asked: 0, read: 0, encoded: 0, encoder: Encoder::Unmade };
                recording.stage = Stage::Held { was, step: Step::Drawing(frames) };
                recording.draw_next(turn)?;
            }
            (Stage::Holding, Answered::No(_)) => {
                let Clipping::Recording(done) = mem::replace(&mut self.clip, Clipping::Idle) else {
                    return Ok(());
                };
                turn.answer(done.held, &refused(text!("the program lists no pacer, so its clock cannot be held")))?;
            }
            (Stage::Restoring(_), _) => {
                let Clipping::Recording(done) = mem::replace(&mut self.clip, Clipping::Idle) else {
                    return Ok(());
                };
                let Clip { held, stage, .. } = *done;
                let Stage::Restoring(ending) = stage else {
                    return Ok(());
                };
                let called = match ending {
                    Answering::Recorded(recorded) => Called::output(turn, to_bytes(&recorded)?),
                    Answering::Refused(why) => Called::Refused(why),
                };
                turn.answer(held, &called)?;
            }
            (Stage::Held { .. }, _) => {}
        }

        Ok(())
    }

    /// A frame's cycle has run: only a refusal matters, as the frame read back is what moves the clip on.
    #[answer]
    fn advanced(
        &mut self,
        (answered, Stepping { clip }): (Answered<Advanced>, Stepping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(recording) = self.recording(clip) else {
            return Ok(());
        };
        let why = match answered {
            Answered::Yes(Advanced::Advanced { .. }) => return Ok(()),
            Answered::Yes(Advanced::Refused(why)) => unadvanced(why),
            Answered::No(_) => text!("the pacer did not advance the clock"),
        };
        recording.fail(why, turn)
    }

    /// A frame was read back: it is checked and waits for the encoder, made at the first frame's size; it is encoded
    /// once the encoder is free, and the next frame drawn when there is room for it.
    #[answer]
    fn pixels(
        &mut self,
        (answered, Framing { clip, frame }): (Answered<Pixels>, Framing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(recording) = self.recording(clip) else {
            return Ok(());
        };
        let (width, height, format, pixels) = match answered {
            Answered::Yes(Pixels::Read { width, height, format, pixels }) => (width, height, format, pixels),
            Answered::Yes(Pixels::Refused(why)) => return recording.fail(at(frame, unread(why)), turn),
            Answered::No(why) => {
                return recording.fail(at(frame, &text!("the renderer did not answer: {why:?}")), turn);
            }
        };
        if !is_shown(format) {
            return recording.fail(at(frame, "the frame is of a format no image is written from"), turn);
        }
        let region = crop_or_whole(recording.asked.crop).region(width, height);
        if !region.within(width, height) {
            let outside = format!("the crop is not within the frame, which is {width}x{height}");
            return recording.fail(at(frame, &outside), turn);
        }
        let cut = match clip_cut(region, longest_or_frame(recording.asked.longest)) {
            Ok(cut) => cut,
            Err(why) => return recording.fail(at(frame, why), turn),
        };
        let rate = recording.asked.rate();
        let Stage::Held { step: Step::Drawing(frames), .. } = &mut recording.stage else {
            return Ok(());
        };

        let recorder = match &frames.encoder {
            Encoder::Unmade => {
                let encoder = match ClipEncoder::new(rate, cut.size.width, cut.size.height) {
                    Ok(encoder) => encoder,
                    Err(why) => return recording.fail(at(frame, &said(why)), turn),
                };
                let held = turn.keep(ActiveEncoder::new(encoder))?;
                let given = turn.give(held)?;
                let config = ClipRecorderConfig { encoder: given, width: cut.size.width, height: cut.size.height };
                let recorder = match turn.spawn::<ClipRecorder>(&clip, config) {
                    Ok(recorder) => recorder,
                    Err(why) => {
                        return recording.fail(at(frame, &format!("the clip recorder could not start: {why:?}")), turn);
                    }
                };
                frames.encoder = Encoder::Made { size: cut.size, recorder };
                recorder
            }
            Encoder::Made { size, recorder } if *size == cut.size => *recorder,
            Encoder::Made { size, .. } => {
                let ClipSize { width, height } = *size;
                let ClipSize { width: now_width, height: now_height } = cut.size;
                let resized = format!(
                    "the window changed size during the clip: its frames are {width}x{height}, and this one \
                     {now_width}x{now_height}"
                );
                return recording.fail(at(frame, &resized), turn);
            }
        };

        frames.read += 1;
        let encode = EncodeFrame { frame, pixels, frame_width: width, region: cut.region };
        turn.to(recorder).ask(&encode, &Framing { clip, frame })?;

        recording.draw_next(turn)
    }

    /// A frame was encoded by the blocking recorder: the next frame is drawn when there is room for it, and the clip's
    /// MP4 finished once the last is in.
    #[answer]
    fn frame_encoded(
        &mut self,
        (answered, Framing { clip, frame }): (Answered<FrameEncoded>, Framing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(recording) = self.recording(clip) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(FrameEncoded::Encoded) => {}
            Answered::Yes(FrameEncoded::Refused(why)) => return recording.fail(at(frame, &said(why)), turn),
            Answered::No(why) => {
                return recording.fail(at(frame, &text!("the frame was not encoded: {why:?}")), turn);
            }
        }
        let Stage::Held { step: Step::Drawing(frames), .. } = &mut recording.stage else {
            return Ok(());
        };
        frames.encoded += 1;
        let is_last = frames.encoded == recording.asked.frames;
        if is_last {
            return recording.finish(turn);
        }

        recording.draw_next(turn)
    }

    /// The clip's MP4 is finished: it is written into the program's saves.
    #[answer]
    fn clip_finished(
        &mut self,
        (answered, Filing { clip }): (Answered<ClipFinished>, Filing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(recording) = self.recording(clip) else {
            return Ok(());
        };
        let mp4 = match answered {
            Answered::Yes(ClipFinished::Finished { mp4 }) => mp4,
            Answered::Yes(ClipFinished::TooLarge) => return recording.fail(Str::from_static(UNPUT), turn),
            Answered::Yes(ClipFinished::Refused(why)) => return recording.fail(said(why), turn),
            Answered::No(why) => return recording.fail(text!("the clip's MP4 was not finished: {why:?}"), turn),
        };
        let Ok(file) = clip_path(&recording.asked.name) else {
            return recording.fail(text!("the clip's name makes no file's path"), turn);
        };
        let Stage::Held { step, .. } = &mut recording.stage else {
            return Ok(());
        };
        let Step::Finishing { size: ClipSize { width, height }, .. } = *step else {
            return Ok(());
        };
        let (frames, frames_per_second) = (recording.asked.frames, recording.asked.rate());
        *step = Step::Writing(Recorded { file: file.clone(), frames, frames_per_second, width, height });
        let write = WriteFile { namespace: Namespace::Save, path: file, bytes: mp4, how: Writes::Whole };
        turn.to(path::<Files>(())).ask(&write, &Filing { clip })?;

        Ok(())
    }

    /// The clip's MP4 is written: the clock is set back, and the call answered with the clip once it is.
    #[answer]
    fn file_written(
        &mut self,
        (answered, Filing { clip }): (Answered<FileWritten>, Filing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(recording) = self.recording(clip) else {
            return Ok(());
        };
        let why = match answered {
            Answered::Yes(FileWritten::Written) => None,
            Answered::Yes(FileWritten::ReadOnly) => Some("the program's saves are not written"),
            Answered::Yes(FileWritten::Unavailable) => Some("the program has nowhere to save"),
            Answered::Yes(FileWritten::Failed) => Some("the file could not be written"),
            Answered::No(_) => Some("the program lists no file capability, or it did not answer"),
        };
        if let Some(why) = why {
            return recording.fail(Str::from_static(why), turn);
        }
        let Stage::Held { step: Step::Writing(recorded), .. } = &recording.stage else {
            return Ok(());
        };
        let recorded = recorded.clone();

        recording.restore(Answering::Recorded(recorded), turn)
    }
}

impl Tool for RecordTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of_spec::<Record>()]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// What the agent reads when the clip's MP4 could not be put as a blob.
const UNPUT: &str = "the clip's MP4 could not be put as one blob: it is likely past the engine's budget for blobs \
                     (`blob_bytes`); record fewer frames, a smaller `longest`, or give the engine a larger budget";

impl RecordTool {
    /// The clip being recorded, when it is the clip numbered `clip`: an answer for any other is for one already
    /// answered, and nothing more is done with it.
    fn recording(&mut self, clip: u64) -> Option<&mut Clip> {
        match &mut self.clip {
            Clipping::Recording(recording) if recording.number == clip => Some(recording.as_mut()),
            Clipping::Recording(_) | Clipping::Idle => None,
        }
    }
}

impl Clip {
    /// Asks for the next frame, when no frame is being drawn, one is left to draw, and fewer than the most are read
    /// back and not yet encoded: the renderer for the next frame drawn onto the window, then the pacer for one cycle
    /// of its delta, which draws it.
    fn draw_next(&mut self, turn: &mut Turn<'_, RecordTool>) -> Result<(), Fault> {
        let Stage::Held { step: Step::Drawing(frames), .. } = &mut self.stage else {
            return Ok(());
        };
        let is_drawing = frames.read < frames.asked;
        let is_left = frames.asked < self.asked.frames;
        let has_room = frames.read - frames.encoded < MOST_IN_FLIGHT;
        let draws = !is_drawing && is_left && has_room;
        if !draws {
            return Ok(());
        }
        let frame = frames.asked;
        frames.asked += 1;
        let read = ReadBack { of: Readable::Frame(self.asked.window) };
        turn.to(path::<Renderer>(())).ask(&read, &Framing { clip: self.number, frame })?;
        let advance = Advance { cycles: 1, delta_nanos: Some(delta_nanos(frame, self.asked.rate())) };
        turn.to(path::<Pacer>(())).ask(&advance, &Stepping { clip: self.number })?;

        Ok(())
    }

    /// Every frame is encoded: asks the blocking recorder to finish the clip's MP4 and close.
    fn finish(&mut self, turn: &mut Turn<'_, RecordTool>) -> Result<(), Fault> {
        let Stage::Held { step, .. } = &mut self.stage else {
            return Ok(());
        };
        let Step::Drawing(Frames { encoder: Encoder::Made { size, recorder }, .. }) = *step else {
            return Ok(());
        };
        *step = Step::Finishing { size, recorder };
        turn.to(recorder).ask(&FinishClip, &Filing { clip: self.number })?;

        Ok(())
    }

    /// The clip cannot go on, for `why`: the clock is set back, and the call refused once it is.
    fn fail(&mut self, why: Str, turn: &mut Turn<'_, RecordTool>) -> Result<(), Fault> {
        self.restore(Answering::Refused(why), turn)
    }

    /// Asks the pacer to set the clock back as the clip found it, the call to be answered with `ending` once it has,
    /// and drops the encoder when the tool holds it. A clip already setting it back keeps the ending it had.
    fn restore(&mut self, ending: Answering, turn: &mut Turn<'_, RecordTool>) -> Result<(), Fault> {
        let Stage::Held { was, .. } = self.stage else {
            return Ok(());
        };
        let left = mem::replace(&mut self.stage, Stage::Restoring(ending));
        release(&left, turn)?;
        turn.to(path::<Pacer>(())).ask(&SetPace { pace: was }, &Pacing { clip: self.number })?;

        Ok(())
    }
}

/// Closes any active [`ClipRecorder`] held by `left` when a clip ends or fails early.
fn release(left: &Stage, turn: &mut Turn<'_, RecordTool>) -> Result<(), Fault> {
    let (Stage::Held { step: Step::Drawing(Frames { encoder: Encoder::Made { recorder, .. }, .. }), .. }
    | Stage::Held { step: Step::Finishing { recorder, .. }, .. }) = *left
    else {
        return Ok(());
    };
    turn.interrupt(recorder)?;
    turn.to(recorder).send(&CancelClip)?;

    Ok(())
}

/// What of a frame's `region` a clip's image is, its longer side at most `longest`: shrunk as `capture_frame`'s, then
/// each side rounded down to even, as H.264 at 4:2:0 stores one colour for each two by two pixels. A region not shrunk
/// loses its last column or row rather than being resampled for one pixel, so the frame stays sharp; a shrunk one is
/// shrunk to the even size.
fn clip_cut(region: Region, longest: u32) -> Result<Cut, &'static str> {
    let (sent_width, sent_height) = image::sent_size(region.width, region.height, longest);
    let size = ClipSize { width: sent_width & !1, height: sent_height & !1 };
    let is_empty = size.width == 0 || size.height == 0;
    if is_empty {
        return Err("a clip's frame is at least 2x2 pixels: crop it larger, or shrink it less");
    }
    let is_shrunk = sent_width < region.width;
    let region = if is_shrunk {
        region
    } else {
        Region { width: size.width, height: size.height, ..region }
    };

    Ok(Cut { region, size })
}

/// Why a clip of `frames` frames at `frames_per_second`, each at most `longest` across, cannot be recorded, when it
/// cannot.
const fn unrecordable(frames: u32, frames_per_second: u32, longest: u32) -> Option<&'static str> {
    if frames == 0 || frames > MOST_FRAMES {
        return Some("`frames` is 1 to 3600");
    }
    if frames_per_second == 0 || frames_per_second > MOST_FRAMES_PER_SECOND {
        return Some("`frames_per_second` is 1 to 240");
    }
    if longest < 2 {
        return Some("`longest` is at least 2");
    }

    None
}

/// The delta of frame `frame` of a clip at `frames_per_second`, in nanoseconds: the deltas of its first `n` frames
/// sum to `⌊n·10⁹ / fps⌋`, so the clip never drifts by a rounding a frame.
fn delta_nanos(frame: u32, frames_per_second: u32) -> u64 {
    let rate = u64::from(frames_per_second);
    let ends = (u64::from(frame) + 1) * SECOND_NANOS / rate;
    let begins = u64::from(frame) * SECOND_NANOS / rate;

    ends - begins
}

/// Where the clip `name` is written within the program's saves: `clips/<name>.mp4`.
fn clip_path(name: &FilePath) -> Result<FilePath, DecodeError> {
    FilePath::parse(format!("clips/{}.mp4", name.as_str()))
}

/// What the agent reads of why frame `frame` went no further.
fn at(frame: u32, why: &str) -> Str {
    text!("frame {frame}: {why}")
}

/// What the agent reads of why the pacer did not advance the clock.
fn unadvanced(why: Unadvanced) -> Str {
    let said = match why {
        Unadvanced::Running => "the clock was set running while the clip was recorded",
        Unadvanced::NoCycles | Unadvanced::NoTime => "the pacer was asked for no time",
        Unadvanced::TooManyCycles { .. } => "an advance asked for more cycles than the pacer allows",
        Unadvanced::PastLimit { .. } => {
            "a frame's delta is past the engine's limit for one tick: record at more frames a second"
        }
        Unadvanced::Stopping => "the program is stopping",
    };

    Str::from_static(said)
}

/// A refusal saying `why`.
fn refused(why: Str) -> Called {
    Called::Refused(why)
}
