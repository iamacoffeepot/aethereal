//! What runs over the actor runtime alone, the `mail` feature's: [`Tooling`] and its kinds, the [`Holder`]s'
//! [`Table`] and its scopes, the [`ToolResponse`] a tool's method returns, the [`ForwardedCall`] a worker keeps while
//! another actor answers, the check that a sheet's flags fit its input, and [`Tools`], the engine's root of them.

mod flags;
mod forwarded;
mod holder;
mod input;
#[cfg(all(test, feature = "host"))]
mod macros_tests;
mod response;
mod scoped;
mod table;
mod tooling;
mod tools;

pub use flags::FlagsFault;
pub use forwarded::ForwardedCall;
pub use holder::Holder;
pub use input::ToolInput;
pub use response::{DEFAULT_DECODE_BUDGET_BYTES, ToolError, ToolResponse};
pub use scoped::{ScopedTables, ToolScope};
pub use table::{HeldOutput, HeldTool, Table};
pub use tooling::{
    Call, Called, Caller, Offer, OfferScoped, Offered, ReplaceOffer, ReplaceOfferScoped, ToolFlag, ToolSheet, Tooling,
    Typed, Withdraw, WithdrawScoped,
};
pub use tools::{CallTool, Forwarding, ListTools, Sheets, Subscribe, Tools, ToolsSettings};
