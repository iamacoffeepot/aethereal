//! `#[events]`: the types of the arguments a screen's or part's methods take, declared for its `view!`, `subview!`,
//! and `part!`. A variant of the event enum holds the arguments its event copies, so it is written with their types;
//! the markup writes only their values, `self.select(item.id)`, and one macro cannot read another's input.
//!
//! Each `#[events]` impl emits per-method `EventArg<HASH, INDEX>` impls on the screen or part type, keyed by the
//! 128-bit FNV-1a hash of the method name. Multiple `#[events] impl Screen` blocks can live across any number of
//! modules, and `view!`, `subview!`, and `part!` resolve argument types through `aethereal_ui::__private::EventArg`
//! with zero extra imports.
//!
//! ```text
//! #[events] impl Inventory { fn select(&mut self, turn: &mut Turn<…>, item: ItemId) -> Result<(), Fault> }
//!     ──> impl EventArg<HASH("select"), 0> for Inventory { type Type = ItemId; }
//! ```

mod check;
mod emit;

use proc_macro2::TokenStream;

/// Expands `#[events]` on `item`, an inherent impl of a screen or part.
pub fn expand(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let expanded = check::methods(attribute, item).map(|methods| emit::events(&methods));

    expanded.unwrap_or_else(syn::Error::into_compile_error)
}

/// 128-bit FNV-1a hash of `method` name used as the const-generic key for `aethereal_ui::__private::EventArg`.
pub fn method_hash(name: &str) -> u128 {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET;
    for byte in name.as_bytes() {
        hash ^= u128::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }

    hash
}
