//! Characters, landmarks, and the ground, drawn as watercolour and pencil (ICDR-0001, ICDR-0004).
//!
//! [`Stage`] is a root that owns a picture, on a window or in a texture ([`StageTarget`]): its passes, its mood, its camera, and its lights. An author asks it
//! to [`Enter`] a [`Character`], and to [`Replace`] or [`Leave`] one, and lays the ground with [`SetGround`]. Whoever
//! inhabits a character sends its [`Intent`](aethereal_ichor_rig::Intent) in a [`Direct`]. Each entity is drawn by a
//! [`Performer`] of its own.
//!
//! [`SetTimeScale`] slows or pauses one stage's time, and [`StepStage`] moves it on by a frame.
//!
//! What the world adds by itself, as grass, water, or a sky, asks for [`Share`] and joins the passes [`Census`],
//! [`Surfaces`], and [`Veils`], with programs that import the shader package [`shaders::PACKAGE`].

#![forbid(unsafe_code)]

mod clock;
#[cfg(all(any(test, feature = "harness"), feature = "host", not(target_arch = "wasm32")))]
pub mod desk;
mod entity;
mod ground;
mod hand;
#[cfg(feature = "host")]
mod layout;
mod light;
mod likeness;
mod look;
mod material;
mod mood;
mod mount;
mod passes;
mod performer;
#[cfg(feature = "host")]
pub mod shaders;
mod share;
mod stage;
#[cfg(all(test, feature = "host", not(target_arch = "wasm32")))]
mod tests;
mod wind;

pub use clock::{SetTimeScale, StepStage};
pub use entity::{Character, CharacterRefused, Direct, Enter, Entered, EntityId, Leave, Left, Replace, Replaced};
pub use ground::{GroundRefused, Grounded, SetGround};
pub use light::{EntityLights, LocalLight, MOST_LIGHTS, MOST_SOLES};
pub use likeness::{Canvas, Complexion, Face, Likeness, MOST_WASHES, Mane, Wash};
pub use look::Look;
pub use material::{Material, Medium};
pub use mood::{SetMood, StorybookMood};
pub use mount::{Chinks, Mount};
pub use passes::{
    Casts, Census, Compose, Glare, Glow, GlowAcross, GlowAcrossWide, GlowDown, Halo, Inked, SoftenAcross, SoftenDown,
    Surfaces, Veils,
};
pub use performer::Performer;
pub use share::{SceneBindings, Share, Shared};
pub use stage::{Opens, Output, OutputTexture, Resize, Stage, StageConfig, StageSettings, StageTarget};
pub use wind::SetWind;
