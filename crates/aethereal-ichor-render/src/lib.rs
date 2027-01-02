//! Characters, landmarks, and the ground, drawn as watercolour and pencil (ICDR-0001, ICDR-0004).
//!
//! [`Stage`] owns a picture, on a window or in a texture ([`StageTarget`]): its passes, its mood, its camera, and its
//! lights. It is a root of a program, or a child of any actor that spawns one, a guest's among them. An author asks it to [`Enter`] a [`Character`], and to [`Replace`] or [`Leave`] one, and lays the ground with [`SetGround`]. Whoever
//! inhabits a character sends its [`Intent`](aethereal_ichor_rig::Intent) in a [`Direct`]. Each entity is drawn by a
//! [`Performer`] of its own.
//!
//! [`SetTimeScale`] slows or pauses one stage's time, and [`StepStage`] moves it on by a frame. [`SetSuspended`] has a
//! stage that nobody sees rest, and draw nothing.
//!
//! [`Close`] ends a stage, with its performers and a baker of its own, and so does the end of the actor it stands beneath.
//!
//! A guest that spawns a stage lists what runs beneath it in its `guest!`: [`Stage`], [`Performer`], and, unless it is
//! handed a baker ([`BakerSource`]), the baker's crate's `Baker` and `BakeWorker`. Only the `Bootstrap` that lists a
//! stage as a root, the desk its tests draw at, and the shader package need the `host` feature.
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
mod layout;
mod light;
mod likeness;
mod look;
mod material;
mod mood;
mod mount;
mod passes;
mod performer;
mod pick;
pub mod shaders;
mod share;
mod stage;
#[cfg(all(test, feature = "host", not(target_arch = "wasm32")))]
mod tests;
mod wind;

pub use clock::{SetSuspended, SetTimeScale, StepStage};
pub use entity::{
    Character, CharacterRefused, Direct, Enter, Entered, EntityId, Leave, Left, Prop, Replace, Replaced, Restyle,
    RestyleTarget, Restyled, SlotChange, Subject,
};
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
pub use pick::{
    CensusPixel, EntityHit, GroundHit, GroundSurface, Pick, Picked, PickedBone, decode_census_word, unproject_depth,
    uv_to_pixel,
};
pub use share::{SceneBindings, Share, Shared};
pub use stage::{
    BakerSource, Close, Opens, Output, OutputTexture, Resize, SetBaker, Stage, StageConfig, StageSettings, StageTarget,
};
pub use wind::SetWind;
