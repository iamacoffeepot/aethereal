//! What the runtime's tools read of the answers they are given: a view's answer, and an artifact the journal read.

use aethereal_actor::{Answered, Turn};
use aethereal_bloomery_journal::ArtifactRead;
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_reactor::{View, ViewQueried, from_bare};
use aethereal_data::{Digest, Kind, KindId, Plain, Str, text};

/// Extension methods on [`Turn`] for decoding answered view queries and journal artifact reads.
pub trait Asked {
    /// The answer of view `V`, or why there is none.
    fn view_answer<V: View>(&self, answered: Answered<ViewQueried>) -> Result<V::Answer, Str>;

    /// The artifact of kind `K` the journal answered a read of `digest` with, or why it is none: one it keeps no
    /// artifact of, keeps as another kind, or in bytes that do not read as one.
    fn artifact<K: Kind + Plain>(&self, digest: Digest, answered: Answered<ArtifactRead>) -> Result<K, Str>;
}

impl<T> Asked for Turn<'_, T> {
    fn view_answer<V: View>(&self, answered: Answered<ViewQueried>) -> Result<V::Answer, Str> {
        let view = V::NAME;
        match answered {
            Answered::Yes(ViewQueried::Answer { kind_id, payload, .. }) if kind_id == KindId::of::<V::Answer>() => {
                from_bare::<V::Answer>(self.read(&payload)).map_err(|error| text!("{view}'s answer: {error}"))
            }
            // A view deployed under this name from another layout of its answer is not read as this one.
            Answered::Yes(ViewQueried::Answer { .. }) => Err(text!("{view} answered in another layout")),
            Answered::Yes(ViewQueried::Fault { detail }) => Err(text!("{view} refused: {}", self.read_utf8(&detail))),
            Answered::Yes(ViewQueried::NotDeployed) => Err(text!("{view} is not deployed in the active reactor set")),
            Answered::Yes(ViewQueried::Faulted) => Err(text!("{view} faulted")),
            Answered::No(why) => Err(text!("{view} did not answer: {why:?}")),
        }
    }

    fn artifact<K: Kind + Plain>(&self, digest: Digest, answered: Answered<ArtifactRead>) -> Result<K, Str> {
        let (kind_key, kind_id, payload) = match answered {
            Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload }) => (kind_key, kind_id, payload),
            Answered::Yes(ArtifactRead::Missing) => return Err(text!("the journal keeps no artifact {digest}")),
            Answered::Yes(ArtifactRead::Corrupt) => return Err(text!("the journal's artifact {digest} is corrupt")),
            Answered::Yes(ArtifactRead::Failed) => {
                return Err(text!("the journal could not read the artifact {digest}"));
            }
            Answered::No(why) => return Err(text!("the journal did not answer a read of {digest}: {why:?}")),
        };

        // A reference names an artifact only as it was written: another kind under its digest is not the one asked for.
        let is_key = kind_key == K::KEY;
        let is_layout = kind_id == KindId::of::<K>();
        if !(is_key && is_layout) {
            return Err(text!("the journal's artifact {digest} is no {}", K::NAME));
        }

        unpack::<K>(self.read(&payload))
            .map_err(|error| text!("the journal's artifact {digest} does not read: {error}"))
    }
}
