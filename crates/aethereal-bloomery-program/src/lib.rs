//! Programs (ADR-0064): content-addressed, typed WebAssembly computations over the journal (ADR-0063), and what records
//! each run of one.
//!
//! A program is not an actor: it holds no state, has no address, and its module imports nothing. It is named by a
//! [`ProgramRef`], its bundle's `.wasm` bytes as a [`Blob`](aethereal_bloomery_journal::Blob) and its [`ProgramName`] in it,
//! and declares its mode as a type, [`Pure`] or [`Sampled`], written into its manifest as a [`Mode`]: a pure program's
//! result is reused for the same program and input, and only a sampled one calls on [`Effect`]s: the driver's clock
//! among them, and those a handler the host registers serves, each declared by the crate that bridges it to a
//! capability, never by this one.
//! Each run is recorded in the journal as a [`Requested`] entry and at most one terminal entry it caused: a
//! [`Transition`], a [`Memoized`] reuse, or a [`Fault`]. The pure folds [`Memo`] and [`Pending`] read those entries
//! back, from `&Entry` alone.
//!
//! An author implements [`Program`], reading and staging through its [`Env`], and lists a module's programs once with
//! [`bundle!`]. A [`Run`] polls a program's future on one thread, yielding a [`Step`] each time it waits for a read and
//! resumed with a [`ResumeInput`]; a [`Guest`](guest::Guest) drives runs from the bytes a host hands in, behind the
//! three exports `bundle!` writes for WebAssembly, beside the [`SECTION_NAME`] section declaring each program's
//! [`ProgramManifest`]. A host reads that back with [`read_manifest`], and checks a finished run with
//! [`verify_output`] before committing it.
//!
//! The [`Driver`], behind the default `driver` feature, runs programs for the engine: a root actor that follows the
//! [`Journal`](aethereal_bloomery_journal::Journal), runs each request it reads through the host's [`Executor`], and commits
//! what each run came to (ADR-0064, §6). Without it the crate depends on the journal's vocabulary alone, without the
//! actor runtime, so a program's module builds from the data, journal, and program crates with only `guest`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
extern crate self as aethereal_bloomery_program;
#[cfg(any(test, feature = "guest"))]
extern crate std;

#[cfg(feature = "driver")]
mod driver;
mod effect;
mod env;
mod event;
mod fold;
pub mod guest;
#[cfg(all(feature = "driver", any(test, feature = "harness")))]
pub mod harness;
mod manifest;
mod mode;
mod name;
mod program;
mod read_batch;
mod run;
#[cfg(test)]
mod samples;
pub mod section;
mod stages;
mod verify;
mod wire;

pub use aethereal_bloomery_derive::program;
pub use aethereal_bloomery_journal::decode;
#[cfg(feature = "driver")]
pub use driver::{
    Appending, BundleDescribed, Call, Called, CompileProgramBundle, CompiledProgramBundle, Compiling, DescribeBundle,
    Driver, DriverBounds, DriverConfig, DriverSettings, EffectHandled, EffectHandler, ExecutionLimits, ExecutionStep,
    Executor, Fetching, HandleEffect, Heading, InPlaceStep, PagingLog, ProgramBundleCode, ProgramBundleCompiled,
    ProgramBundleCompiler, ProgramBundleCompilerConfig, ProgramCompiler, ProgramRun, RegisterCapability, RunConfig,
    RunFetching, RunFinished, RunRelaying, RunSleeping, Suspended, SuspendedRun, Unfit, Unfolded, Unheaded, Unput,
};
pub use effect::{
    ClockNow, ClockTime, ClockUntil, Effect, EffectDecodeError, EffectError, decode_effect_request, encode_effect_reply,
};
pub use env::{Env, ReadError};
pub use event::{Fault, FaultReason, Memoized, Mode, ProgramRef, Requested, Transition};
pub use fold::{FoldError, Memo, Pending};
pub use manifest::{
    BundleManifest, ManifestError, ProgramManifest, SECTION_NAME, WasmError, read_manifest, read_wasm_section,
};
pub use mode::{At, EffectSet, ListsEffect, ProgramMode, Pure, Sampled};
pub use name::{ProgramName, ProgramNameError};
pub use program::{FaultError, Program};
pub use read_batch::{ErasedReadSlice, ErasedReadSlot, FetchedBatch, ReadBatch, ReadSlice, ReadSlot};
pub use run::Run;
pub use section::Declared;
pub use stages::{ACTIVE_STAGES, StageSet};
pub use verify::{OutputError, verify_output};
pub use wire::{EffectCall, EffectResult, ResumeInput, StartRequest, Step, unpack};

/// Lists the programs a bundle's module holds, checking as it builds that no two share a name (ADR-0064).
///
/// Built for WebAssembly, it writes the `bloomery.programs` section declaring each, and the three exports a host runs
/// them through: `aethereal_alloc`, `aethereal_start`, and `aethereal_resume`, which need the crate's `guest` feature.
/// Built for anything else, it writes nothing more, so a native caller names the programs' kinds and runs them
/// directly.
///
/// ```rust
/// use aethereal_data::Plain;
/// use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
///
/// #[derive(Plain)]
/// #[kind(name = "example.bundle.count")]
/// struct Count(u32);
///
/// #[derive(Default)]
/// struct Increment;
///
/// impl Program for Increment {
///     const NAME: ProgramName = ProgramName::new("increment");
///     type Mode = Pure;
///     type Input = Count;
///     type Result = Count;
///
///     async fn run(&self, input: &Count, _: &mut Env) -> Result<Count, FaultError> {
///         Ok(Count(input.0 + 1))
///     }
/// }
///
/// aethereal_bloomery_program::bundle!(Increment);
/// ```
///
/// Two programs of one name stop the build.
///
/// ```compile_fail
/// use aethereal_data::Plain;
/// use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
///
/// #[derive(Plain)]
/// #[kind(name = "example.bundle.count")]
/// struct Count(u32);
///
/// #[derive(Default)]
/// struct Increment;
///
/// impl Program for Increment {
///     const NAME: ProgramName = ProgramName::new("step");
///     type Mode = Pure;
///     type Input = Count;
///     type Result = Count;
///
///     async fn run(&self, input: &Count, _: &mut Env) -> Result<Count, FaultError> {
///         Ok(Count(input.0 + 1))
///     }
/// }
///
/// #[derive(Default)]
/// struct Decrement;
///
/// impl Program for Decrement {
///     const NAME: ProgramName = ProgramName::new("step");
///     type Mode = Pure;
///     type Input = Count;
///     type Result = Count;
///
///     async fn run(&self, input: &Count, _: &mut Env) -> Result<Count, FaultError> {
///         Ok(Count(input.0 - 1))
///     }
/// }
///
/// aethereal_bloomery_program::bundle!(Increment, Decrement);
/// ```
#[macro_export]
macro_rules! bundle {
    ($($program:ty),+ $(,)?) => {
        const _: () = {
            const PROGRAMS: &[&$crate::Declared] = &[$(&$crate::Declared::of::<$program>()),+];
            assert!($crate::section::distinct(PROGRAMS), "a bundle's programs have distinct names");
        };

        #[cfg(target_family = "wasm")]
        const _: () = {
            const PROGRAMS: &[&$crate::Declared] = &[$(&$crate::Declared::of::<$program>()),+];
            const ROOM: usize = $crate::section::room(PROGRAMS);
            const LEN: usize = $crate::section::len::<ROOM>(PROGRAMS);
            #[unsafe(link_section = "bloomery.programs")]
            #[used]
            static SECTION: [u8; LEN] = $crate::section::bytes::<LEN, ROOM>(PROGRAMS);

            $crate::__exports!(PROGRAMS);
        };
    };
}

/// The three exports a program module's host runs it through, over its programs `$programs`.
#[cfg(feature = "guest")]
#[doc(hidden)]
#[macro_export]
macro_rules! __exports {
    ($programs:ident) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_alloc(len: u32) -> u32 {
            $crate::guest::alloc(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_start(len: u32) -> u64 {
            $crate::guest::start($programs, len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_resume(len: u32) -> u64 {
            $crate::guest::resume(len)
        }
    };
}

/// Without the `guest` feature, a module has nothing to keep its run in between its exports' calls.
#[cfg(not(feature = "guest"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __exports {
    ($programs:ident) => {
        compile_error!("a program bundle built for WebAssembly needs `aethereal-bloomery-program`'s `guest` feature");
    };
}
