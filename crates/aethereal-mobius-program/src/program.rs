//! `Program`: what an author implements, and how it says it failed (ADR-0064, §4).

use crate::{Env, ProgramMode, ProgramName, ReadError};
use aethereal_data::{Decode, Encode, EncodeError, Kind};
use aethereal_mobius_journal::{Journaled, StageErasedError};
use alloc::string::{String, ToString};
use core::error::Error;
use core::fmt;
use core::future::Future;

/// A typed computation over the journal: it reads an input artifact, may read others and stage new ones, and makes one
/// result artifact (ADR-0064).
///
/// It is stateless: each run is made with [`Default`], so it holds nothing but its configuration in code. A run reads
/// only through its [`Env`], each read a round trip to its host, so a program that reads nothing never awaits. Its
/// [`Mode`](Program::Mode), [`Pure`](crate::Pure) or [`Sampled`](crate::Sampled), is its determinism contract, and
/// says what its environment offers: only a sampled program's calls on effects, the clock among them. An
/// outcome its downstream reacts to, a build that failed among them, belongs in its result; returning a [`FaultError`]
/// says the run itself failed.
pub trait Program: Default {
    /// Its name within its bundle.
    const NAME: ProgramName;
    /// What it does, for a reader of its bundle's manifest.
    const DOC: &'static str = "";

    /// Its determinism contract, and what its environment offers: [`Pure`](crate::Pure) or
    /// [`Sampled`](crate::Sampled).
    type Mode: ProgramMode;
    /// The kind it runs on.
    type Input: Kind + Decode<Journaled>;
    /// The kind it makes.
    type Result: Kind + Encode<Journaled>;

    /// Runs on `input`, reading and staging through `env`.
    fn run(
        &self,
        input: &Self::Input,
        env: &mut Env<Self::Mode>,
    ) -> impl Future<Output = Result<Self::Result, FaultError>>;
}

/// A run that failed, and what failed, for its [`Fault`](crate::Fault)'s detail (ADR-0064).
///
/// What a read or a staging refuses converts into one, so a program passes it on with `?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaultError {
    detail: String,
}

impl FaultError {
    /// A failure, described by `detail`.
    #[must_use]
    pub fn new(detail: impl Into<String>) -> Self {
        Self { detail: detail.into() }
    }

    /// What failed.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for FaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

impl Error for FaultError {}

impl From<ReadError> for FaultError {
    fn from(error: ReadError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<EncodeError> for FaultError {
    fn from(error: EncodeError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<StageErasedError> for FaultError {
    fn from(error: StageErasedError) -> Self {
        Self::new(error.to_string())
    }
}
