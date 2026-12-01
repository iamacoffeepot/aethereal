//! Replaying guest send-pin and carried-blob records.

use super::super::answering::Given;
use super::super::instance::Holdings;
use super::record;

use aethereal_actor::records::{self, OutHead, RefRecord, blob_at};
use aethereal_actor::{BlobId, Broke, Bytes, Pinning};

/// A pin on each blob the references in the piece of mail `bytes` name, each at where its reference begins in them,
/// which the call's `index`th send, of those `head` says it made, sends: each a blob the instance holds a reference to
/// in `holdings`, or `given` offered. Nothing when one is not, as the guest sent a reference it was not given, or the
/// records do not read back.
pub(super) fn send_pins(
    data: &[u8],
    head: &OutHead,
    index: u32,
    bytes: &[u8],
    holdings: &Holdings,
    given: &Given,
) -> Option<Vec<Pinning>> {
    let mut pins = Vec::new();
    for at in 0..head.refs {
        let reference = RefRecord::read(record(data, head.refs_at, at, RefRecord::BYTES)?)?;
        let is_this = reference.send == index;
        if is_this {
            let blob = blob_at(bytes.get(reference.at as usize..)?)?;
            let pin = holdings.pin(blob).or_else(|| given.offer(blob))?;
            pins.push((reference.at, pin));
        }
    }

    Some(pins)
}

/// A pin on each blob an actor's state taken out of a guest refers to, `bytes` as [`records::carried`] reads them:
/// each a blob `holdings` hold a reference to, or `offered` offers.
///
/// # Errors
///
/// [`Broke::Forged`] when one is not, and [`Broke::Garbled`] when they do not read back.
pub(in crate::guest) fn carried_pins(
    bytes: &[u8],
    holdings: &Holdings,
    offered: &[Bytes],
) -> Result<Vec<Bytes>, Broke> {
    let (_, blobs) = records::carried(bytes).ok_or(Broke::Garbled)?;
    let offer = |blob: BlobId| offered.iter().find(|offered| offered.id() == blob).cloned();
    let pins = blobs.into_iter().map(|blob| holdings.pin(blob).or_else(|| offer(blob)));

    pins.collect::<Option<_>>().ok_or(Broke::Forged)
}
