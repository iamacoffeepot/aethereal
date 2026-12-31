//! What runs over the actor runtime alone, the `mail` feature's: [`Tooling`] and its kinds, the [`Holder`]s'
//! [`Table`] and its scopes, the [`ToolRouter`] typed dispatcher, the [`ForwardedCall`] a worker keeps while another
//! actor answers, the [`CommandLine`] a tool's input is read by, and [`Tools`], the engine's root of them.

mod command;
mod forwarded;
mod holder;
mod input;
#[cfg(all(test, feature = "host"))]
mod macros_tests;
mod router;
mod scoped;
mod table;
mod tooling;
mod tools;

pub use command::{
    CommandError, CommandLine, FlagsFault, Usage, first_sentence, help_listing, print_image, print_value, split_words,
};
pub use forwarded::ForwardedCall;
pub use holder::Holder;
pub use input::ToolInput;
pub use router::{DEFAULT_DECODE_BUDGET_BYTES, ToolError, ToolHandler, ToolResponse, ToolRouter};
pub use scoped::{ScopedTables, ToolScope};
pub use table::{HeldOutput, HeldTool, Table};
pub use tooling::{
    Call, Called, Caller, Offer, OfferScoped, Offered, ToolFlag, ToolSheet, Tooling, Typed, Withdraw, WithdrawScoped,
};
pub use tools::{CallTool, Forwarding, ListTools, Sheets, Subscribe, Tools, ToolsSettings};
