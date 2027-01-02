//! What a test of a screen is given, here and, by the feature `harness`, in the crates whose screens are built with the
//! library: a desk with a window and a renderer on a device that draws nothing, which a test adds its own roots to
//! (ADR-0036), and a driver of a screen on any desk.

mod desk;
mod driver;

pub use desk::{Desk, Kept, Opened, SURFACE};
pub use driver::{Driver, Screened, inspect, run_frames, send_action};
