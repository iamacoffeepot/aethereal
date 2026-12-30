//! What the files of a mount are kept in (ADR-0032).

use crate::{FileMount, Namespace};
use aethereal_actor::ProtocolRef;
use aethereal_data::Bound;

/// What a request of a mount is done through.
#[derive(Debug, Clone, Copy, Bound)]
pub enum Backing {
    /// The actor registered for its kind, which is asked it.
    Mounted(ProtocolRef<FileMount>),
    /// The host's storage, by a job, for a namespace no actor is registered for.
    Stored(Namespace),
}
