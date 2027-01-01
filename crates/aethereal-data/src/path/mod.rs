//! Actor paths: where an actor stands (ADR-0008).

mod actor;
mod cut;
mod generation;
mod id;
mod key;
#[cfg(test)]
pub mod samples;
mod segment;
mod typed;

pub use actor::{ActorPath, PathTooDeep};
pub use generation::{Generation, generation_key_name, split_generation_key_name};
pub use id::ActorId;
pub use key::KeyName;
pub use segment::PathSegment;
pub use typed::{ActorKey, Instanced, Keyed, Singleton, Then, TypedKey};
