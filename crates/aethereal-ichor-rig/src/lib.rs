//! A character moved in fixed steps, and what its skin is drawn by (ICDR-0001, ICDR-0003).
//!
//! A [`Rig`] is made of a `Form` and a [`RigSpec`]. [`Rig::step`] moves it on by exactly [`STEP_NANOS`] toward an
//! [`Intent`], over a [`Ground`], and [`Rig::pose`] writes what is drawn between its last two steps: one [`DualQuat`]
//! for each bone, from rest space to world space.
//!
//! [`Air`] is the wind of a world and the [`Wake`]s of who moves through it, as one field over places (ICDR-0007).
//!
//! Nothing here reads a clock. The same calls in the same order give the same bits: everything is `f32` arithmetic and
//! `libm`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod air;
mod dual_quat;
mod easing;
mod figure;
mod foot;
mod ground;
mod habit;
mod intent;
mod posed;
mod refused;
mod rig;
mod spec;
mod strand;
#[cfg(test)]
mod tests;
mod turn;

pub use air::{Air, GUST_WAVES, MOST_WAKES, WAKE_REACH_METERS, Wake, Wave, Wind};
pub use dual_quat::DualQuat;
pub use ground::{Footing, Ground};
pub use intent::{Gaze, Intent, Wanted, Weighted};
pub use posed::{Contact, Posed};
pub use refused::RigRefused;
pub use rig::Rig;
pub use spec::{Chain, GazeJoint, Habit, Hinge, Leg, RigSpec, Sway};
pub use strand::MOST_BENT;

/// How long a step is: 120 of them make a second.
pub const STEP_NANOS: u64 = 8_333_333;

/// A step, in seconds.
const STEP_SECONDS: f32 = 1.0 / 120.0;
