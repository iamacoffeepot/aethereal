//! The passes of the stage's two frames, named by type (ICDR-0001).

use aethereal_data::Plain;
use aethereal_render::pass::Pass;

/// The key light's shadow, a frame of its own that ends on a texture.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.casts")]
pub struct Casts;

/// Whose each pixel is, and how much ink an edge there takes.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.census")]
pub struct Census;

/// Solids and sheets, shaded.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.surfaces")]
pub struct Surfaces;

/// The paper behind, and a line along each edge.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.inked")]
pub struct Inked;

/// Veils, summed by their optical depth.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.veils")]
pub struct Veils;

/// What is brighter than paper.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.glare")]
pub struct Glare;

/// The glare blurred across.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.soften_across")]
pub struct SoftenAcross;

/// The glare blurred down.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.soften_down")]
pub struct SoftenDown;

/// The light that what the hand painted gives off (ICDR-0004).
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.glow")]
pub struct Glow;

/// That glow blurred across.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.glow_across")]
pub struct GlowAcross;

/// And down.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.glow_down")]
pub struct GlowDown;

/// It blurred across again, four times as wide.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.glow_across_wide")]
pub struct GlowAcrossWide;

/// And down as wide, with all three summed.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.halo")]
pub struct Halo;

/// The picture as it is shown.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.ichor.render.compose")]
pub struct Compose;

impl Pass for Casts {}

impl Pass for Census {}

impl Pass for Surfaces {}

impl Pass for Inked {}

impl Pass for Veils {}

impl Pass for Glare {}

impl Pass for SoftenAcross {}

impl Pass for SoftenDown {}

impl Pass for Glow {}

impl Pass for GlowAcross {}

impl Pass for GlowDown {}

impl Pass for GlowAcrossWide {}

impl Pass for Halo {}

impl Pass for Compose {}
