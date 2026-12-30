//! How fast the stage's time goes, and how fast the character does.

use aethereal_data::Plain;

/// What a step goes on by unless told: one frame at 60 a second.
pub const FRAME_NANOS: u64 = 16_666_667;

/// The fastest a character is sent, in metres a second: a fast run.
pub const MOST_LOCOMOTION_METERS_PER_SECOND: f32 = 5.0;

/// How fast the stage's time goes, for one of the engine's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "ichor.viewer.speed_preset")]
pub enum SpeedPreset {
    /// A tenth.
    Tenth,
    /// A quarter.
    Quarter,
    /// A half.
    Half,
    /// As fast.
    #[default]
    Normal,
}

impl SpeedPreset {
    /// Each, slowest first.
    pub const ALL: [Self; 4] = [Self::Tenth, Self::Quarter, Self::Half, Self::Normal];

    /// What `SetTimeScale` takes for it.
    #[must_use]
    pub const fn scale(self) -> f32 {
        match self {
            Self::Tenth => 0.1,
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::Normal => 1.0,
        }
    }

    /// Its name on a button.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tenth => "0.1x",
            Self::Quarter => "0.25x",
            Self::Half => "0.5x",
            Self::Normal => "1x",
        }
    }
}

/// How a character goes along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "ichor.viewer.locomotion_mode")]
pub enum LocomotionMode {
    /// It stands.
    #[default]
    Idle,
    /// It walks.
    Walk,
    /// It jogs.
    Jog,
    /// It runs.
    Run,
}

impl LocomotionMode {
    /// Each, slowest first.
    pub const ALL: [Self; 4] = [Self::Idle, Self::Walk, Self::Jog, Self::Run];

    /// How fast it goes when it is picked, in metres a second.
    #[must_use]
    pub const fn meters_per_second(self) -> f32 {
        match self {
            Self::Idle => 0.0,
            Self::Walk => 1.4,
            Self::Jog => 2.6,
            Self::Run => 4.0,
        }
    }

    /// The one whose speed is nearest `meters_per_second`. Whatever moves at all is not idle.
    #[must_use]
    pub fn of(meters_per_second: f32) -> Self {
        let halfway = |slower: Self, faster: Self| (slower.meters_per_second() + faster.meters_per_second()) * 0.5;
        if meters_per_second <= 0.0 {
            Self::Idle
        } else if meters_per_second < halfway(Self::Walk, Self::Jog) {
            Self::Walk
        } else if meters_per_second < halfway(Self::Jog, Self::Run) {
            Self::Jog
        } else {
            Self::Run
        }
    }

    /// Its name on a button.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Walk => "Walk",
            Self::Jog => "Jog",
            Self::Run => "Run",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LocomotionMode, MOST_LOCOMOTION_METERS_PER_SECOND};

    #[test]
    fn a_speed_is_of_the_mode_it_was_picked_by() {
        // Catches a mode whose own speed falls on the far side of a bound, so that the button pressed is not the one lit.
        for mode in LocomotionMode::ALL {
            assert_eq!(LocomotionMode::of(mode.meters_per_second()), mode);
        }
        assert_eq!(LocomotionMode::of(0.05), LocomotionMode::Walk);
        assert_eq!(LocomotionMode::of(MOST_LOCOMOTION_METERS_PER_SECOND), LocomotionMode::Run);
    }
}
