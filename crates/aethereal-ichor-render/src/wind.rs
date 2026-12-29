use aethereal_data::Plain;
use aethereal_ichor_rig::Wind;

/// Told to [`Stage`](crate::Stage): the wind to turn to, which the air takes up over a few seconds. What sways is what
/// a [`Material`](crate::Material) says does, and until this is told the only wind is from who goes by. One with a
/// number out of its range is logged and dropped.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ichor.render.set_wind")]
pub struct SetWind {
    /// The wind.
    pub wind: Wind,
}
