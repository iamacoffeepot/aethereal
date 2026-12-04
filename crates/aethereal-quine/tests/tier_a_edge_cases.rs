//! Tier A curated edge-case matrix for Quine (ADR-0066 §5):
//! compiles real Quine Rust actor modules with `compile_module`, loads them into Wasmtime (`Engine` + `Harness`),
//! and asserts exact operational parity with `rustc` across control flow, integer widths, overflow/div/shift traps,
//! short-circuiting booleans, float math, enums/structs/tuples, borrows, `Option`/`Result`/`?`, and WASM `"name"`.

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    Answered, Beginning, Bytes, Fault, Given, Handle, ProtocolRef, Publisher, Turn, actor, protocol,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Bound, KindId, KindName, Plain};
use aethereal_quine::{CompileOptions, KindCatalog, compile_module};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness};
use std::num::NonZeroUsize;
use std::sync::Arc;
use wasmparser::{Parser, Payload};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_a.cfg")]
struct EmptyCfg;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_a.eval_req")]
struct EvalReq {
    op: u32,
    a: i64,
    b: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_a.eval_resp")]
struct EvalResp {
    value: i64,
    bits: u64,
}

#[protocol(EvalReq(answers = EvalResp))]
struct EvalProto;

#[derive(Bound)]
#[kind(name = "test.quine1c.tier_a.driver_cfg")]
struct DriverCfg {
    publisher: Given<Publisher>,
}

#[derive(Bound)]
#[kind(name = "test.quine1c.tier_a.publish_cmd")]
struct PublishCmd {
    wasm: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_a.spawn_cmd")]
struct SpawnCmd;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_a.ok")]
struct OkReply;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.tier_a.ctx")]
struct AskCtx;

#[derive(Bound)]
#[kind(name = "test.quine1c.tier_a.driver")]
struct Driver {
    publisher: Handle<Publisher>,
    target: Option<ProtocolRef<EvalProto>>,
    replies: Vec<EvalResp>,
    unanswered: u32,
}

#[actor(spawns(EvalProto))]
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
    fn spawn(&mut self, _: SpawnCmd, turn: &mut Turn<'_, Self>) -> Result<OkReply, Fault> {
        let kind = KindName::new("test.quine1c.tier_a.actor");
        let target = turn
            .spawn_named::<EvalProto>(&kind, &(), &EmptyCfg)
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        self.target = Some(target);
        Ok(OkReply)
    }

    #[tell]
    fn eval(&mut self, req: EvalReq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(target) = self.target {
            let _ = turn.to(target).ask(&req, &AskCtx)?;
        }
        Ok(())
    }

    #[answer]
    fn on_resp(&mut self, (ans, _ctx): (Answered<EvalResp>, AskCtx)) -> Result<(), Fault> {
        match ans {
            Answered::Yes(resp) => self.replies.push(resp),
            Answered::No(_) => self.unanswered += 1,
        }
        Ok(())
    }
}

const EDGE_ACTOR_SOURCE: &str = r#"
use aethereal_actor::{Anywhere, Beginning, Fault, Level, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Clone, Copy, Plain)]
#[kind(name = "test.quine1c.tier_a.cfg")]
pub struct EmptyCfg;

#[derive(Clone, Copy, Plain)]
#[kind(name = "test.quine1c.tier_a.eval_req")]
pub struct EvalReq {
    pub op: u32,
    pub a: i64,
    pub b: i64,
}

#[derive(Clone, Copy, Plain)]
#[kind(name = "test.quine1c.tier_a.eval_resp")]
pub struct EvalResp {
    pub value: i64,
    pub bits: u64,
}

#[derive(Clone, Copy, Plain)]
pub enum ShapeKind {
    Empty,
    Pair(i32, i32),
    Named { x: i32, y: i32 },
}

#[derive(Clone, Copy)]
pub struct PairBox {
    pub left: i64,
    pub right: i64,
}

impl PairBox {
    fn bump(&mut self, delta: i64) {
        self.left += delta;
        self.right -= delta;
    }

    fn sum(&self) -> i64 {
        self.left + self.right
    }
}

fn early_return_nested(n: i64) -> i64 {
    let mut acc: i64 = 0;
    for i in 0i64..20i64 {
        if i == n {
            return acc + 1000;
        }
        acc += i;
    }
    acc
}

fn short_circuit_test(flag: bool, denom: i64) -> i64 {
    let and_res = flag && ((100 / denom) > 0);
    let or_res = !flag || ((100 / denom) > 0);
    let a: i64 = if and_res { 1 } else { 0 };
    let b: i64 = if or_res { 2 } else { 0 };
    a + b
}

fn option_try_chain(x: i64) -> Option<i64> {
    let opt: Option<i64> = if x > 0 { Some(x * 2) } else { None };
    let v = opt?;
    Some(v + 5)
}

fn result_try_chain(x: i64) -> Result<i64, i32> {
    let res: Result<i64, i32> = if x >= 0 { Ok(x + 10) } else { Err(-7) };
    let v = res?;
    Ok(v * 3)
}

fn enum_and_tuple(tag: i64, x: i32, y: i32) -> i64 {
    let s = if tag == 0 {
        ShapeKind::Empty
    } else if tag == 1 {
        ShapeKind::Pair(x, y)
    } else {
        ShapeKind::Named { x, y }
    };
    let pair = (s, 7i64);
    let (shape, bonus) = pair;
    match shape {
        ShapeKind::Empty => bonus,
        ShapeKind::Pair(a, b) if a > b => (a as i64) * 10 + (b as i64) + bonus,
        ShapeKind::Pair(a, b) => (a as i64) + (b as i64) + bonus,
        ShapeKind::Named { x: nx, y: ny } => (nx as i64) * (ny as i64) + bonus,
    }
}

fn inclusive_u8_sum(start: u8, end: u8) -> i64 {
    let mut total: i64 = 0;
    for v in start..=end {
        total += v as i64;
    }
    total
}

fn narrow_bits_and_wrapping(x: i8) -> i64 {
    let ones = x.count_ones() as i64;
    let lz = x.leading_zeros() as i64;
    let tz = x.trailing_zeros() as i64;
    let wrapped = x.wrapping_add(100i8) as i64;
    ones * 10000 + lz * 100 + tz + wrapped * 1000000
}

fn mutate_borrow(p: &mut PairBox, d: i64) -> i64 {
    p.bump(d);
    p.sum() + p.left * 10
}

#[derive(Plain)]
#[kind(name = "test.quine1c.tier_a.actor")]
pub struct EdgeActor {
    pub calls: u64,
}

#[actor(parent = Anywhere)]
impl EdgeActor {
    fn begin(_cfg: EmptyCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
        Ok(Self { calls: 0 })
    }

    #[request]
    fn eval(&mut self, req: EvalReq, turn: &mut Turn) -> Result<EvalResp, Fault> {
        self.calls += 1;
        turn.log(Level::Info, "tier_a.eval");
        match req.op {
            1 => Ok(EvalResp { value: early_return_nested(req.a), bits: self.calls }),
            2 => Ok(EvalResp { value: short_circuit_test(req.a != 0, req.b), bits: 0 }),
            3 => {
                let v = option_try_chain(req.a).unwrap_or(-1);
                Ok(EvalResp { value: v, bits: 0 })
            }
            4 => {
                let v = result_try_chain(req.a).unwrap_or(-99);
                Ok(EvalResp { value: v, bits: 0 })
            }
            5 => Ok(EvalResp { value: enum_and_tuple(req.a, req.b as i32, 3i32), bits: 0 }),
            6 => Ok(EvalResp { value: inclusive_u8_sum(req.a as u8, req.b as u8), bits: 0 }),
            7 => Ok(EvalResp { value: narrow_bits_and_wrapping(req.a as i8), bits: 0 }),
            8 => {
                let mut pb = PairBox { left: req.a, right: req.b };
                let out = mutate_borrow(&mut pb, 5);
                Ok(EvalResp { value: out, bits: pb.left as u64 })
            }
            9 => {
                let r1 = 2.5f32.round();
                let r2 = (-2.5f32).round();
                let mn = f32::NAN.min(4.25f32);
                let mx = f32::NAN.max(-1.5f32);
                let sum = r1 + r2 + mn + mx;
                let neg_zero_bits = (-0.0f32).to_bits() as u64;
                Ok(EvalResp { value: (sum * 100.0f32) as i64, bits: neg_zero_bits })
            }
            // Trap cases: overflow / div-zero / MIN / -1 / shift-width
            100 => {
                let x: u8 = req.a as u8;
                let y: u8 = req.b as u8;
                let z = x + y;
                Ok(EvalResp { value: z as i64, bits: 0 })
            }
            101 => {
                let x: i8 = req.a as i8;
                let y: i8 = req.b as i8;
                let z = x % y;
                Ok(EvalResp { value: z as i64, bits: 0 })
            }
            102 => {
                let x: u8 = req.a as u8;
                let z = x << (req.b as u32);
                Ok(EvalResp { value: z as i64, bits: 0 })
            }
            103 => {
                let x: i32 = req.a as i32;
                let z = x >> (req.b as i32);
                Ok(EvalResp { value: z as i64, bits: 0 })
            }
            _ => Ok(EvalResp { value: -1, bits: turn.now().nanos() }),
        }
    }
}

impl Upgrades for EdgeActor {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
"#;

fn start_harness(wasm: Vec<u8>) -> (Harness<Bench>, aethereal_actor::ActorRef<Driver>) {
    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(NonZeroUsize::new(4).expect("4 parts"), 1 << 20, 1 << 20, 1 << 22, 16).with_guests(runtime).ready();
    let publisher = engine.publisher().expect("publisher");
    let _ = engine.add_root::<Driver>(&(), DriverCfg { publisher }).expect("add driver");
    let mut harness = Harness::bare(engine).expect("bare harness");
    let driver = harness.root::<Driver>();
    let blob = harness.put(wasm).expect("put wasm");
    let pub_req = harness.ask(driver, &PublishCmd { wasm: blob }).expect("publish");
    assert!(matches!(harness.answer(pub_req).expect("pub"), Answered::Yes(OkReply)));
    let sp_req = harness.ask(driver, &SpawnCmd).expect("spawn");
    assert!(matches!(harness.answer(sp_req).expect("spawn"), Answered::Yes(OkReply)));
    (harness, driver)
}

#[test]
fn tier_a_edge_cases_match_rust_semantics_and_name_section_gating() {
    let catalog = KindCatalog::new();
    let compiled_named = compile_module(EDGE_ACTOR_SOURCE, &catalog, &CompileOptions { emit_names: true })
        .expect("EDGE_ACTOR_SOURCE compiles with names");
    let compiled_stripped = compile_module(EDGE_ACTOR_SOURCE, &catalog, &CompileOptions { emit_names: false })
        .expect("EDGE_ACTOR_SOURCE compiles without names");

    let has_name_section = |bytes: &[u8]| {
        Parser::new(0)
            .parse_all(bytes)
            .filter_map(Result::ok)
            .any(|p| matches!(p, Payload::CustomSection(r) if r.name() == "name"))
    };
    assert!(has_name_section(&compiled_named.wasm), "emit_names=true must emit WASM name section");
    assert!(!has_name_section(&compiled_stripped.wasm), "emit_names=false must omit WASM name section");

    let (mut harness, driver) = start_harness(compiled_named.wasm);

    let cases: &[(u32, i64, i64, i64, u64)] = &[
        // 1: early_return_nested(5) == 0+1+2+3+4 + 1000 = 1010
        (1, 5, 0, 1010, 1),
        // 2: short_circuit_test(false, 0): `false && (100/0 > 0)` == false, `true || (100/0 > 0)` == true => 2 (NO TRAP!)
        (2, 0, 0, 2, 0),
        // 3: option_try_chain(4) == Some(13), option_try_chain(-1) == None => -1
        (3, 4, 0, 13, 0),
        (3, -1, 0, -1, 0),
        // 4: result_try_chain(5) == Ok(45), result_try_chain(-1) == Err(-7) => -99
        (4, 5, 0, 45, 0),
        (4, -1, 0, -99, 0),
        // 5: enum + tuple + match guard
        (5, 0, 0, 7, 0),
        (5, 1, 5, 60, 0),
        (5, 1, 2, 12, 0),
        (5, 2, 4, 19, 0),
        // 6: inclusive u8 range 253..=255 without wrapping overflow: 253+254+255 = 762
        (6, 253, 255, 762, 0),
        // 7: narrow i8 bits & wrapping on -1i8: ones=8, lz=0, tz=0, wrapping_add(100)=99
        (7, -1, 0, 99 * 1_000_000 + 8 * 10_000, 0),
        // 7: narrow i8 bits on 0i8: ones=0, lz=8, tz=8, wrapping_add(100)=100
        (7, 0, 0, 100 * 1_000_000 + 8 * 100 + 8, 0),
        // 8: &mut PairBox borrow mutation: (10, 20) -> bump(5) -> (15, 15), sum=30, + 15*10 = 180
        (8, 10, 20, 180, 15),
        // 9: float round(2.5)=3, round(-2.5)=-3, NaN.min(4.25)=4.25, NaN.max(-1.5)=-1.5 => 2.75 * 100 = 275; (-0.0f32).to_bits() = 0x8000_0000
        (9, 0, 0, 275, u64::from((-0.0f32).to_bits())),
    ];

    for &(op, a, b, _, _) in cases {
        harness.tell(driver, &EvalReq { op, a, b }).expect("send eval");
        harness.settle();
    }

    let state = harness.state(driver).expect("driver state");
    assert_eq!(state.unanswered, 0, "no happy-path case should trap");
    assert_eq!(state.replies.len(), cases.len());
    for (idx, (&(_, _, _, exp_val, exp_bits), got)) in cases.iter().zip(&state.replies).enumerate() {
        assert_eq!((got.value, got.bits), (exp_val, exp_bits), "case {idx} mismatch");
    }

    // Verify trap cases (each in a fresh actor instance since a WASM trap ends the guest instance).
    let trap_cases: &[(u32, i64, i64, &str)] = &[
        (100, 250, 10, "u8 addition overflow must trap"),
        (101, -128, -1, "i8::MIN % -1 must trap"),
        (102, 1, 8, "u8 << 8 shift overflow must trap"),
        (103, 16, -1, "i32 >> -1 negative shift must trap"),
    ];
    for &(op, a, b, label) in trap_cases {
        let (mut trap_harness, trap_driver) = start_harness(compiled_stripped.wasm.clone());
        trap_harness.tell(trap_driver, &EvalReq { op, a, b }).expect("send trap req");
        trap_harness.settle();
        let trap_state = trap_harness.state(trap_driver).expect("driver state");
        assert_eq!(trap_state.unanswered, 1, "{label}");
        assert!(trap_state.replies.is_empty(), "{label} must not reply");
    }
}
