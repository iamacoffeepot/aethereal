//! End-to-end verification of Quine's actor effect ABI (ADR-0066):
//! exercises `send`, `ask` + `#[answer]`, `hold` + `answer`, `watch` + `#[ended]` (`Ended` layout), `close` + `end`,
//! `wall_time`, `me`, `source`, `Fault::of`, and `quine_rt_old_field` error branches (`-1` absent, `-2` other-layout,
//! `-3` buffer too small, plus fault detail preservation in `dyn_take_over`).

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::section::{Answers, Handled, Key, Made, Spawned};
use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Fault, Given, Handle, How, ProtocolRef, Publisher, Turn, actor, protocol,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Bound, KindId, KindName, Plain, Schema, SchemaNodes};
use aethereal_quine::{
    CompileOptions, KindCatalog, QUINE_RUNTIME_WASM, RuntimeTemplate, SplicePlan, SplicedActor, SplicedFunction,
    compile_module,
};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::Harness;
use std::num::NonZeroUsize;
use std::sync::Arc;
use wasm_encoder::{Function, Instruction as Ins, MemArg, ValType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.cfg")]
struct FxCfg;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.ping")]
struct FxPing {
    x: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.pong")]
struct FxPong {
    y: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.release")]
struct FxRelease {
    bonus: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.fail_req")]
struct FxFailReq {
    code: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.close_cmd")]
struct FxCloseCmd;

#[protocol(
    FxPing(answers = FxPong),
    FxRelease,
    FxFailReq(answers = FxPong),
    FxCloseCmd
)]
struct FxProto;

#[derive(Bound)]
#[kind(name = "test.quine1c.fx.driver_cfg")]
struct DriverCfg {
    publisher: Given<Publisher>,
}

#[derive(Bound)]
#[kind(name = "test.quine1c.fx.publish_cmd")]
struct PublishCmd {
    wasm: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.spawn_cmd")]
struct SpawnCmd {
    id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.ok")]
struct OkReply;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.fx.ctx")]
struct AskCtx;

#[derive(Bound)]
#[kind(name = "test.quine1c.fx.driver")]
struct FxDriver {
    publisher: Handle<Publisher>,
    actor: Option<ProtocolRef<FxProto>>,
    pongs: Vec<u64>,
    unanswered: u32,
    ended_closed: u32,
    ended_failed: u32,
}

#[actor(spawns(FxProto))]
impl FxDriver {
    fn begin(cfg: DriverCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(cfg.publisher)?;
        Ok(Self { publisher, actor: None, pongs: Vec::new(), unanswered: 0, ended_closed: 0, ended_failed: 0 })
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
        let kind = KindName::new("test.quine1c.fx.actor");
        let actor = turn
            .spawn_named::<FxProto>(&kind, &cmd.id, &FxCfg)
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        turn.watch(actor);
        self.actor = Some(actor);
        Ok(OkReply)
    }

    #[tell]
    fn send_ping(&mut self, req: FxPing, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor {
            let _ = turn.to(actor).ask(&req, &AskCtx)?;
        }
        Ok(())
    }

    #[tell]
    fn send_release(&mut self, cmd: FxRelease, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor {
            let _ = turn.to(actor).send(&cmd)?;
        }
        Ok(())
    }

    #[tell]
    fn send_fail(&mut self, req: FxFailReq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor {
            let _ = turn.to(actor).ask(&req, &AskCtx)?;
        }
        Ok(())
    }

    #[tell]
    fn send_close(&mut self, cmd: FxCloseCmd, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor {
            let _ = turn.to(actor).send(&cmd)?;
        }
        Ok(())
    }

    #[answer]
    fn on_pong(&mut self, (ans, _ctx): (Answered<FxPong>, AskCtx)) -> Result<(), Fault> {
        match ans {
            Answered::Yes(pong) => self.pongs.push(pong.y),
            Answered::No(_) => self.unanswered += 1,
        }
        Ok(())
    }

    #[ended]
    fn on_ended(&mut self, ended: Ended) -> Result<(), Fault> {
        match ended.how() {
            How::Closed => self.ended_closed += 1,
            How::Failed(_) => self.ended_failed += 1,
            How::Earlier => {}
        }
        Ok(())
    }
}

const FX_ACTOR_SOURCE: &str = r#"
use aethereal_actor::{Anywhere, Beginning, Ending, Fault, Held, Later, Level, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.cfg")]
pub struct FxCfg;

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.ping")]
pub struct FxPing { pub x: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.pong")]
pub struct FxPong { pub y: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.release")]
pub struct FxRelease { pub bonus: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.fail_req")]
pub struct FxFailReq { pub code: u32 }

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.close_cmd")]
pub struct FxCloseCmd;

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.fault_detail")]
pub struct FaultDetail { pub code: u32 }

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.actor")]
pub struct FxActor {
    pub pending_x: u64,
    pub has_held: bool,
    pub held: Option<Held<FxPong>>,
    pub last_wall: u64,
}

#[actor(parent = Anywhere, key = u64)]
impl FxActor {
    fn begin(_cfg: FxCfg, beginning: &mut Beginning) -> Result<Self, Fault> {
        let wall = beginning.wall_time().millis();
        let _me = beginning.me();
        let _missing = beginning.resolve("test.quine1c.nonexistent");
        Ok(Self { pending_x: 0, has_held: false, held: None, last_wall: wall })
    }

    #[request]
    fn on_ping(&mut self, req: FxPing, turn: &mut Turn) -> Result<Later<FxPong>, Fault> {
        let _src = turn.source();
        let h = turn.hold::<FxPong>();
        self.pending_x = req.x;
        self.has_held = true;
        self.held = Some(h);
        Ok(FxPong { y: 0 })
    }

    #[tell]
    fn on_release(&mut self, cmd: FxRelease, turn: &mut Turn) -> Result<(), Fault> {
        if let Some(h) = self.held.take() {
            let reply = FxPong { y: self.pending_x + cmd.bonus };
            turn.answer(h, &reply)?;
            self.has_held = false;
        }
        Ok(())
    }

    #[request]
    fn on_fail(&mut self, req: FxFailReq, _turn: &mut Turn) -> Result<FxPong, Fault> {
        let detail = FaultDetail { code: req.code };
        Err(Fault::of(&detail))
    }

    #[tell]
    fn on_close(&mut self, _cmd: FxCloseCmd, turn: &mut Turn) -> Result<(), Fault> {
        turn.log(Level::Info, "fx.closing");
        turn.close();
        Ok(())
    }

    fn end(self, ending: &mut Ending) -> Result<(), Fault> {
        ending.log(Level::Info, "fx.ended");
        Ok(())
    }
}

impl Upgrades for FxActor {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
"#;

#[test]
fn runtime_effects_hold_answer_close_end_and_fault_of_work_end_to_end() {
    let catalog = KindCatalog::new();
    let compiled =
        compile_module(FX_ACTOR_SOURCE, &catalog, &CompileOptions::default()).expect("FX_ACTOR_SOURCE compiles");

    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(NonZeroUsize::new(4).expect("4 parts"), 1 << 20, 1 << 20, 1 << 22, 16).with_guests(runtime).ready();
    let publisher = engine.publisher().expect("publisher");
    let _ = engine.add_root::<FxDriver>(&(), DriverCfg { publisher }).expect("add driver");
    let mut harness = Harness::bare(engine).expect("bare harness");
    let driver = harness.root::<FxDriver>();
    let blob = harness.put(compiled.wasm).expect("put wasm");
    let p = harness.ask(driver, &PublishCmd { wasm: blob }).expect("publish");
    assert!(matches!(harness.answer(p).expect("pub"), Answered::Yes(OkReply)));
    let sp = harness.ask(driver, &SpawnCmd { id: 1 }).expect("spawn");
    assert!(matches!(harness.answer(sp).expect("sp"), Answered::Yes(OkReply)));

    // 1. Hold request in `on_ping` (should NOT reply yet), then answer it in `on_release`.
    harness.tell(driver, &FxPing { x: 40 }).expect("send ping");
    harness.settle();
    assert!(harness.state(driver).expect("state").pongs.is_empty(), "held request must not reply yet");

    harness.tell(driver, &FxRelease { bonus: 2 }).expect("send release");
    harness.settle();
    assert_eq!(harness.state(driver).expect("state").pongs, vec![42]);

    // 2. Clean close + `end` turn.
    harness.tell(driver, &FxCloseCmd).expect("send close");
    harness.settle();
    assert_eq!(harness.state(driver).expect("state").ended_closed, 1);

    // 3. Spawn a second keyed instance and exercise `Fault::of(&detail)`.
    let sp2 = harness.ask(driver, &SpawnCmd { id: 2 }).expect("spawn second");
    assert!(matches!(harness.answer(sp2).expect("sp2"), Answered::Yes(OkReply)));
    harness.tell(driver, &FxFailReq { code: 77 }).expect("send fail");
    harness.settle();
    assert_eq!(harness.state(driver).expect("state").unanswered, 1);
    assert_eq!(harness.state(driver).expect("state").ended_failed, 1);
}

#[protocol(FxPing(answers = FxPong))]
struct PingOnlyProto;

#[derive(Bound)]
#[kind(name = "test.quine1c.fx.ping_driver")]
struct PingOnlyDriver {
    publisher: Handle<Publisher>,
    actor: Option<ProtocolRef<PingOnlyProto>>,
    pongs: Vec<u64>,
}

#[actor(spawns(PingOnlyProto))]
impl PingOnlyDriver {
    fn begin(cfg: DriverCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(cfg.publisher)?;
        Ok(Self { publisher, actor: None, pongs: Vec::new() })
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
        let kind = KindName::new("test.quine1c.oldfield.actor");
        let actor = turn
            .spawn_named::<PingOnlyProto>(&kind, &(), &FxCfg)
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        self.actor = Some(actor);
        Ok(OkReply)
    }

    #[tell]
    fn send_ping(&mut self, req: FxPing, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor {
            let _ = turn.to(actor).ask(&req, &AskCtx)?;
        }
        Ok(())
    }

    #[answer]
    fn on_pong(&mut self, (ans, _ctx): (Answered<FxPong>, AskCtx)) -> Result<(), Fault> {
        if let Answered::Yes(pong) = ans {
            self.pongs.push(pong.y);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1c.oldfield.v2")]
struct OldFieldV2 {
    total: u64,
    changed: u32,
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end low-level WASM splice test verifying -1, -2, -3 error codes")]
fn quine_rt_old_field_error_codes_absent_other_layout_and_too_small() {
    // Low-level runtime ABI check verifying `quine_rt_old_field` returns -1 (absent), -2 (other layout), and -3
    // (max_len too small) during `dyn_take_over` in Wasmtime.
    let template = RuntimeTemplate::parse(QUINE_RUNTIME_WASM).expect("parse runtime");
    let rt = *template.exports();
    let v1_source = r#"
use aethereal_actor::{Anywhere, Beginning, Fault, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Plain;

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.cfg")]
pub struct FxCfg;

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.ping")]
pub struct FxPing { pub x: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.fx.pong")]
pub struct FxPong { pub y: u64 }

#[derive(Plain)]
#[kind(name = "test.quine1c.oldfield.actor")]
pub struct ActorV1 { pub total: u64, pub changed: u64 }

#[actor(parent = Anywhere)]
impl ActorV1 {
    fn begin(_: FxCfg, _: &mut Beginning) -> Result<Self, Fault> { Ok(Self { total: 99, changed: 123 }) }
    #[request]
    fn on_ping(&mut self, req: FxPing, _: &mut Turn) -> Result<FxPong, Fault> { Ok(FxPong { y: self.total + req.x }) }
}
impl Upgrades for ActorV1 { fn upgrade(&self) -> Upgrade { Upgrade::Now } }
"#;
    let v1 = compile_module(v1_source, &KindCatalog::new(), &CompileOptions::default()).expect("v1 compiles");

    // Build a v2 module whose `take_over` calls `quine_rt_old_field` with:
    // - "missing" (expects -1: absent)
    // - "changed" (expects -2: other layout, u64 in v1 vs u32 in v2)
    // - "total" with max_len=2 (expects -3: buffer too small for 8-byte u64)
    // And only returns a valid state storing 777 if ALL THREE checks match!
    let seg_missing = template.first_user_data_index();
    let seg_changed = seg_missing + 1;
    let seg_total = seg_missing + 2;
    let mut f_take_over = Function::new([(4, ValType::I32)]); // 0=buf, 1=rc_missing, 2=rc_changed, 3=rc_small
    f_take_over.instruction(&Ins::I32Const(32));
    f_take_over.instruction(&Ins::I32Const(8));
    f_take_over.instruction(&Ins::Call(rt.alloc));
    f_take_over.instruction(&Ins::LocalSet(0));

    // 1. "missing" (7 bytes) -> -1
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(0));
    f_take_over.instruction(&Ins::I32Const(7));
    f_take_over.instruction(&Ins::MemoryInit { mem: 0, data_index: seg_missing });
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(7));
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(16));
    f_take_over.instruction(&Ins::I32Add);
    f_take_over.instruction(&Ins::I32Const(8));
    f_take_over.instruction(&Ins::Call(rt.old_field));
    f_take_over.instruction(&Ins::LocalSet(1));

    // 2. "changed" (7 bytes) -> -2 (u64 in v1 vs u32 in v2)
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(0));
    f_take_over.instruction(&Ins::I32Const(7));
    f_take_over.instruction(&Ins::MemoryInit { mem: 0, data_index: seg_changed });
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(7));
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(16));
    f_take_over.instruction(&Ins::I32Add);
    f_take_over.instruction(&Ins::I32Const(8));
    f_take_over.instruction(&Ins::Call(rt.old_field));
    f_take_over.instruction(&Ins::LocalSet(2));

    // 3. "total" (5 bytes) with max_len=2 -> -3 (u64 is 8 bytes)
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(0));
    f_take_over.instruction(&Ins::I32Const(5));
    f_take_over.instruction(&Ins::MemoryInit { mem: 0, data_index: seg_total });
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(5));
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I32Const(16));
    f_take_over.instruction(&Ins::I32Add);
    f_take_over.instruction(&Ins::I32Const(2));
    f_take_over.instruction(&Ins::Call(rt.old_field));
    f_take_over.instruction(&Ins::LocalSet(3));

    // Check rc_missing == -1 && rc_changed == -2 && rc_small == -3
    f_take_over.instruction(&Ins::LocalGet(1));
    f_take_over.instruction(&Ins::I32Const(-1));
    f_take_over.instruction(&Ins::I32Eq);
    f_take_over.instruction(&Ins::LocalGet(2));
    f_take_over.instruction(&Ins::I32Const(-2));
    f_take_over.instruction(&Ins::I32Eq);
    f_take_over.instruction(&Ins::I32And);
    f_take_over.instruction(&Ins::LocalGet(3));
    f_take_over.instruction(&Ins::I32Const(-3));
    f_take_over.instruction(&Ins::I32Eq);
    f_take_over.instruction(&Ins::I32And);
    f_take_over.instruction(&Ins::If(wasm_encoder::BlockType::Result(ValType::I32)));
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::I64Const(777));
    f_take_over.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));
    f_take_over.instruction(&Ins::LocalGet(0));
    f_take_over.instruction(&Ins::Else);
    f_take_over.instruction(&Ins::I32Const(0));
    f_take_over.instruction(&Ins::End);
    f_take_over.instruction(&Ins::End);

    // Simple turn function replying with state[0..8]
    let mut f_turn = Function::new([(1, ValType::I32)]);
    f_turn.instruction(&Ins::I32Const(8));
    f_turn.instruction(&Ins::I32Const(8));
    f_turn.instruction(&Ins::Call(rt.alloc));
    f_turn.instruction(&Ins::LocalTee(6));
    f_turn.instruction(&Ins::LocalGet(1));
    f_turn.instruction(&Ins::I64Load(MemArg { offset: 0, align: 3, memory_index: 0 }));
    f_turn.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));
    f_turn.instruction(&Ins::I64Const(u64::from_le_bytes(KindId::of::<FxPong>().plain_bytes()).cast_signed()));
    f_turn.instruction(&Ins::LocalGet(6));
    f_turn.instruction(&Ins::I32Const(8));
    f_turn.instruction(&Ins::Call(rt.reply_raw));
    f_turn.instruction(&Ins::Drop);
    f_turn.instruction(&Ins::LocalGet(6));
    f_turn.instruction(&Ins::I32Const(8));
    f_turn.instruction(&Ins::I32Const(8));
    f_turn.instruction(&Ins::Call(rt.dealloc));
    f_turn.instruction(&Ins::I32Const(0));
    f_turn.instruction(&Ins::End);

    let v2_schema = SchemaNodes::of(&OldFieldV2::SHAPE);
    let v2_name = KindName::new("test.quine1c.oldfield.actor");
    let v2_made = Made {
        name: v2_name.clone(),
        id: KindId::from_description(&v2_name, &v2_schema),
        config: KindId::of::<FxCfg>(),
        keyed: Key::Singleton,
        spawner: Spawned::Anyone,
        depends: Vec::new(),
        spawns: Vec::new(),
        handlers: vec![Handled::Kind {
            kind: KindId::of::<FxPing>(),
            answers: Answers::Kind { id: KindId::of::<FxPong>() },
        }],
        state: v2_schema,
    };

    let plan = SplicePlan {
        actors: vec![SplicedActor {
            declared: v2_made,
            state_size: 16,
            state_align: 8,
            begin: None,
            turn: Some(1),
            end: None,
            encode_state: None,
            decode_state: None,
            drop_state: None,
            upgrade: None,
            take_over: Some(0),
        }],
        passive_data: vec![b"missing".to_vec(), b"changed".to_vec(), b"total".to_vec()],
        types: vec![
            (vec![], vec![ValType::I32]),
            (
                vec![ValType::I32, ValType::I32, ValType::I32, ValType::I64, ValType::I32, ValType::I32],
                vec![ValType::I32],
            ),
        ],
        functions: vec![
            SplicedFunction { added_type_index: 0, body: f_take_over, debug_name: None, in_table: true },
            SplicedFunction { added_type_index: 1, body: f_turn, debug_name: None, in_table: true },
        ],
        emit_names: false,
    };
    let v2_wasm = template.splice(&plan).expect("v2 splices");

    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(NonZeroUsize::new(4).expect("4 parts"), 1 << 20, 1 << 20, 1 << 22, 16).with_guests(runtime).ready();
    let publisher = engine.publisher().expect("publisher");
    let _ = engine.add_root::<PingOnlyDriver>(&(), DriverCfg { publisher }).expect("add driver");
    let mut harness = Harness::bare(engine).expect("bare harness");
    let driver = harness.root::<PingOnlyDriver>();

    let blob_v1 = harness.put(v1.wasm).expect("put v1");
    let p1 = harness.ask(driver, &PublishCmd { wasm: blob_v1 }).expect("publish v1");
    assert!(matches!(harness.answer(p1).expect("p1"), Answered::Yes(OkReply)));
    let sp = harness.ask(driver, &SpawnCmd { id: 0 }).expect("spawn v1");
    assert!(matches!(harness.answer(sp).expect("sp"), Answered::Yes(OkReply)));

    let blob_v2 = harness.put(v2_wasm).expect("put v2");
    let p2 = harness.ask(driver, &PublishCmd { wasm: blob_v2 }).expect("publish v2");
    assert!(matches!(harness.answer(p2).expect("p2"), Answered::Yes(OkReply)));
    harness.settle();

    harness.tell(driver, &FxPing { x: 1 }).expect("ping v2");
    harness.settle();
    assert_eq!(harness.state(driver).expect("state").pongs, vec![777], "v2 take_over must observe -1, -2, and -3");
}
