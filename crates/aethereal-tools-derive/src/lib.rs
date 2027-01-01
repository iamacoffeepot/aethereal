//! Procedural macros for `aethereal-tools`:
//!
//! - `#[derive(ToolSpec)]`: derives `aethereal_tools::ToolSpec` from `///` doc comments and `#[tool(...)]`.
//! - `#[tools]` / `#[tool]`: turns an `impl` block into typed `tool_sheets()`, zero-allocation `dispatch_tool()`,
//!   and (with `#[tools(host)]`) `impl aethereal_tools::Tool`.

mod docs;
mod spec;
mod tools;

use proc_macro::TokenStream;
use syn::{DeriveInput, ItemImpl, parse_macro_input};

/// Derives `aethereal_tools::ToolSpec` for a tool input type.
///
/// Attributes on the type:
/// - `#[tool(output = OutType)]` (required): the tool's output type (`ToolOutput`).
/// - `#[tool(name = "tool_name")]` (optional): overrides the default `snake_case` name of the type.
/// - `#[tool(doc = ...)]` (optional): overrides the type's `///` doc comments for `ToolSpec::DOC` (string literal or `&'static str` constant expression).
/// - `#[tool(input = InType)]` (optional): overrides `type Input = Self`.
#[proc_macro_derive(ToolSpec, attributes(tool))]
pub fn derive_tool_spec(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    spec::expand(&input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Generates `tool_sheets()`, `dispatch_tool()`, and optionally `impl aethereal_tools::Tool` for an `impl` block
/// containing `#[tool]` methods.
///
/// When placed directly above `#[actor(...)]` on the same `impl` block, `#[tools]` also injects the `#[request]`
/// `Tooling` handler automatically so the actor and its tools live in one unified `impl` block.
///
/// Block attributes:
/// - `host`: also emit `impl aethereal_tools::Tool for Self`.
/// - `flagged`: default `#[tool(spec)]` methods in this block to `ToolSheet::of_spec`.
/// - `json`: default `#[tool(spec)]` methods in this block to `ToolSheet::json_spec` (default).
/// - `async`: make `dispatch_tool` return `Result<Reply<Called>, Fault>`, supporting both sync and `Reply::Later`
///   handlers in the same block.
/// - `prefix = "..."`: prepend a prefix to inline `#[tool]` method names when no explicit `name` is set.
#[proc_macro_attribute]
pub fn tools(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as tools::BlockArgs);
    let item = parse_macro_input!(item as ItemImpl);
    tools::expand(&args, item).unwrap_or_else(syn::Error::into_compile_error).into()
}
