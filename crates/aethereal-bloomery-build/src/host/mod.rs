//! The build driver as it runs, the default `host` feature's (ADR-0071): the root that follows the journal, gathers
//! each requested build's inputs, and runs its plan's steps through the WASI root, each taken from the journal when a
//! run of its module on its input is recorded there.

mod driver;
mod evaluator;
mod settings;

pub use driver::BuildDriver;
pub use evaluator::{SabiDischarge, SabiEvaluation, SabiEvaluator, SabiPatchInput, TrackedFrameFeatures};
pub use settings::{BuildDriverSettings, Unfit};
