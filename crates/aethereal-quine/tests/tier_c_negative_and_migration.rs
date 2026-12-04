//! Tier C negative compile-error parity and non-skippable bidirectional Quine <-> rustc live hot-upgrade tests
//! (ADR-0054, ADR-0066 §5).

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    Answered, Bytes, Given, Handle, OldState, Portability, ProtocolRef, Publisher, Written, protocol,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Bound, KindId, KindName, Schema, SchemaNodes};
use aethereal_quine::{CompileError, CompileOptions, KindCatalog, compile_module};
use aethereal_quine_macros::quine;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::Harness;
use std::num::NonZeroUsize;
use std::sync::Arc;

quine! {
    use aethereal_actor::{Anywhere, Beginning, Fault, Portable, TakeOverError, Turn, Upgrade, Upgrades, actor};
    use aethereal_data::Plain;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1c.mig.cfg")]
    pub struct MigCfg {
        pub initial: u64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1c.mig.add_req")]
    pub struct MigAddReq {
        pub delta: u64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1c.mig.add_resp")]
    pub struct MigAddResp {
        pub total: u64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, aethereal_actor::Portability)]
    #[kind(name = "test.quine1c.mig.counter")]
    pub struct RustcCounterV1 {
        pub total: u64,
    }

    #[actor(parent = Anywhere)]
    impl RustcCounterV1 {
        fn begin(cfg: MigCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
            Ok(Self { total: cfg.initial })
        }

        #[request]
        fn add(&mut self, req: MigAddReq, _turn: &mut Turn) -> Result<MigAddResp, Fault> {
            self.total += req.delta;
            Ok(MigAddResp { total: self.total })
        }
    }

    impl Upgrades for RustcCounterV1 {
        fn upgrade(&self) -> Upgrade {
            Upgrade::Now
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, aethereal_actor::Portability)]
    #[kind(name = "test.quine1c.mig.counter_v3_layout")]
    pub struct RustcCounterV3 {
        pub total: u64,
        pub bonus: u64,
    }

    #[actor(parent = Anywhere)]
    impl RustcCounterV3 {
        fn begin(cfg: MigCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
            Ok(Self { total: cfg.initial, bonus: 100 })
        }

        #[request]
        fn add(&mut self, req: MigAddReq, _turn: &mut Turn) -> Result<MigAddResp, Fault> {
            self.total += req.delta;
            Ok(MigAddResp { total: self.total + self.bonus })
        }
    }

    impl Upgrades for RustcCounterV3 {
        fn upgrade(&self) -> Upgrade {
            Upgrade::Now
        }

        fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
            let Some(total) = old.form.total? else {
                return Err(TakeOverError::missing("total"));
            };
            let bonus = old.form.bonus?.unwrap_or(100);
            Ok(Self { total, bonus })
        }
    }
}

#[protocol(MigAddReq(answers = MigAddResp))]
struct MigProto;

#[derive(Bound)]
#[kind(name = "test.quine1c.mig.driver_cfg")]
struct DriverCfg {
    publisher: Given<Publisher>,
}

#[derive(Bound)]
#[kind(name = "test.quine1c.mig.publish_cmd")]
struct PublishCmd {
    wasm: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.mig.spawn_cmd")]
struct SpawnCmd {
    initial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.mig.ok")]
struct OkReply;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.mig.ctx")]
struct AskCtx;

#[derive(Bound)]
#[kind(name = "test.quine1c.mig.driver")]
struct Driver {
    publisher: Handle<Publisher>,
    target: Option<ProtocolRef<MigProto>>,
    replies: Vec<u64>,
    unanswered: u32,
}

#[actor(spawns(MigProto))]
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
        let kind = KindName::new("test.quine1c.mig.counter");
        let target = turn
            .spawn_named::<MigProto>(&kind, &(), &MigCfg { initial: cmd.initial })
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        self.target = Some(target);
        Ok(OkReply)
    }

    #[tell]
    fn add(&mut self, req: MigAddReq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(target) = self.target {
            let _ = turn.to(target).ask(&req, &AskCtx)?;
        }
        Ok(())
    }

    #[answer]
    fn on_resp(&mut self, (ans, _ctx): (Answered<MigAddResp>, AskCtx)) -> Result<(), Fault> {
        match ans {
            Answered::Yes(resp) => self.replies.push(resp.total),
            Answered::No(_) => self.unanswered += 1,
        }
        Ok(())
    }
}

const QUINE_COUNTER_V1: &str = r#"
use aethereal_actor::{Anywhere, Beginning, Fault, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.cfg")]
pub struct MigCfg { pub initial: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_req")]
pub struct MigAddReq { pub delta: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_resp")]
pub struct MigAddResp { pub total: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.counter")]
pub struct Counter { pub total: u64 }

#[actor(parent = Anywhere)]
impl Counter {
    fn begin(cfg: MigCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
        Ok(Self { total: cfg.initial })
    }

    #[request]
    fn add(&mut self, req: MigAddReq, _turn: &mut Turn) -> Result<MigAddResp, Fault> {
        self.total += req.delta;
        Ok(MigAddResp { total: self.total })
    }
}

impl Upgrades for Counter {
    fn upgrade(&self) -> Upgrade { Upgrade::Now }
}
"#;

const QUINE_COUNTER_V2_SAME_SCHEMA: &str = r#"
use aethereal_actor::{Anywhere, Beginning, Fault, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.cfg")]
pub struct MigCfg { pub initial: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_req")]
pub struct MigAddReq { pub delta: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_resp")]
pub struct MigAddResp { pub total: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.counter")]
pub struct Counter { pub total: u64 }

#[actor(parent = Anywhere)]
impl Counter {
    fn begin(cfg: MigCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
        Ok(Self { total: cfg.initial })
    }

    #[request]
    fn add(&mut self, req: MigAddReq, _turn: &mut Turn) -> Result<MigAddResp, Fault> {
        self.total += req.delta * 2;
        Ok(MigAddResp { total: self.total })
    }
}

impl Upgrades for Counter {
    fn upgrade(&self) -> Upgrade { Upgrade::Now }
}
"#;

const QUINE_COUNTER_V3_SCHEMA_CHANGE: &str = r#"
use aethereal_actor::{Anywhere, Beginning, Fault, Portable, TakeOverError, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.cfg")]
pub struct MigCfg { pub initial: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_req")]
pub struct MigAddReq { pub delta: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_resp")]
pub struct MigAddResp { pub total: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.counter")]
pub struct Counter {
    pub total: u64,
    pub bonus: u64,
}

#[actor(parent = Anywhere)]
impl Counter {
    fn begin(cfg: MigCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
        Ok(Self { total: cfg.initial, bonus: 100 })
    }

    #[request]
    fn add(&mut self, req: MigAddReq, _turn: &mut Turn) -> Result<MigAddResp, Fault> {
        self.total += req.delta;
        Ok(MigAddResp { total: self.total + self.bonus })
    }
}

impl Upgrades for Counter {
    fn upgrade(&self) -> Upgrade { Upgrade::Now }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(total) = old.form.total? else {
            return Err(TakeOverError::missing("total"));
        };
        let bonus = old.form.bonus?.unwrap_or(100);
        Ok(Self { total, bonus })
    }
}
"#;

/// Schema-changing v4 that tries to read `total` as `u32` (wrong layout -> `-2` `OtherLayout`) so upgrade refuses!
const QUINE_COUNTER_V4_MISMATCH: &str = r#"
use aethereal_actor::{Anywhere, Beginning, Fault, Portable, TakeOverError, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.cfg")]
pub struct MigCfg { pub initial: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_req")]
pub struct MigAddReq { pub delta: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.add_resp")]
pub struct MigAddResp { pub total: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.mig.counter")]
pub struct Counter {
    pub total: u32,
}

#[actor(parent = Anywhere)]
impl Counter {
    fn begin(cfg: MigCfg, _turn: &mut Beginning) -> Result<Self, Fault> {
        Ok(Self { total: cfg.initial as u32 })
    }

    #[request]
    fn add(&mut self, req: MigAddReq, _turn: &mut Turn) -> Result<MigAddResp, Fault> {
        self.total += req.delta as u32;
        Ok(MigAddResp { total: self.total as u64 })
    }
}

impl Upgrades for Counter {
    fn upgrade(&self) -> Upgrade { Upgrade::Now }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(total) = old.form.total? else {
            return Err(TakeOverError::missing("total"));
        };
        Ok(Self { total })
    }
}
"#;

#[test]
fn tier_c_negative_compile_errors_report_real_spans_and_reject_invalid_programs() {
    let catalog = KindCatalog::new();
    let opts = CompileOptions::default();

    let invalid_cases: &[(&str, &str)] = &[
        ("unsafe block", "fn bad() { unsafe { } }"),
        ("async fn", "async fn bad() {}"),
        ("user trait", "trait Foo { fn x(&self); }"),
        ("generic struct", "struct Wrap<T> { v: T }"),
        ("explicit lifetime", "fn bad<'a>(x: &'a i32) -> i32 { *x }"),
        ("returning reference", "fn bad(x: &i32) -> &i32 { x }"),
        ("reference in struct", "struct Bad { r: &i32 }"),
        ("Box type", "struct Bad { b: Box<i32> }"),
        ("float remainder", "fn bad(a: f32, b: f32) -> f32 { a % b }"),
        ("u8 literal overflow", "fn bad() -> u8 { 256u8 }"),
        ("i8 literal underflow", "fn bad() -> i8 { -129i8 }"),
        (
            "use after move",
            "struct NonCopy { v: i32 }\nfn consume(x: NonCopy) -> i32 { x.v }\nfn bad() -> i32 { let a = NonCopy { v: 1 }; let _ = consume(a); consume(a) }",
        ),
        (
            "move outer local in loop",
            "struct NonCopy { v: i32 }\nfn consume(x: NonCopy) -> i32 { x.v }\nfn bad() { let a = NonCopy { v: 1 }; for _ in 0..3 { let _ = consume(a); } }",
        ),
        ("assign to immutable", "fn bad() { let x = 1; x = 2; }"),
        (
            "double mut borrow",
            "fn two(a: &mut i32, b: &mut i32) { *a += *b; }\nfn bad() { let mut x = 1; two(&mut x, &mut x); }",
        ),
        ("non-exhaustive match", "enum E { A, B }\nfn bad(e: E) -> i32 { match e { E::A => 1 } }"),
        ("recursive struct", "struct Loop { next: Loop }"),
        (
            "missing begin",
            "use aethereal_actor::actor;\nuse aethereal_data::Plain;\n#[derive(Plain)]\n#[kind(name = \"test.bad.actor\")]\nstruct A;\n#[actor]\nimpl A {}",
        ),
    ];

    for &(label, src) in invalid_cases {
        let Err(CompileError::Diagnostics(diags)) = compile_module(src, &catalog, &opts) else {
            panic!("expected compile diagnostics for `{label}`");
        };
        assert!(!diags.is_empty(), "empty diagnostics for `{label}`");
        assert!(diags[0].span.line >= 1, "expected 1-based line span for `{label}`");
        assert!(diags[0].span.column >= 1, "expected 1-based column span for `{label}`");
    }
}

#[test]
fn tier_c_live_quine_v1_to_v2_to_v3_and_bidirectional_rustc_portability_parity() {
    let catalog = KindCatalog::new();
    let opts = CompileOptions::default();

    let v1 = compile_module(QUINE_COUNTER_V1, &catalog, &opts).expect("v1 compiles");
    let v2 = compile_module(QUINE_COUNTER_V2_SAME_SCHEMA, &catalog, &opts).expect("v2 compiles");
    let v3 = compile_module(QUINE_COUNTER_V3_SCHEMA_CHANGE, &catalog, &opts).expect("v3 compiles");
    let v4_mismatch = compile_module(QUINE_COUNTER_V4_MISMATCH, &catalog, &opts).expect("v4 mismatch compiles");

    // 1. Exact KindId and SchemaNodes parity between rustc `quine!` and Quine compiler!
    assert_eq!(
        v1.ir.actors[0].declared.id,
        KindId::of::<RustcCounterV1>(),
        "Quine KindId must match rustc KindId::of::<RustcCounterV1>()"
    );
    assert!(
        v1.ir.actors[0].declared.state.same_layout(&SchemaNodes::of(&RustcCounterV1::SHAPE)),
        "Quine v1 schema must share layout with rustc RustcCounterV1"
    );
    assert!(
        v3.ir.actors[0].declared.state.same_layout(&SchemaNodes::of(&RustcCounterV3::SHAPE)),
        "Quine v3 schema must share layout with rustc RustcCounterV3"
    );

    // 2. Verify rustc `Portability::read` + `Upgrades::take_over` seamlessly reads state written with Quine's v1 schema!
    let rustc_v1_written = Written::of(&RustcCounterV1 { total: 42 }).expect("encode v1");
    let quine_v1_schema = &v1.ir.actors[0].declared.state;
    let old_state = OldState::new(&rustc_v1_written, quine_v1_schema, 1024);
    let portable = RustcCounterV3::read(&old_state).expect("rustc reads Quine v1 schema");
    let migrated_rustc = RustcCounterV3::take_over(portable).expect("rustc take_over from Quine v1 schema");
    assert_eq!(migrated_rustc, RustcCounterV3 { total: 42, bonus: 100 });

    // 3. Live hot-upgrade in Wasmtime: Quine v1 -> v2 (same schema) -> v3 (schema change via `old.form.total?`) -> v4 (refused on OtherLayout, keeping v3 alive!).
    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(NonZeroUsize::new(4).expect("4 parts"), 1 << 20, 1 << 20, 1 << 22, 16).with_guests(runtime).ready();
    let publisher = engine.publisher().expect("publisher");
    let _ = engine.add_root::<Driver>(&(), DriverCfg { publisher }).expect("add driver");
    let mut harness = Harness::bare(engine).expect("bare harness");
    let driver = harness.root::<Driver>();

    let blob_v1 = harness.put(v1.wasm).expect("put v1");
    let p1 = harness.ask(driver, &PublishCmd { wasm: blob_v1 }).expect("publish v1");
    assert!(matches!(harness.answer(p1).expect("p1"), Answered::Yes(OkReply)));
    let sp = harness.ask(driver, &SpawnCmd { initial: 10 }).expect("spawn v1");
    assert!(matches!(harness.answer(sp).expect("sp"), Answered::Yes(OkReply)));

    // v1: 10 + 5 = 15
    harness.tell(driver, &MigAddReq { delta: 5 }).expect("v1 add");
    harness.settle();

    // Hot-upgrade v1 -> v2 (same schema: delta * 2): 15 + 3*2 = 21
    let blob_v2 = harness.put(v2.wasm).expect("put v2");
    let p2 = harness.ask(driver, &PublishCmd { wasm: blob_v2 }).expect("publish v2");
    assert!(matches!(harness.answer(p2).expect("p2"), Answered::Yes(OkReply)));
    harness.settle();
    harness.tell(driver, &MigAddReq { delta: 3 }).expect("v2 add");
    harness.settle();

    // Hot-upgrade v2 -> v3 (schema change `{ total }` -> `{ total, bonus = 100 }`): 21 + 4 = 25, reply = 25 + 100 = 125
    let blob_v3 = harness.put(v3.wasm).expect("put v3");
    let p3 = harness.ask(driver, &PublishCmd { wasm: blob_v3 }).expect("publish v3");
    assert!(matches!(harness.answer(p3).expect("p3"), Answered::Yes(OkReply)));
    harness.settle();
    harness.tell(driver, &MigAddReq { delta: 4 }).expect("v3 add");
    harness.settle();

    // Publish incompatible v4 (`total: u32` vs `u64`): `quine_rt_old_field` returns -2 (OtherLayout), `old.form.total?`
    // returns `Err(TakeOverError)`, engine parks the upgrade cleanly, and v3 stays alive and keeps serving!
    let blob_v4 = harness.put(v4_mismatch.wasm).expect("put v4");
    let p4 = harness.ask(driver, &PublishCmd { wasm: blob_v4 }).expect("publish v4");
    assert!(matches!(harness.answer(p4).expect("p4"), Answered::Yes(OkReply)));
    harness.settle();
    harness.tell(driver, &MigAddReq { delta: 1 }).expect("v3 still alive after refused v4");
    harness.settle();

    let state = harness.state(driver).expect("driver state");
    assert_eq!(state.unanswered, 0);
    assert_eq!(state.replies, vec![15, 21, 125, 126]);
}
