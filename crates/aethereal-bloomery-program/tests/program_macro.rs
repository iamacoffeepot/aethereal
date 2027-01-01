//! Integration tests for `#[program]` (ADR-0064).

use aethereal_bloomery_journal::Batch;
use aethereal_bloomery_program::{
    ClockNow, ClockTime, ClockUntil, Effect, EffectResult, FaultError, Mode, Program, ProgramManifest, ProgramName,
    ResumeInput, Run, Step, bundle, decode, encode_effect_reply, program, unpack,
};
use aethereal_data::{Kind, Plain, text, to_bytes};

/// Program input holding one integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program_macro.number")]
pub struct Number {
    pub value: u32,
}

/// Program output holding a transformed integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program_macro.answer")]
pub struct Answer {
    pub value: u32,
}

/// Program output holding a value stamped with a clock reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program_macro.stamped")]
pub struct Stamped {
    pub value: u32,
    pub millis: u64,
}

/// Single-argument `Result` alias exercised by `#[program]`.
pub type ProgramResult<T> = Result<T, FaultError>;

const CONST_PROGRAM_NAME: ProgramName = ProgramName::new("const-named");
const CONST_PROGRAM_DOC: &str = "Documentation supplied via a constant expression.";

/// Re-export module exercising `crate = custom_program_crate`.
mod custom_program_crate {
    pub use aethereal_bloomery_program::*;
}

/// Doubles its input
/// without awaiting any reads.
///
/// Pure sync function with omitted `env`.
#[program(name = "sync-double")]
fn sync_double(input: &Number) -> Result<Answer, FaultError> {
    let value = input.value.checked_mul(2).ok_or_else(|| FaultError::new(text!("overflow")))?;

    Ok(Answer { value })
}

/// Triples its input asynchronously using a 1-arg `Result` alias.
#[program(name = "async-triple")]
async fn async_triple(input: &Number, _env: &mut Env) -> ProgramResult<Answer> {
    let value = input.value.checked_mul(3).ok_or_else(|| FaultError::new(text!("overflow")))?;

    Ok(Answer { value })
}

/// Effectless sampled program.
#[program(name = "sampled-plain", sampled)]
async fn sampled_plain(input: &Number, _env: &mut Env<_>) -> Result<Answer, FaultError> {
    Ok(Answer { value: input.value + 1 })
}

/// Single effect without tuple parentheses.
#[program(name = "stamp-one", effects = ClockNow, as = StampClock)]
async fn stamp_single(input: &Number, env: &mut Env<_>) -> Result<Stamped, FaultError> {
    let millis = env.now().await?;

    Ok(Stamped { value: input.value, millis })
}

/// Single effect wrapped in parentheses without a trailing comma.
#[program(name = "stamp-paren", effects = (ClockNow))]
async fn stamp_paren(input: &Number, env: &mut Env<_>) -> Result<Stamped, FaultError> {
    let millis = env.now().await?;

    Ok(Stamped { value: input.value, millis })
}

/// Multiple effects declared as a tuple.
#[program(name = "stamp-multi", effects = (ClockNow, ClockUntil))]
async fn stamp_multi(input: &Number, env: &mut Env<_>) -> Result<Stamped, FaultError> {
    let now = env.now().await?;
    let woke = env.sleep_until(now.saturating_add(u64::from(input.value))).await?;

    Ok(Stamped { value: input.value, millis: woke })
}

#[program(name = CONST_PROGRAM_NAME, doc = CONST_PROGRAM_DOC, crate = custom_program_crate)]
#[allow(clippy::unnecessary_wraps)]
fn const_named(input: &Number) -> Result<Answer, FaultError> {
    Ok(Answer { value: input.value })
}

#[cfg(any())]
#[program(name = "disabled-cfg")]
fn disabled_cfg(input: &Number) -> Result<Answer, FaultError> {
    Ok(Answer { value: input.value })
}

/// Program struct holding `Default` configuration and `&self` helpers.
#[derive(Debug, Clone, Copy)]
pub struct ScaledAdder {
    factor: u32,
    offset: u32,
}

impl Default for ScaledAdder {
    fn default() -> Self {
        Self { factor: 4, offset: 5 }
    }
}

/// Scales and offsets its input using `Default` configuration fields.
#[program(name = "scaled-adder")]
impl ScaledAdder {
    fn compute(&self, value: u32) -> Result<u32, FaultError> {
        let scaled = value.checked_mul(self.factor).ok_or_else(|| FaultError::new(text!("scale overflow")))?;
        let total = scaled.checked_add(self.offset).ok_or_else(|| FaultError::new(text!("offset overflow")))?;

        Ok(total)
    }

    async fn run(&self, input: &Number, _env: &mut Env<_>) -> Result<Answer, FaultError> {
        let value = self.compute(input.value)?;

        Ok(Answer { value })
    }
}

/// Minimal `impl` form with sync `fn run`, omitted `env`, and no extra helpers.
#[derive(Default)]
pub struct SyncImplProgram {
    bias: u32,
}

#[program(name = "sync-impl", doc = "Sync impl without helper methods.")]
impl SyncImplProgram {
    fn run(&self, input: &Number) -> Result<Answer, FaultError> {
        Ok(Answer { value: input.value + self.bias })
    }
}

/// Submodule with `#[deny(missing_docs)]` proving `#[program]` preserves or synthesizes struct docs cleanly.
#[deny(missing_docs)]
pub mod strict_docs {
    use super::{Answer, CONST_PROGRAM_DOC, Number};
    use aethereal_bloomery_program::program;

    /// Documented with `///` comments.
    #[program(name = "strict-slash")]
    pub fn from_slash(input: &Number) -> Result<Answer, FaultError> {
        Ok(Answer { value: input.value })
    }

    #[program(name = "strict-lit", doc = "Documented via literal `doc`.")]
    pub fn from_lit(input: &Number) -> Result<Answer, FaultError> {
        Ok(Answer { value: input.value })
    }

    #[program(name = "strict-const", doc = CONST_PROGRAM_DOC)]
    pub fn from_const(input: &Number) -> Result<Answer, FaultError> {
        Ok(Answer { value: input.value })
    }
}

bundle!(
    SyncDouble,
    AsyncTriple,
    SampledPlain,
    StampClock,
    StampParen,
    StampMulti,
    ConstNamed,
    ScaledAdder,
    SyncImplProgram,
    strict_docs::FromSlash,
    strict_docs::FromLit,
    strict_docs::FromConst,
);

fn run_pure<P: Program<Input = Number, Result = Answer> + 'static>(value: u32) -> Answer {
    let number = Number { value };
    let Ok(bytes) = to_bytes(&number) else {
        panic!("input encodes");
    };
    let Ok(staged) = Batch::new().stage(&number) else {
        panic!("input stages");
    };
    let mut run = Run::new();
    let Step::Done { batch, result } = run.start::<P>(staged.erase(), &bytes) else {
        panic!("pure program finishes without suspending");
    };
    let Some(artifact) = batch.artifacts().iter().find(|item| item.reference() == result) else {
        panic!("result artifact is staged in batch");
    };
    let Ok(answer) = decode::<Answer>(artifact.payload()) else {
        panic!("answer decodes");
    };

    answer
}

#[test]
fn free_fn_programs_generate_manifest_metadata_and_run() {
    // Catches doc-comment normalization drift, PascalCase struct naming bugs, or Pure/Sampled mode wiring errors.
    assert_eq!(
        SyncDouble::DOC,
        "Doubles its input without awaiting any reads.\n\nPure sync function with omitted `env`."
    );
    assert_eq!(SyncDouble::NAME, ProgramName::new("sync-double"));
    assert_eq!(run_pure::<SyncDouble>(21), Answer { value: 42 });
    assert_eq!(run_pure::<AsyncTriple>(7), Answer { value: 21 });
    assert_eq!(run_pure::<SampledPlain>(9), Answer { value: 10 });
    assert_eq!(run_pure::<ConstNamed>(5), Answer { value: 5 });

    let sync_manifest = ProgramManifest::of::<SyncDouble>();
    assert_eq!(sync_manifest.mode, Mode::Pure);
    assert!(sync_manifest.effects.is_empty());

    let sampled_manifest = ProgramManifest::of::<SampledPlain>();
    assert_eq!(sampled_manifest.mode, Mode::Sampled);
    assert!(sampled_manifest.effects.is_empty());

    let const_manifest = ProgramManifest::of::<ConstNamed>();
    assert_eq!(const_manifest.name, CONST_PROGRAM_NAME);
    assert_eq!(const_manifest.doc.as_str(), CONST_PROGRAM_DOC);
}

#[test]
fn effect_normalization_handles_single_parenthesized_and_multi_tuples() {
    // Catches the 1-tuple trailing-comma trap on `effects = E` / `effects = (E)` and verifies effect execution.
    let one = ProgramManifest::of::<StampClock>();
    assert_eq!(one.mode, Mode::Sampled);
    assert_eq!(one.effects, vec![<ClockNow as Effect>::Request::KEY]);

    let paren = ProgramManifest::of::<StampParen>();
    assert_eq!(paren.mode, Mode::Sampled);
    assert_eq!(paren.effects, vec![<ClockNow as Effect>::Request::KEY]);

    let multi = ProgramManifest::of::<StampMulti>();
    assert_eq!(multi.mode, Mode::Sampled);
    assert_eq!(multi.effects, vec![<ClockNow as Effect>::Request::KEY, <ClockUntil as Effect>::Request::KEY]);

    let number = Number { value: 11 };
    let Ok(bytes) = to_bytes(&number) else {
        panic!("input encodes");
    };
    let Ok(staged) = Batch::new().stage(&number) else {
        panic!("input stages");
    };
    let mut run = Run::new();
    let Step::Effect(call) = run.start::<StampClock>(staged.erase(), &bytes) else {
        panic!("clocked program suspends on ClockNow");
    };
    assert_eq!(call.kind_key, <ClockNow as Effect>::Request::KEY);

    let Ok(reply) = encode_effect_reply::<ClockNow>(&ClockTime { millis: 9876 }) else {
        panic!("effect reply encodes");
    };
    let Ok(effect_result) = unpack::<EffectResult>(&reply) else {
        panic!("effect reply unpacks");
    };
    let Step::Done { batch, result } = run.resume(ResumeInput::EffectReply(effect_result)) else {
        panic!("clocked program finishes after ClockNow reply");
    };
    let Some(artifact) = batch.artifacts().iter().find(|item| item.reference() == result) else {
        panic!("result artifact is staged");
    };
    let Ok(stamped) = decode::<Stamped>(artifact.payload()) else {
        panic!("stamped output decodes");
    };
    assert_eq!(stamped, Stamped { value: 11, millis: 9876 });
}

#[test]
fn impl_form_preserves_default_config_helpers_and_docs() {
    // Catches `#[program]` on `impl MyStruct` dropping inherent helpers, losing `Default` state, or skipping `///` docs.
    assert_eq!(ScaledAdder::NAME, ProgramName::new("scaled-adder"));
    assert_eq!(ScaledAdder::DOC, "Scales and offsets its input using `Default` configuration fields.");
    assert_eq!(run_pure::<ScaledAdder>(10), Answer { value: 45 });

    let adder = ScaledAdder::default();
    assert_eq!(adder.compute(3), Ok(17));

    assert_eq!(SyncImplProgram::DOC, "Sync impl without helper methods.");
    assert_eq!(run_pure::<SyncImplProgram>(8), Answer { value: 8 });
}
