//! The effects a sampled program asks of its host beyond the driver's clock (ADR-0064, §7), and the handlers that
//! serve them: the bridge between the program runtime and the capabilities a host runs.
//!
//! `aethereal-mobius-program` knows an [`Effect`](aethereal_mobius_program::Effect) only as a kind it relays, and a capability such
//! as `aethereal-http` knows nothing of programs. Each effect here is a module of its own holding both halves: its
//! contract, plain data a module built for WebAssembly writes and reads, and a way for a program to ask it; and, behind
//! the feature of the same name, the host's handler that serves it over its capability, registering with the
//! [`Driver`](aethereal_mobius_program::Driver) for the request's kind.
//!
//! - [`https`]: a fetch over TLS, sent with a secret the host lends by name and the program never sees. Behind the
//!   `https` feature, its handler, `HttpsEffects`, serves it over the HTTP capability's client (ADR-0067, §5).
//! - [`tools`]: listing the tools the engine holds, and calling one. Behind the `tools` feature, its handler,
//!   `ToolsEffects`, serves them over the engine's `Tools` root (ADR-0053).
//!
//! Without a handler's feature the crate is its contracts alone, `no_std`, so a program's module depends on it with
//! nothing of the host: no capability, no store of secrets, and no actor runtime.

#![cfg_attr(not(any(feature = "https", feature = "tools")), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod https;
pub mod tools;
