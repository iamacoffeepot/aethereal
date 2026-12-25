//! Passes named by types: the frame's maker and the actors that place things share a type, and a pass is named on the
//! wire by the type's id, as a kind is (ADR-0006, ADR-0025).

use aethereal_data::{Kind, KindId, Plain};

/// A pass of a frame, named by its type. A name mistyped, or renamed on one side, is a compile error, where a string
/// would join nothing.
///
/// ```
/// use aethereal_data::Plain;
/// use aethereal_render::pass::Pass;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.surfaces")]
/// struct Surfaces;
///
/// impl Pass for Surfaces {}
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a pass",
    label = "a pass is named by a type that implements `Pass`",
    note = "name a pass by a kind of its own: `impl Pass for {Self} {{}}`"
)]
pub trait Pass: Kind {}

/// A pass, by its type's id: what a placement joins and a frame lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.pass_name")]
pub struct PassName {
    id: KindId,
}

impl PassName {
    /// The name of the pass `P`.
    #[must_use]
    pub const fn of<P: Pass>() -> Self {
        Self { id: KindId::of::<P>() }
    }
}

/// The compute pass of the renderer's own main frame of each window, before [`Main`]: every dispatch that joins it runs
/// there, so what it writes is drawn in `Main` in the same `Render` (ADR-0026).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.compute")]
pub struct Compute;

impl Pass for Compute {}

/// The pass of the renderer's own main frame of each window that draws: everything drawn onto the window until an
/// actor makes a main frame of its own (ADR-0023, ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.main")]
pub struct Main;

impl Pass for Main {}

/// The pass the renderer adds to every window's main frame, its own or one an actor made, after the frame's last:
/// drawn onto what the frame drew there, with no depth, so what draws over the program, as an interface, draws there
/// whatever frame the program writes (ADR-0055).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.interface")]
pub struct Interface;

impl Pass for Interface {}

/// Declares one or more [`Pass`] marker types with explicit wire kind names, eliminating per-pass boilerplate.
///
/// ```
/// aethereal_render::pass!(pub struct Surfaces = "aether.doc.surfaces");
///
/// aethereal_render::pass! {
///     /// Shadow depth pass.
///     pub struct Shadow = "aether.doc.shadow";
///     /// Main colour pass.
///     struct Lighting = "aether.doc.lighting";
/// }
///
/// let _ = aethereal_render::pass::PassName::of::<Surfaces>();
/// let _ = aethereal_render::pass::PassName::of::<Shadow>();
/// let _ = aethereal_render::pass::PassName::of::<Lighting>();
/// ```
#[macro_export]
macro_rules! pass {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident = $kind:literal
    ) => {
        $crate::pass! {
            $(#[$meta])*
            $vis struct $name = $kind;
        }
    };
    (
        $(
            $(#[$meta:meta])*
            $vis:vis struct $name:ident = $kind:literal;
        )+
    ) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, ::aethereal_data::Plain)]
            #[kind(name = $kind)]
            $vis struct $name;

            impl $crate::pass::Pass for $name {}
        )+
    };
}

#[cfg(test)]
mod tests {
    use super::{Pass, PassName};
    use aethereal_data::Plain;

    #[derive(Plain)]
    #[kind(name = "aether.test.manual_pass")]
    struct ManualPass;

    impl Pass for ManualPass {}

    crate::pass!(struct MacroSingle = "aether.test.manual_pass");

    crate::pass! {
        struct MacroFirst = "aether.test.macro_first";
        struct MacroSecond = "aether.test.macro_second";
    }

    #[test]
    fn pass_macro_emits_identical_wire_pass_name_to_manual_derive() {
        // Catches any divergence in `KindId` hashing or `Pass` trait wiring emitted by `pass!`.
        assert_eq!(PassName::of::<MacroSingle>(), PassName::of::<ManualPass>());
        assert_ne!(PassName::of::<MacroFirst>(), PassName::of::<MacroSecond>());
    }
}
