//! The link to engines (ADR-0038, ADR-0040): an engine's tools, handed to its hub over TCP. The crate holds both ends
//! of one protocol, and a program lists the end it is.
//!
//! In an engine, the tools are held by [`Tools`], the [`Holder`] every engine lists, which any actor may [`Offer`]
//! tools at its typed path, `path::<Tools>(())`, as it would `Mcp` in a hub (ADR-0053). [`Link`] subscribes to it,
//! hands its hub each set it hears, and asks it for each call the hub sends. It dials its hub once, as it begins, with
//! the [`Token`] its hub minted for it, its required setting `--link.hub-token`, and ends its program when the link
//! ends: no engine outlives its link. A trusted engine's link carries chat as well (ADR-0057): an actor of the engine,
//! the dev overlay's chat relay in an engine that lists one, [`Listen`]s to what the hub shows it of the sessions, and
//! tells `Link` the sessions' `Chat` its owner did, which it writes up.
//!
//! In a hub, [`Engines`] listens for engines, mints the tokens they link with, and keeps an [`Engine`] beneath itself
//! for each one linked, keyed by its id. A token is good for one `Hello`: an engine is listed only once `Engines` has
//! taken the token its `Hello` brought. It spawns engines from the hub's store too, a [`Spawned`] beneath itself for
//! each, which launches its binary from the `Store` and starts it through `Processes`, so a hub that spawns lists
//! both. The hub's tools ask `Engines` to [`ListEngines`], to [`MintFor`], to [`SpawnFor`], or to
//! [`TerminateEngine`], [`GrantEngine`], or [`RevokeEngine`], and ask an engine at `path::<Engine>(id)` to
//! [`DescribeEngine`] or to [`CallEngine`]. For a session, they first ask `Engines` for [`AccessOf`], reaching the
//! engines that session started and any trusted engine the owner granted it access to.
//!
//! A trusted engine's chat reaches the sessions through [`ChatToSessions`], a root a hub that runs sessions lists after
//! `Engines` and `Sessions`: it asks `Engines` to [`HearTrusted`], is told each [`TrustedEngine`], those linked already
//! among them, and tells each [`ChatTo`] the sessions, which the engine then tells that it joined and each chat frame,
//! from its own actor. `Engines` and its engines name nothing that hears them, so a hub that runs no sessions lists no
//! such root.
//!
//! Each token and spawn is asked for by a caller of the hub's tools, the owner or a session, and the engine that links
//! with it is [`Trust`]ed only when the owner asked (ADR-0057). `Engines` decides it as the engine's token is taken,
//! and its [`Engine`] keeps it; the engine never says what it is.
//!
//! Behind the `tools` feature, `EngineTools` is the hub's tools for the agent: `list_engines`, `describe_engine`,
//! `call_tool`, `mint_token`, `spawn_engine`, `place_modules`, `terminate_engine`, `grant_engine`, and
//! `revoke_engine`, which a hub lists in its toolbox after `Engines`.
//! It converts JSON to an engine's bytes with the sheets the engine sent, so the hub needs no kind of the engine's.
//!
//! Only tools cross the link: each frame is one plain kind's bytes in a `LengthPrefixed` frame of `Tcp`'s, an [`Up`]
//! from the engine or a [`Down`] from the hub. A connection opens with [`Up::Hello`], which names the [`REVISION`] the
//! engine speaks and brings its token, and then [`Up::Sheets`], every tool the engine holds, which it writes again
//! whole after every change. Each set has `Tools`'s revision, and each [`Down::Call`] names the set the hub converted
//! it with, so the engine refuses a call of a set it has changed since. A call carries the time it has left,
//! [`Within`], before the deadline of the request it answers: `Engine` frees its slot when that time comes, and `Link`
//! stops waiting for `Tools` then (ADR-0041).
//!
//! `Link` needs nothing of its host but `Tcp`, so it is bootstrapped for every host. `Engines` needs the host's
//! [`Randomness`](aethereal_actor::Randomness) too, which each native host's crate serves as it bootstraps it. Their settings, the sections `link`
//! and `engines`, are their configs. A toolbox in an engine is listed after `Tools`, and `Link` after `Tools` and
//! `Tcp`:
//!
//! ```
//! # use aethereal_actor::Ordered;
//! # use aethereal_link::Link;
//! # use aethereal_tcp::Tcp;
//! # use aethereal_tools::{Toolbox, Tools};
//! # fn ordered<R: Ordered<I>, I>() {}
//! ordered::<(Toolbox<(), Tools>, (Link, (Tools, (Tcp, ())))), _>();
//! ```
//!
//! Before `Tools`, it does not build:
//!
//! ```compile_fail
//! # use aethereal_actor::Ordered;
//! # use aethereal_link::Link;
//! # use aethereal_tcp::Tcp;
//! # use aethereal_tools::Tools;
//! # fn ordered<R: Ordered<I>, I>() {}
//! ordered::<(Tools, (Link, (Tcp, ()))), _>();
//! ```
//!
//! [`Holder`]: aethereal_tools::Holder
//! [`Offer`]: aethereal_tools::Offer
//! [`Tools`]: aethereal_tools::Tools

mod chat_to_sessions;
mod engines;
mod frames;
mod limits;
mod link;
mod tickets;
mod token;
#[cfg(feature = "tools")]
mod tools;
mod trust;

pub use chat_to_sessions::ChatToSessions;
pub use engines::{
    AccessOf, Binding, Booting, CallEngine, ChatTo, Chatting, DescribeEngine, Described, Engine, EngineAccess,
    EngineConfig, EngineGranted, EngineList, EngineListing, Engines, EnginesSettings, ExitedEngine, Fetching,
    GrantEngine, Granting, HearTrusted, Hearing, Lapsing, LinkedAs, ListEngines, MintFor, MintToken, Minted, Minting,
    Origin, Patience, PlaceModules, Placing, RevokeEngine, Runs, Sent, Shown, Spawn, SpawnEngine, SpawnFor, Spawned,
    SpawnedConfig, TakeToken, TerminateEngine, Terminated, TokenFor, TrustedEngine, Unlistened, Vouching,
};
#[cfg(feature = "fuzz")]
pub use frames::read as read_frame;
pub use frames::{Down, Outcome, PORT, REVISION, Refusal, Up, Within};
pub use limits::{BlobBytesTooLow, ReadLimitTooLow};
pub use link::{
    Calling, Connecting, Link, LinkConfig, LinkSettings, LinkStart, Listen, Listening, NoToken, Sending, SessionGrant,
    Unlinkable,
};
pub use tickets::{
    ListenTickets, TicketAction, TicketActionWire, TicketComment, TicketContext, TicketEvent, TicketEventWire,
    TicketJoined, TicketMarkup, TicketRow, TicketStatus, TicketTo, Ticketed, Ticketing, TicketsListening,
};
pub use token::Token;
#[cfg(feature = "tools")]
pub use tools::{
    DescribeTools, DescribedTools, EngineAnswer, EngineAnswered, EngineCall, EngineDescription, EngineTools,
    EngineToolsConfig, JsonSheet, PlacedModules, SpawnedEngine, ToolSummary, ToolsShown,
};
pub use trust::Trust;
