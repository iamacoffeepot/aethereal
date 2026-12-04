//! Tier B grammar-driven differential testing (ADR-0066 §5):
//! runs identical Quine actor source compiled natively via `quine! { ... }` (`rustc`) and in-process via
//! `aethereal_quine::compile_module` inside Wasmtime (`Engine` + `Harness`), asserting bit-for-bit identical replies
//! and state across a seeded corpus of arithmetic, bitwise, branching, loop, enum, tuple, and float inputs.

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{Answered, Bytes, Given, Handle, Portability, ProtocolRef, Publisher, protocol};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Bound, KindId, KindName};
use aethereal_quine::{CompileOptions, KindCatalog, compile_module};
use aethereal_quine_macros::quine;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::Harness;
use std::num::NonZeroUsize;
use std::sync::Arc;

quine! {
    use aethereal_actor::{Anywhere, Beginning, Fault, Turn, Upgrade, Upgrades, actor};
    use aethereal_data::Plain;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1c.tier_b.cfg")]
    pub struct DiffCfg {
        pub seed: u64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1c.tier_b.step_req")]
    pub struct StepReq {
        pub opcode: u32,
        pub lhs: i32,
        pub rhs: i32,
        pub extra: u16,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1c.tier_b.step_resp")]
    pub struct StepResp {
        pub out: i64,
        pub acc: u64,
        pub float_bits: u32,
    }

    #[derive(Clone, Copy, Plain)]
    pub enum Mode {
        Linear(i32),
        Mixed { scale: i32, bias: i32 },
        Zero,
    }

    #[allow(clippy::cast_sign_loss, reason = "intentional bit-level hash mix matching Quine source")]
    fn mix_u64(acc: u64, v: i64) -> u64 {
        let x = acc.wrapping_mul(6_364_136_223_846_793_005u64).wrapping_add(1_442_695_040_888_963_407u64);
        x ^ (v as u64)
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        clippy::cast_lossless,
        reason = "intentional bit-level differential casts mirroring Quine source verbatim"
    )]
    fn eval_step(opcode: u32, lhs: i32, rhs: i32, extra: u16) -> (i64, u32) {
        let mode = match opcode % 3 {
            0 => Mode::Linear(lhs),
            1 => Mode::Mixed { scale: lhs.clamp(-100, 100), bias: rhs.clamp(-100, 100) },
            _ => Mode::Zero,
        };
        let base: i64 = match mode {
            Mode::Linear(v) => (v as i64).wrapping_mul(3) + (extra as i64),
            Mode::Mixed { scale, bias } => {
                let mut sum: i64 = 0;
                let limit = (extra % 12) as i32;
                for i in 0..limit {
                    sum += (scale as i64) * (i as i64) + (bias as i64);
                }
                sum
            }
            Mode::Zero => {
                let a = (lhs as u16).wrapping_add(extra);
                let b = (rhs as u16).saturating_sub(extra);
                let ones = (a ^ b).count_ones() as i64;
                let lz = a.leading_zeros() as i64;
                let tz = b.trailing_zeros() as i64;
                (a as i64) * 17 + (b as i64) * 31 + ones * 1000 + lz * 100 + tz
            }
        };

        let f_lhs = (lhs as f32) * 0.25f32;
        let f_rhs = (rhs as f32) * 0.5f32;
        let f_val = match opcode % 5 {
            0 => f_lhs.round(),
            1 => f_lhs.min(f_rhs),
            2 => f_lhs.max(f_rhs),
            3 => f_lhs.abs().sqrt().floor(),
            _ => f_lhs.clamp(-50.0f32, 50.0f32).trunc(),
        };
        (base, f_val.to_bits())
    }

    #[derive(Plain, Portability)]
    #[kind(name = "test.quine1c.tier_b.actor")]
    pub struct DiffActor {
        pub acc: u64,
    }

    #[actor(parent = Anywhere)]
    impl DiffActor {
        fn begin(cfg: DiffCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
            Ok(Self { acc: cfg.seed })
        }

        #[request]
        fn step(&mut self, req: StepReq, _turn: &mut Turn) -> Result<StepResp, Fault> {
            let (out, float_bits) = eval_step(req.opcode, req.lhs, req.rhs, req.extra);
            self.acc = mix_u64(self.acc, out);
            Ok(StepResp { out, acc: self.acc, float_bits })
        }
    }

    impl Upgrades for DiffActor {
        fn upgrade(&self) -> Upgrade {
            Upgrade::Now
        }
    }
}

/// Exact same Quine source compiled in-process by Quine into WebAssembly.
const DIFF_ACTOR_SOURCE: &str = r#"
use aethereal_actor::{Anywhere, Beginning, Fault, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_b.cfg")]
pub struct DiffCfg {
    pub seed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_b.step_req")]
pub struct StepReq {
    pub opcode: u32,
    pub lhs: i32,
    pub rhs: i32,
    pub extra: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_b.step_resp")]
pub struct StepResp {
    pub out: i64,
    pub acc: u64,
    pub float_bits: u32,
}

#[derive(Clone, Copy, Plain)]
pub enum Mode {
    Linear(i32),
    Mixed { scale: i32, bias: i32 },
    Zero,
}

fn mix_u64(acc: u64, v: i64) -> u64 {
    let x = acc.wrapping_mul(6364136223846793005u64).wrapping_add(1442695040888963407u64);
    x ^ (v as u64)
}

fn eval_step(opcode: u32, lhs: i32, rhs: i32, extra: u16) -> (i64, u32) {
    let mode = match opcode % 3 {
        0 => Mode::Linear(lhs),
        1 => Mode::Mixed { scale: lhs.clamp(-100, 100), bias: rhs.clamp(-100, 100) },
        _ => Mode::Zero,
    };
    let base: i64 = match mode {
        Mode::Linear(v) => (v as i64).wrapping_mul(3) + (extra as i64),
        Mode::Mixed { scale, bias } => {
            let mut sum: i64 = 0;
            let limit = (extra % 12) as i32;
            for i in 0..limit {
                sum += (scale as i64) * (i as i64) + (bias as i64);
            }
            sum
        }
        Mode::Zero => {
            let a = (lhs as u16).wrapping_add(extra);
            let b = (rhs as u16).saturating_sub(extra);
            let ones = (a ^ b).count_ones() as i64;
            let lz = a.leading_zeros() as i64;
            let tz = b.trailing_zeros() as i64;
            (a as i64) * 17 + (b as i64) * 31 + ones * 1000 + lz * 100 + tz
        }
    };

    let f_lhs = (lhs as f32) * 0.25f32;
    let f_rhs = (rhs as f32) * 0.5f32;
    let f_val = match opcode % 5 {
        0 => f_lhs.round(),
        1 => f_lhs.min(f_rhs),
        2 => f_lhs.max(f_rhs),
        3 => f_lhs.abs().sqrt().floor(),
        _ => f_lhs.clamp(-50.0f32, 50.0f32).trunc(),
    };
    (base, f_val.to_bits())
}

#[derive(Plain)]
#[kind(name = "test.quine1c.tier_b.actor")]
pub struct DiffActor {
    pub acc: u64,
}

#[actor(parent = Anywhere)]
impl DiffActor {
    fn begin(cfg: DiffCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
        Ok(Self { acc: cfg.seed })
    }

    #[request]
    fn step(&mut self, req: StepReq, _turn: &mut Turn) -> Result<StepResp, Fault> {
        let (out, float_bits) = eval_step(req.opcode, req.lhs, req.rhs, req.extra);
        self.acc = mix_u64(self.acc, out);
        Ok(StepResp { out, acc: self.acc, float_bits })
    }
}

impl Upgrades for DiffActor {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
"#;

#[protocol(StepReq(answers = StepResp))]
struct DiffProto;

#[derive(Bound)]
#[kind(name = "test.quine1c.tier_b.driver_cfg")]
struct DriverCfg {
    publisher: Given<Publisher>,
}

#[derive(Bound)]
#[kind(name = "test.quine1c.tier_b.publish_cmd")]
struct PublishCmd {
    wasm: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_b.spawn_cmd")]
struct SpawnCmd {
    seed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_b.ok")]
struct OkReply;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_b.ctx")]
struct AskCtx;

#[derive(Bound)]
#[kind(name = "test.quine1c.tier_b.driver")]
struct Driver {
    publisher: Handle<Publisher>,
    target: Option<ProtocolRef<DiffProto>>,
    replies: Vec<StepResp>,
    unanswered: u32,
}

#[actor(spawns(DiffProto))]
impl Driver {
    fn begin(cfg: DriverCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(cfg.publisher)?;
        Ok(Self { publisher, target: None, replies: Vec::new(), unanswered: 0 })
    }

    #[request]
    fn publish(&mut self, cmd: PublishCmd, turn: &mut Turn<'_, Self>) -> Result<OkReply, Fault> {
        let _ = turn.load_code(&cmd.wasm).map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        let _ = turn
            .publish(&self.publisher, &[cmd.wasm])
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        Ok(OkReply)
    }

    #[request]
    fn spawn(&mut self, cmd: SpawnCmd, turn: &mut Turn<'_, Self>) -> Result<OkReply, Fault> {
        let kind = KindName::new("test.quine1c.tier_b.actor");
        let target = turn
            .spawn_named::<DiffProto>(&kind, &(), &DiffCfg { seed: cmd.seed })
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        self.target = Some(target);
        Ok(OkReply)
    }

    #[tell]
    fn run_step(&mut self, req: StepReq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(target) = self.target {
            let _ = turn.to(target).ask(&req, &AskCtx)?;
        }
        Ok(())
    }

    #[answer]
    fn on_resp(&mut self, (ans, _ctx): (Answered<StepResp>, AskCtx)) -> Result<(), Fault> {
        match ans {
            Answered::Yes(resp) => self.replies.push(resp),
            Answered::No(_) => self.unanswered += 1,
        }
        Ok(())
    }
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[test]
fn tier_b_differential_200_seeded_steps_match_rustc_bit_for_bit() {
    let catalog = KindCatalog::new();
    let compiled =
        compile_module(DIFF_ACTOR_SOURCE, &catalog, &CompileOptions::default()).expect("DIFF_ACTOR_SOURCE compiles");

    // 1. Run native rustc-compiled DiffActor inside Harness.
    let mut native_engine = Engine::new(NonZeroUsize::new(1).expect("1 part"), 1 << 20, 1 << 20, 1 << 22, 16).ready();
    let _ = native_engine.add_root::<DiffActor>(&(), DiffCfg { seed: 0x1234_5678 }).expect("add native root");
    let mut native_harness = Harness::bare(native_engine).expect("native harness");
    let native_actor = native_harness.root::<DiffActor>();

    // 2. Run Quine-compiled DiffActor inside Wasmtime Harness.
    let runtime = Arc::new(Runtime::default());
    let mut wasm_engine =
        Engine::new(NonZeroUsize::new(4).expect("4 parts"), 1 << 20, 1 << 20, 1 << 22, 16).with_guests(runtime).ready();
    let publisher = wasm_engine.publisher().expect("publisher");
    let _ = wasm_engine.add_root::<Driver>(&(), DriverCfg { publisher }).expect("add driver");
    let mut wasm_harness = Harness::bare(wasm_engine).expect("wasm harness");
    let driver = wasm_harness.root::<Driver>();
    let blob = wasm_harness.put(compiled.wasm).expect("put wasm");
    let pub_req = wasm_harness.ask(driver, &PublishCmd { wasm: blob }).expect("publish");
    assert!(matches!(wasm_harness.answer(pub_req).expect("pub"), Answered::Yes(OkReply)));
    let sp_req = wasm_harness.ask(driver, &SpawnCmd { seed: 0x1234_5678 }).expect("spawn wasm");
    assert!(matches!(wasm_harness.answer(sp_req).expect("spawn"), Answered::Yes(OkReply)));

    let mut rng = SplitMix64(0xCAFE_BABE_DEAD_BEEF);
    let mut native_replies = Vec::with_capacity(200);
    for idx in 0..200u32 {
        let raw = rng.next_u64();
        let req = StepReq {
            opcode: idx,
            lhs: i32::from((raw & 0xFFFF) as i16),
            rhs: i32::from(((raw >> 16) & 0xFFFF) as i16),
            extra: ((raw >> 32) & 0xFFFF) as u16,
        };
        let asked = native_harness.ask(native_actor, &req).expect("native step");
        let Answered::Yes(native_resp) = native_harness.answer(asked).expect("native answer") else {
            panic!("native step {idx} unanswered");
        };
        native_replies.push(native_resp);

        wasm_harness.tell(driver, &req).expect("wasm step");
        wasm_harness.settle();
    }

    let wasm_state = wasm_harness.state(driver).expect("driver state");
    assert_eq!(wasm_state.unanswered, 0, "no differential step should trap");
    assert_eq!(wasm_state.replies.len(), native_replies.len());
    for (idx, (native_resp, wasm_resp)) in native_replies.iter().zip(&wasm_state.replies).enumerate() {
        assert_eq!(wasm_resp, native_resp, "step {idx} diverged between rustc and Quine wasm");
    }
}
