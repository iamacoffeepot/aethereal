//! The stage's own programs, linked as the crate is built and so the same text in every build, and, with the `host`
//! feature, the shader package `aethereal_ichor_render`, which a program of the world's own links to be lit as the stage is
//! (ICDR-0001): `scene` is what [`SceneBindings`](crate::SceneBindings) names, bound in group 2; `air` is how the air
//! moves; `light`, `indirect`, and `media` shade by it; `brush` paints by a `RestPoint`; and `vertex` and `entity` draw
//! a skinned vertex.

#[cfg(feature = "host")]
use wesl_core::{StaticPackage, StaticPackageModule};

/// The renderer's package, where the generated code looks for what this one depends on.
#[cfg(feature = "host")]
mod aethereal_render {
    pub use ::aethereal_render::shaders as aethereal_render;
}

#[cfg(feature = "host")]
include!(concat!(env!("OUT_DIR"), "/aethereal_ichor_render.rs"));

/// The stage's own programs and effects, linked.
macro_rules! linked {
    ($($(#[$doc:meta])* $name:ident = $file:literal;)*) => {
        $($(#[$doc])* pub const $name: &str = include_str!(concat!(env!("OUT_DIR"), "/", $file, ".wgsl"));)*
    };
}

linked! {
    CASTS = "casts";
    CENSUS = "census";
    SURFACES = "surfaces";
    VEILS = "veils";
    INKED = "inked";
    GLARE = "glare";
    SOFTEN = "soften";
    GLOW = "glow";
    HALO = "halo";
    COMPOSE = "compose";
}
