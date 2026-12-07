//! A stack (ADR-0035): a program's own actor, one for each port, which alone serves that port. It asks `Tcp` to
//! listen, accepts each connection, reads and writes HTTP/1.1 on every connection itself, and passes each request
//! through its layers, in order, to the last, which answers it: its handler, or its routes' handler. The response goes
//! back through the layers in reverse.
//!
//! A pure layer, a [`Layer`], is a value the stack keeps for each open connection and calls as a function in its own
//! turn. An actor layer is an actor of its own, whose state is shared between connections: it handles [`Inbound`] and
//! [`Outbound`], and the stack asks it and parks the request until it answers. The last layer is a handler, or a routes
//! type whose [`Router`](crate::Router) picks the handler by method and path. A handler is an actor that lists
//! [`Request`], asked through its reference, and reads the body through the request's [`BodyHandle`]: whole, or as an
//! [`InboundBody`] stream. It may answer with a body streamed from a source, as an [`OutboundBody`] stream. The stack
//! lists its layers as one tuple of types, read by [`layers`]; what it holds and does is [`Serving`], into which each of
//! its handlers of HTTP's and TCP's kinds, and of its actor layers' answers, is one call.
//!
//! Those calls are written by [`stack!`](crate::stack!), which leaves the stack only its type, its layers, and what it
//! does with its listen's answer. A handler on a port on the loopback checks the `Origin` a request is sent from with
//! [`origin`], as a page in a browser on the machine may otherwise reach it.

mod actor;
mod chunk;
mod forward;
mod gather;
mod head;
mod inbound_body;
mod last;
mod layer;
mod layers;
mod message;
pub mod origin;
mod outbound_body;
mod pooled;
mod response_head;
mod serving;
mod settings;
mod walks;

pub use actor::{
    Inbound, InboundPart, InboundParts, Inward, Outbound, OutboundPart, OutboundParts, Outward, Parked, ParkedPart,
    ParkedResponse, PartStep,
};
pub use gather::{Gather, Gathered, Gathering};
pub use head::{Credentials, Head};
pub use inbound_body::{BodyBytes, BodyLength, BodyRead, InboundBody, ReadBody};
pub use last::{AskedBy, Handed, HandlerList, LastLayer, Picked, Reach, Unrouted};
pub use layer::{BodyPart, Layer, LayerForm, Leaving, Refused, Step};
pub use layers::{Entered, FoundLayers, LayerList, Layers, Slot, Unlayered, WalkedBy, layers};
pub use message::{BodyHandle, Request, Response, ResponseBody, ResponseHead};
pub use outbound_body::{OutboundBody, ResponseBytes, ResponseLength, SendBody, SourceEnd, StreamedBody};
pub use serving::{Answering, Binding, Deadline, Listened, Sending, Serving, Unlistened};
pub use settings::StackSettings;
pub use walks::{Ask, Formed, FoundBy, Returned, Taker, Walked, Walks, WalksFor};

/// The crates [`stack!`](crate::stack!) names its paths through, so a crate that invokes it depends on neither for it.
#[doc(hidden)]
pub use aethereal_actor as __actor;
#[doc(hidden)]
pub use aethereal_tcp as __tcp;

use aethereal_actor::{Actor, Handles, Speaks};
use layer::Passed;

/// What an actor that serves one port is: one that answers a request's body whole, which only a stack does.
pub trait Stack: Actor + Handles<Gather> {}

/// Who a handler takes its request from, and an actor layer its ask: an actor whose type answers [`Gather`], which is
/// what a stack does (ADR-0058). A stack's type names its handlers, so a handler cannot name its stacks back; this
/// names what they do.
pub type FromStack = Speaks<Gathering>;
