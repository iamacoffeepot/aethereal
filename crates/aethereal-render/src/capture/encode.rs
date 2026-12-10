//! The blocking actor that writes a frame's PNG: spawned per capture by [`CaptureTool`] (ADR-0043, ADR-0072).

use super::{CaptureTool, image};
use crate::readback::Region;
use aethereal_actor::{BlockingTurn, Bytes, Fault, actor};
use aethereal_data::{Bound, Plain};

/// Cuts `region` out of `pixels`, a frame's RGBA rows `frame_width` wide, shrinks it to `width` by `height`, and
/// writes it as a PNG, put as a blob.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.encode")]
pub struct Encode {
    pub pixels: Bytes,
    pub frame_width: u32,
    pub region: Region,
    pub width: u32,
    pub height: u32,
}

/// What [`PngEncoder`] answers with: the PNG.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.encoded")]
pub struct Encoded {
    pub png: Bytes,
}

/// Why PNG encoding failed: the PNG could not be written or put in the blob store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.unencoded")]
pub struct Unencoded;

/// What a [`PngEncoder`] begins from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.png_encoder_config")]
pub struct PngEncoderConfig;

/// Keyed blocking child of [`CaptureTool`] that shrinks and PNG-encodes one captured frame off the step thread
/// (ADR-0043, ADR-0072).
#[derive(Debug, Plain)]
#[kind(name = "aether.render.png_encoder")]
pub struct PngEncoder;

#[actor(blocking, parent = CaptureTool, key = u64)]
impl PngEncoder {
    fn begin(_: PngEncoderConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn encode(&mut self, req: Encode, turn: &mut BlockingTurn<'_, Self>) -> Result<Encoded, Fault> {
        let (turn, pool) = turn.split();
        let rgb = image::shrunk(turn.read(&req.pixels), req.frame_width, req.region, req.width, req.height);
        // A guess at the PNG's size, which it grows past when it must.
        let buffer = Vec::from(pool.buffer(rgb.len() / 2));
        let Ok(png) = image::png(&rgb, req.width, req.height, buffer) else {
            turn.close();
            return Err(Fault::new(&Unencoded)?);
        };
        let Ok(png) = turn.put(png) else {
            turn.close();
            return Err(Fault::new(&Unencoded)?);
        };
        turn.close();

        Ok(Encoded { png })
    }
}
