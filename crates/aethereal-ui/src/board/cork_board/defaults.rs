//! Type-level lists of [`DefaultPin`] guest screens for [`CorkBoard`](super::CorkBoard) (ADR-0054, ADR-0059).

use crate::{DefaultPin, PinLayer, PinName};
use aethereal_actor::{Actor, Answer, Beginning, Bytes, DependsOn, Fault, Receives, path};
use aethereal_data::{KindName, Plain};
use aethereal_library::{Defaulted, Defaults, Library};

/// Context kept for [`CorkBoard`](super::CorkBoard)'s startup [`Defaults`] ask of [`Library`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.cork_board_defaulting")]
pub struct Defaulting;

/// Fault raised when the engine's blob store refuses a bundled default guest module at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.default_blob_refused")]
struct DefaultBlobRefused;

/// One default guest screen's metadata and embedded WASM bytes, flattened from a [`DefaultPins`] list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultSpec {
    pub name: PinName,
    pub kind: KindName,
    pub layer: PinLayer,
    pub wasm: &'static [u8],
}

impl DefaultSpec {
    /// Builds a spec from a [`DefaultPin`] type.
    #[must_use]
    pub const fn of<T: DefaultPin>() -> Self {
        Self { name: T::PIN, kind: T::NAME, layer: T::LAYER, wasm: T::WASM }
    }
}

/// A type-level list of bundled default guest screens that [`CorkBoard`](super::CorkBoard) submits to [`Library`] as
/// [`Defaults`] and pins on startup: `()` for none, one [`DefaultPin`], or a tuple of up to eight.
pub trait DefaultPins: 'static {
    /// The default screens to pin on startup, in declaration order.
    #[must_use]
    fn specs() -> Vec<DefaultSpec>;
}

impl DefaultPins for () {
    fn specs() -> Vec<DefaultSpec> {
        Vec::new()
    }
}

impl<T: DefaultPin> DefaultPins for T {
    fn specs() -> Vec<DefaultSpec> {
        vec![DefaultSpec::of::<T>()]
    }
}

/// Puts each unique module byte slice in `specs` as a blob and sends one [`Defaults`] ask to [`Library`].
///
/// Identical byte slices are deduplicated (preserving order) so multiple [`DefaultPin`] types exported by one shared
/// `.wasm` bundle are submitted once rather than tripping [`Defaulted::Twice`].
/// Returns the first [`DefaultSpec`] matching the deduplicated module index reported by [`Defaulted::Unfit`].
pub fn spec_for_module(specs: &[DefaultSpec], module: u32) -> Option<&DefaultSpec> {
    let mut unique: Vec<&'static [u8]> = Vec::with_capacity(specs.len());
    for spec in specs {
        if !unique.contains(&spec.wasm) {
            if u32::try_from(unique.len()).ok() == Some(module) {
                return Some(spec);
            }
            unique.push(spec.wasm);
        }
    }

    None
}

pub(super) fn ask_library<B, I>(specs: &[DefaultSpec], turn: &mut Beginning<'_, B>) -> Result<(), Fault>
where
    B: Actor + Receives<Answer<Defaulted, Defaulting>> + DependsOn<Library, I>,
{
    let mut unique: Vec<&'static [u8]> = Vec::with_capacity(specs.len());
    for spec in specs {
        if !unique.contains(&spec.wasm) {
            unique.push(spec.wasm);
        }
    }
    let mut modules: Vec<Bytes> = Vec::with_capacity(unique.len());
    for wasm in unique {
        let Ok(blob) = turn.put(wasm.to_vec()) else {
            return Err(Fault::new(&DefaultBlobRefused)?);
        };
        modules.push(blob);
    }
    turn.to(path::<Library>(())).ask(&Defaults { modules }, &Defaulting)?;

    Ok(())
}

macro_rules! tuple_defaults {
    ($($name:ident),+ $(,)?) => {
        impl<$($name: DefaultPin),+> DefaultPins for ($($name,)+) {
            fn specs() -> Vec<DefaultSpec> {
                vec![$(DefaultSpec::of::<$name>()),+]
            }
        }
    };
}

tuple_defaults!(A);
tuple_defaults!(A, B);
tuple_defaults!(A, B, C);
tuple_defaults!(A, B, C, D);
tuple_defaults!(A, B, C, D, E);
tuple_defaults!(A, B, C, D, E, F);
tuple_defaults!(A, B, C, D, E, F, G);
tuple_defaults!(A, B, C, D, E, F, G, H);
