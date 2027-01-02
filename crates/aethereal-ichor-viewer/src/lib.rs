//! A viewer of Ichor's characters, to place in a screen of any program (ICDR-0010).
//!
//! A `Stage` draws into a texture of its own, and this crate shows that texture and says what the stage is to do:
//!
//! ```text
//! Viewport (a part)    the picture, and the controls of its camera, playback, light, and air
//! Inspector (a part)   a Viewport beside a drawer of the assets that can be opened in it
//!     ──> StageCommand ──> driver::send ──> Stage
//! ```
//!
//! Both are parts (ADR-0056), so they send no mail: each control hands up the one [`StageCommand`] it stands for, and
//! the screen that holds the part sends it with [`driver::send`]. All that they show is in a [`ViewerState`], which is
//! plain data and has no turn, so what a control does is tested without a stage.
//!
//! Once a tick the screen also asks [`Viewport::advance`] whether the camera moved, and [`Viewport::laid_out`] whether
//! the picture's box did.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
// The markup macros write `::std::vec` in what they expand to.
extern crate std;

pub mod camera;
pub mod canvas;
pub mod driver;
pub mod inspector;
pub mod lookdev;
pub mod pick;
pub mod playback;
pub mod state;
pub mod view;

#[cfg(all(test, feature = "host", not(target_arch = "wasm32")))]
mod samples;
#[cfg(all(test, feature = "host", not(target_arch = "wasm32")))]
mod tests;

pub use camera::{CameraPreset, OrbitCamera};
pub use canvas::{CanvasEvent, StageCanvas};
pub use driver::{Fitting, Laying, StageCommand};
pub use inspector::{AssetOrigin, AssetSummary, Inspector, InspectorOut, InspectorProps};
pub use lookdev::{LookdevShowcase, MAX_LOOKDEV_SWATCHES, build_lookdev_form, default_lookdev_material};
pub use pick::{PickDescription, describe_pick_fields, part_label_text};
pub use playback::{LocomotionMode, SpeedPreset};
pub use state::{AssetStatus, StagePicture, ViewerControls, ViewerState};
pub use view::{Viewport, ViewportProps};
