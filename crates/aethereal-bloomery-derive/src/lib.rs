//! Procedural attribute macros for Bloomery guests:
//!
//! - `#[program]` (ADR-0064): generates `impl Program` from a free function or an inherent `impl` block for
//!   `aethereal-bloomery-program`.
//! - `#[view]` and `#[reactor]` (ADR-0065): typed `#[on]` handler dispatch for `aethereal-bloomery-reactor`.
//! - `#[stage]` (Bloomery ADR-0003): stacked attribute above `#[actor(...)]` unifying `Stage`, `with(stage)`,
//!   `guest!(...)`, and the `bloomery.stages` custom section for `aethereal-bloomery-stage`.
//! - `#[agent]` (Bloomery ADR-0005): stacked attribute above `#[actor(...)]` (composing with `#[tools]`) unifying
//!   `Agent`, `with(agent)`, `guest!(...)`, and the `bloomery.agents` custom section for `aethereal-bloomery-agent`.

mod agent;
mod docs;
mod program;
mod reactor;
mod stage;

use proc_macro::TokenStream;
use syn::{ItemImpl, parse_macro_input};

/// Generates `impl Program` from a free function or an inherent `impl` block (ADR-0064).
///
/// Arguments:
/// - `name = "program.name"` or `name = CONST_EXPR` (required)
/// - `effects = EffectType` or `effects = (EffectA, EffectB)` (optional, sets `Mode = Sampled<(...)>`)
/// - `sampled` (optional bare flag, mutually exclusive with `effects`, sets `Mode = Sampled<()>`)
/// - `doc = "summary"` or `doc = CONST_EXPR` (optional; defaults to normalized `///` doc comments)
/// - `as = CustomIdent` (optional on free functions; rejected on `impl` blocks)
/// - `crate = path` (optional; defaults to `::aethereal_bloomery_program`)
#[proc_macro_attribute]
pub fn program(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as program::ProgramArgs);
    let item = parse_macro_input!(item as program::ProgramItem);
    program::expand(args, item).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Generates `impl View` and `impl OnFold<...>` for every `#[on]` method in an `impl` block (ADR-0065).
///
/// Arguments:
/// - `name = "view.name"` (required)
/// - `query = QueryType` (required)
/// - `answer = AnswerType` (required)
/// - `doc = "summary"` or `doc = CONST_EXPR` (optional; defaults to normalized `///` doc comments)
/// - `crate = path` (optional; defaults to `::aethereal_bloomery_reactor`)
///
/// Method attributes inside the `impl` block:
/// - `#[on]` on `fn(&mut self, event: E [, entry: &Entry [, env: &mut ViewEnv]]) -> Result<(), FaultError>` (sync or async)
/// - `#[on(artifact)]` on `fn(&mut self, reference: Ref<A> [, entry: &Entry [, env: &mut ViewEnv]]) -> Result<(), FaultError>`
/// - `#[query]` on `fn(&self, query: &Q) -> Result<A, FaultError>` (required)
/// - `#[snapshot]` on `fn(&self) -> Option<Vec<u8>>` (optional)
/// - `#[restore]` on `fn(&mut self, bytes: &[u8]) -> Result<(), FaultError>` (optional)
#[proc_macro_attribute]
pub fn view(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as reactor::ViewArgs);
    let impl_block = parse_macro_input!(item as ItemImpl);
    reactor::expand_view(args, impl_block).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Generates `impl Reactor` and `impl OnReaction<...>` for every `#[on]` method in an `impl` block (ADR-0065).
///
/// Arguments:
/// - `name = "reactor.name"` (required)
/// - `reads = ViewType` or `reads = (ViewA, ViewB)` (optional, defaults to `()`)
/// - `emits = EmitType` or `emits = (Event<E>, ...)` (optional, defaults to `()`)
/// - `config = ConfigType` (optional, defaults to `()`)
/// - `doc = "summary"` or `doc = CONST_EXPR` (optional; defaults to normalized `///` doc comments)
/// - `crate = path` (optional; defaults to `::aethereal_bloomery_reactor`)
#[proc_macro_attribute]
pub fn reactor(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as reactor::ReactorArgs);
    let impl_block = parse_macro_input!(item as ItemImpl);
    reactor::expand_reactor(args, impl_block).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Unifies a Bloomery `Stage` declaration with its `#[actor(...)]` block (Bloomery ADR-0003).
///
/// Arguments:
/// - `label = "..."` (required): static display label embedded in `bloomery.stages`.
/// - `input = Type` (optional, defaults to `()`): typed `Stage::Input` (`()`, any `Kind`, `AssetBundle<T>`, or `Extension<T>`).
/// - `probe_pin` (optional): sets `const SUPPORTS_PROBE_PIN: bool = true;`.
/// - `helpers(HelperA, HelperB)` (optional): internal helper actors exported alongside this stage in `guest!(...)`
///   without appearing in `bloomery.stages`.
/// - `bundle = false` (optional): omit the crate-level `stages!(...)` emission (for multi-stage `.wasm` crates that
///   call `stages!(StageA, StageB; helpers: ...)` once at crate root).
/// - `crate = path` (optional): override the `aethereal_bloomery_stage` crate path (used in internal tests).
#[proc_macro_attribute]
pub fn stage(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as stage::StageArgs);
    let item = parse_macro_input!(item as ItemImpl);
    stage::expand(args, item).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Unifies a Bloomery `Agent` declaration with its `#[actor(...)]` block (Bloomery ADR-0005).
///
/// Composes cleanly with `#[tools]` from `aethereal-tools` stacked on the same inherent `impl` block.
///
/// Arguments:
/// - `label = "..."` (required): static display label embedded in `bloomery.agents`.
/// - `prompt = "..."` (optional, defaults to `""`): default system or bootstrap prompt embedded in `bloomery.agents`.
/// - `on = [KindA, ...]` (optional, defaults to `[]`): journal or stage event types subscribed to at `0` LLM tokens.
/// - `helpers(HelperA, HelperB)` (optional): internal helper actors exported alongside this agent in `guest!(...)`
///   without appearing in `bloomery.agents`.
/// - `bundle = true|false` (optional, defaults to `true`): set `false` to omit the crate-level `agents!(...)` emission
///   in multi-agent `.wasm` crates that call `agents!(AgentA, AgentB; helpers: ...)` once at crate root.
/// - `crate = path` (optional): override the `aethereal_bloomery_agent` crate path (used in internal tests).
#[proc_macro_attribute]
pub fn agent(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as agent::AgentArgs);
    let item = parse_macro_input!(item as ItemImpl);
    agent::expand(args, item).unwrap_or_else(syn::Error::into_compile_error).into()
}
