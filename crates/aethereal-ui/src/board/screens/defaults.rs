//! Type-level lists of [`DefaultPin`] guest screens for [`Screens`](super::Screens) (ADR-0054, ADR-0059).

use crate::{DefaultPin, PinLayer, PinName};
use aethereal_data::KindName;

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

/// A type-level list of bundled default guest screens that [`Screens`](super::Screens) submits to [`Library`] as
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

/// Returns the first [`DefaultSpec`] matching the deduplicated module index reported by `Defaulted::Unfit`.
#[cfg(feature = "board")]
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
