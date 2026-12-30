use aethereal_data::Plain;

/// Told to [`Stage`](crate::Stage): how fast its time goes beside the engine's. It opens at 1. At 0 it is paused:
/// nobody moves and the air stands, while the camera, a turn to a mood, and whoever enters go on, and a wind or an
/// intent told is taken up once time passes again. One that is negative or not finite is logged and dropped.
///
/// A rig runs at most eight steps of a 120th of a second for each frame, so at 60 frames a second characters go no
/// faster than at 4.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.set_time_scale")]
pub struct SetTimeScale {
    /// How much of the stage's time passes for each of the engine's.
    pub scale: f32,
}

impl SetTimeScale {
    /// Whether it is finite and does not run time backward.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        self.scale.is_finite() && self.scale >= 0.0
    }
}

/// Told to [`Stage`](crate::Stage): moves its time on by exactly so much at the next `Tick`, beside what its scale lets
/// pass, and so by nothing else while it is paused. Several told before one `Tick` add up. One that would take them past
/// ten seconds is logged and dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.step_stage")]
pub struct StepStage {
    /// How much time passes. At 0 none does.
    pub delta_nanos: u64,
}
