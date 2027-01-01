//! Host-side supervision engine for [`Daemons`](crate::Daemons): private `DaemonsControl` child actor, dynamic
//! `PublishedHead` validation and JSON-to-Plain encoding, dependency DAG planning, and lifecycle state machine
//! (ADR-0075, ADR-0076).

pub(crate) mod controller;
mod encode;
mod graph;
mod lifecycle;
