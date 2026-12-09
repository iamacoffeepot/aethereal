//! What the runtime's tools read of the answers they are given: a view's answer, and an artifact the journal read.

use aethereal_actor::{Answered, Turn};
use aethereal_bloomery_journal::ArtifactRead;
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_reactor::{ViewName, ViewQueried, from_bare};
use aethereal_data::{Bare, Decode, Digest, Kind, KindId, Plain, Str, text};

/// The answer of type `A` the view `view` gave, or why there is none.
pub fn view_answer<A: Kind + Decode<Bare>, T>(
    view: ViewName,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, T>,
) -> Result<A, Str> {
    match answered {
        Answered::Yes(ViewQueried::Answer { kind_id, payload, .. }) if kind_id == KindId::of::<A>() => {
            from_bare::<A>(turn.read(&payload)).map_err(|error| text!("{view}'s answer: {error}"))
        }
        // A view deployed under this name from another layout of its answer is not read as this one.
        Answered::Yes(ViewQueried::Answer { .. }) => Err(text!("{view} answered in another layout")),
        Answered::Yes(ViewQueried::Fault { detail }) => Err(text!("{view} refused: {}", turn.read_utf8(&detail))),
        Answered::Yes(ViewQueried::NotDeployed) => Err(text!("{view} is not deployed in the active reactor set")),
        Answered::Yes(ViewQueried::Faulted) => Err(text!("{view} faulted")),
        Answered::No(why) => Err(text!("{view} did not answer: {why:?}")),
    }
}

/// The artifact of kind `K` the journal answered a read of `digest` with, or why it is none: one it keeps no artifact
/// of, keeps as another kind, or in bytes that do not read as one.
pub fn artifact<K: Kind + Plain, T>(
    digest: Digest,
    answered: Answered<ArtifactRead>,
    turn: &mut Turn<'_, T>,
) -> Result<K, Str> {
    let (kind_key, kind_id, payload) = match answered {
        Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload }) => (kind_key, kind_id, payload),
        Answered::Yes(ArtifactRead::Missing) => return Err(text!("the journal keeps no artifact {digest}")),
        Answered::Yes(ArtifactRead::Corrupt) => return Err(text!("the journal's artifact {digest} is corrupt")),
        Answered::Yes(ArtifactRead::Failed) => return Err(text!("the journal could not read the artifact {digest}")),
        Answered::No(why) => return Err(text!("the journal did not answer a read of {digest}: {why:?}")),
    };

    // A reference names an artifact only as it was written: another kind under its digest is not the one asked for.
    let is_key = kind_key == K::KEY;
    let is_layout = kind_id == KindId::of::<K>();
    if !(is_key && is_layout) {
        return Err(text!("the journal's artifact {digest} is no {}", K::NAME));
    }

    unpack::<K>(turn.read(&payload)).map_err(|error| text!("the journal's artifact {digest} does not read: {error}"))
}
