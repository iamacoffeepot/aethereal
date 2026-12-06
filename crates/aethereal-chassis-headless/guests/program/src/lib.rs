//! A bundle of programs the headless chassis's tests run under its executor: one for each way a run ends, finishing,
//! reading, staging what its result does not reach, burning its fuel, outgrowing its memory, trapping, and failing at
//! length, one that reads and sleeps on its driver's clock, and one that fetches over HTTPS with secrets it names and
//! never sees (ADR-0064, ADR-0067).

use aethereal_data::{Plain, Str};
use aethereal_mobius_effects::https::{HttpsAuth, HttpsEnv, HttpsMethod, HttpsOutcome, HttpsRequest};
use aethereal_mobius_journal::Ref;
use aethereal_mobius_program::{ClockNow, ClockUntil, Env, FaultError, Program, ProgramName, Pure, Sampled};
use core::hint::black_box;

/// A program's input: one number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.number")]
pub struct Number {
    pub value: u32,
}

/// A number doubled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.doubled")]
pub struct Doubled {
    pub value: u32,
}

/// A number echoed back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.echoed")]
pub struct Echoed {
    pub value: u32,
}

/// A program's input that names numbers in the journal to read.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.numbers")]
pub struct Numbers {
    pub numbers: Vec<Ref<Number>>,
}

/// The sum of numbers, citing them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.sum")]
pub struct Sum {
    pub total: u32,
    pub parts: Vec<Ref<Number>>,
}

/// A result that cites the sum it reports, staged beside it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.report")]
pub struct Report {
    pub sum: Ref<Sum>,
}

/// Doubles its number, reading nothing.
#[derive(Default)]
pub struct Double;

impl Program for Double {
    const NAME: ProgramName = ProgramName::new("double");
    const DOC: &'static str = "Doubles a number.";

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        let value = input.value.checked_mul(2).ok_or_else(|| FaultError::new("the number doubled overflows"))?;
        Ok(Doubled { value })
    }
}

/// Reads its numbers from the journal in one round, stages their sum, and reports it.
#[derive(Default)]
pub struct SumRefs;

impl Program for SumRefs {
    const NAME: ProgramName = ProgramName::new("sum-refs");
    const DOC: &'static str = "Sums the numbers it names, reporting the sum.";

    type Mode = Pure;
    type Input = Numbers;
    type Result = Report;

    async fn run(&self, input: &Numbers, env: &mut Env) -> Result<Report, FaultError> {
        let mut total = 0_u32;
        for read in env.read_all(&input.numbers).await {
            total = total.saturating_add(read?.value);
        }
        let sum = env.stage(&Sum { total, parts: input.numbers.clone() })?;

        Ok(Report { sum })
    }
}

/// Stages a number its result does not cite.
#[derive(Default)]
pub struct Orphan;

impl Program for Orphan {
    const NAME: ProgramName = ProgramName::new("orphan");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, env: &mut Env) -> Result<Doubled, FaultError> {
        env.stage(&Number { value: input.value.wrapping_add(1) })?;
        Ok(Doubled { value: input.value })
    }
}

/// Loops for ever.
#[derive(Default)]
pub struct Spin;

impl Program for Spin {
    const NAME: ProgramName = ProgramName::new("spin");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, _: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        loop {
            black_box(());
        }
    }
}

/// The bytes [`Oom`] allocates for each unit of its number.
pub const OOM_BYTES_PER_UNIT: usize = 1 << 20;

/// Allocates as many mebibytes as its number says, and answers with how many bytes it holds.
#[derive(Default)]
pub struct Oom;

impl Program for Oom {
    const NAME: ProgramName = ProgramName::new("oom");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        let held = black_box(vec![1_u8; (input.value as usize).saturating_mul(OOM_BYTES_PER_UNIT)]);
        let value = u32::try_from(held.len()).unwrap_or(u32::MAX);

        Ok(Doubled { value })
    }
}

/// Panics.
#[derive(Default)]
pub struct PanicTrap;

impl Program for PanicTrap {
    const NAME: ProgramName = ProgramName::new("panic-trap");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, _: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        panic!("boom")
    }
}

/// The bytes of the detail [`Verbose`] fails with: more than an engine reads into one piece of mail by default.
pub const VERBOSE_BYTES: usize = 2500;

/// The detail [`Verbose`] fails with: two-byte characters, [`VERBOSE_BYTES`] of them.
#[must_use]
pub fn verbose_detail() -> String {
    "é".repeat(VERBOSE_BYTES / "é".len())
}

/// Fails, saying why at length.
#[derive(Default)]
pub struct Verbose;

impl Program for Verbose {
    const NAME: ProgramName = ProgramName::new("verbose");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, _: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        Err(FaultError::new(verbose_detail()))
    }
}

/// Echoes its number: sampled, so it runs again each time it is asked.
#[derive(Default)]
pub struct SampledEcho;

impl Program for SampledEcho {
    const NAME: ProgramName = ProgramName::new("sampled-echo");

    type Mode = Sampled;
    type Input = Number;
    type Result = Echoed;

    async fn run(&self, input: &Number, _: &mut Env<Sampled>) -> Result<Echoed, FaultError> {
        Ok(Echoed { value: input.value })
    }
}

/// What [`ClockEcho`] read of its driver's clock: the wall time it asked, and the wall time it woke at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.clocked")]
pub struct Clocked {
    pub before: u64,
    pub after: u64,
}

/// Reads the wall time, then sleeps until as many milliseconds past it as its number says.
#[derive(Default)]
pub struct ClockEcho;

impl Program for ClockEcho {
    const NAME: ProgramName = ProgramName::new("clock-echo");
    const DOC: &'static str = "Reads the clock, and sleeps as many milliseconds past it as its number says.";

    type Mode = Sampled<(ClockNow, ClockUntil)>;
    type Input = Number;
    type Result = Clocked;

    async fn run(&self, input: &Number, env: &mut Env<Self::Mode>) -> Result<Clocked, FaultError> {
        let before = env.now().await?;
        let after = env.sleep_until(before.saturating_add(u64::from(input.value))).await?;

        Ok(Clocked { before, after })
    }
}

/// What [`HttpsProbe`] fetches: the loopback server's port, and the secrets to send it, by their names in the host's
/// store.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.probe")]
pub struct Probe {
    pub port: u16,
    pub secrets: Vec<Str>,
}

/// What each fetch of [`HttpsProbe`] came to, in the order of its secrets.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program_guest.probed")]
pub struct Probed {
    pub outcomes: Vec<HttpsOutcome>,
}

/// Fetches `/v1/messages` from `localhost` at its port over HTTPS once for each secret it names, each sent as a bearer
/// token: the secret's bytes are the host's, and never the program's.
#[derive(Default)]
pub struct HttpsProbe;

impl Program for HttpsProbe {
    const NAME: ProgramName = ProgramName::new("https-probe");
    const DOC: &'static str = "Fetches from localhost over HTTPS once for each secret it names, as a bearer token.";

    type Mode = Sampled<(HttpsRequest,)>;
    type Input = Probe;
    type Result = Probed;

    async fn run(&self, input: &Probe, env: &mut Env<Self::Mode>) -> Result<Probed, FaultError> {
        let mut outcomes = Vec::with_capacity(input.secrets.len());
        for secret in &input.secrets {
            let request =
                HttpsRequest::new(HttpsMethod::Get, Str::copy_str("localhost"), Str::copy_str("/v1/messages"))
                    .at_port(input.port)
                    .with_auth(HttpsAuth::bearer(secret.clone()));
            outcomes.push(env.https_fetch(&request).await?);
        }

        Ok(Probed { outcomes })
    }
}

#[cfg(feature = "bundle")]
aethereal_mobius_program::bundle!(
    Double,
    SumRefs,
    Orphan,
    Spin,
    Oom,
    PanicTrap,
    SampledEcho,
    Verbose,
    ClockEcho,
    HttpsProbe
);
