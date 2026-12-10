//! The blocking actor that encodes a clip (ADR-0045, ADR-0072): owns the clip's H.264 encoder across every frame
//! without handing it back and forth, and finishes the MP4 as one blob once the last frame is in.

use super::RecordTool;
use super::video::{ClipEncoder, Unencodable};
use crate::capture::image;
use crate::readback::Region;
use aethereal_actor::{Beginning, BlockingTurn, Bytes, Fault, Given, Handle, Resource, actor};
use aethereal_data::{Bound, Plain};

/// A clip's live encoder, wrapped as a resource so [`ClipRecorder`] owns it in place across frames and takes it out
/// once to finish the MP4.
pub struct ActiveEncoder(Option<ClipEncoder>);

impl ActiveEncoder {
    /// Wraps `encoder` to hand into a new [`ClipRecorder`].
    #[must_use]
    pub const fn new(encoder: ClipEncoder) -> Self {
        Self(Some(encoder))
    }
}

impl Resource for ActiveEncoder {}

/// What a [`ClipRecorder`] begins from: the clip's encoder and the even frame dimensions it encodes at.
#[derive(Bound)]
#[kind(name = "aether.render.clip_recorder_config")]
pub struct ClipRecorderConfig {
    pub encoder: Given<ActiveEncoder>,
    pub width: u32,
    pub height: u32,
}

/// Cuts `region` out of `pixels`, a frame's RGBA rows `frame_width` wide, shrinks it to the clip's size, and encodes
/// it as the clip's frame `frame`.
#[derive(Bound)]
#[kind(name = "aether.render.encode_frame")]
pub struct EncodeFrame {
    pub frame: u32,
    pub pixels: Bytes,
    pub frame_width: u32,
    pub region: Region,
}

/// What [`ClipRecorder`] answers [`EncodeFrame`] with.
#[derive(Bound)]
#[kind(name = "aether.render.frame_encoded")]
pub enum FrameEncoded {
    Encoded,
    Refused(Unencodable),
}

/// Finishes the clip's MP4, every frame in it, and puts it as one blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.finish_clip")]
pub struct FinishClip;

/// What [`ClipRecorder`] answers [`FinishClip`] with: the clip's MP4, whole; that it did not fit the blob budget; or
/// why it could not be finished.
#[derive(Bound)]
#[kind(name = "aether.render.clip_finished")]
pub enum ClipFinished {
    Finished { mp4: Bytes },
    TooLarge,
    Refused(Unencodable),
}

/// Closes a [`ClipRecorder`] early when its clip fails or is abandoned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.cancel_clip")]
pub struct CancelClip;

/// Keyed blocking child of [`RecordTool`] that keeps the clip's [`ClipEncoder`] warm on one crew cache group across
/// every frame of the clip (ADR-0045, ADR-0072).
#[derive(Bound)]
#[kind(name = "aether.render.clip_recorder")]
pub struct ClipRecorder {
    encoder: Handle<ActiveEncoder>,
    width: u32,
    height: u32,
}

#[actor(blocking, parent = RecordTool, key = u64)]
impl ClipRecorder {
    fn begin(config: ClipRecorderConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let encoder = turn.take(config.encoder)?;

        Ok(Self { encoder, width: config.width, height: config.height })
    }

    #[request]
    fn encode_frame(&mut self, req: EncodeFrame, turn: &mut BlockingTurn<'_, Self>) -> Result<FrameEncoded, Fault> {
        let rgb = image::shrunk(turn.read(&req.pixels), req.frame_width, req.region, self.width, self.height);
        let Some(encoder) = turn.open(&mut self.encoder)?.0.as_mut() else {
            turn.close();
            return Ok(FrameEncoded::Refused(Unencodable::Failed));
        };
        let done = match encoder.encode(req.frame, &rgb) {
            Ok(()) => FrameEncoded::Encoded,
            Err(why) => {
                turn.close();
                FrameEncoded::Refused(why)
            }
        };

        Ok(done)
    }

    #[request]
    fn finish(&mut self, _: FinishClip, turn: &mut BlockingTurn<'_, Self>) -> Result<ClipFinished, Fault> {
        let Some(encoder) = turn.open(&mut self.encoder)?.0.take() else {
            turn.close();
            return Ok(ClipFinished::Refused(Unencodable::Failed));
        };
        let finished = match encoder.finish() {
            Ok(mp4) => turn.put(mp4).map_or(ClipFinished::TooLarge, |mp4| ClipFinished::Finished { mp4 }),
            Err(why) => ClipFinished::Refused(why),
        };
        turn.close();

        Ok(finished)
    }

    #[tell]
    fn cancel(&mut self, _: CancelClip, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}
