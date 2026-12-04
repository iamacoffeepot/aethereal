//! End-to-end verification of `RuntimeTemplate::parse(QUINE_RUNTIME_WASM)` + zero-linker section splicing inside the
//! real Wasmtime `Engine` + `Harness` (ADR-0054, ADR-0066):
//! - Spliced stateful actor using `begin`, `turn`, `encode_state`, `decode_state`, `drop_state`, `upgrade`, `end`,
//!   `reply_raw`, `log`, `now`, `set_fault` (faulting + clearing stale fault), `f32::round` (ties away from zero),
//!   and `f32::min` (non-NaN preference).
//! - Live same-schema hot-upgrade (v1 -> v2, code-only edit).
//! - Live schema-changing hot-upgrade (v2 `{ total: u64 }` -> v3 `{ total: u64, bonus: u64 }`) via `take_over` and
//!   `quine_rt_old_field` backed by `aethereal_data::NamedFields::field_at`.
//! - `SplicePlan::emit_names` gating of the WASM `"name"` custom section.

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::section::{self, Answers, Handled, Key, Made, Spawned};
use aethereal_actor::{
    Answered, Beginning, Bytes, Fault, Given, Handle, ProtocolRef, Publisher, Turn, actor, protocol,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Bound, KindId, KindName, Plain, Schema, SchemaNodes};
use aethereal_quine::{
    QUINE_RUNTIME_WASM, RuntimeExports, RuntimeTemplate, SplicePlan, SplicedActor, SplicedFunction, validate_wasm,
};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::Harness;
use std::num::NonZeroUsize;
use std::sync::Arc;
use wasm_encoder::{BlockType, Function, Instruction as Ins, MemArg, ValType};
use wasmparser::{Parser, Payload};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.counter_cfg")]
struct CounterCfg {
    initial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.counter_state")]
struct CounterStateV1 {
    total: u64,
}

/// Evolved v3 state adding a `bonus: u64` field alongside the surviving `total: u64` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.counter_state_v3_layout")]
struct CounterStateV3Layout {
    total: u64,
    bonus: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.add_req")]
struct AddReq {
    delta: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.add_resp")]
struct AddResp {
    total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.bad_delta")]
struct BadDelta;

#[protocol(AddReq(answers = AddResp))]
struct CounterProto;

#[derive(Bound)]
#[kind(name = "test.quine1b.driver_cfg")]
struct DriverCfg {
    publisher: Given<Publisher>,
}

#[derive(Bound)]
#[kind(name = "test.quine1b.publish_cmd")]
struct PublishCmd {
    wasm: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.spawn_cmd")]
struct SpawnCmd {
    initial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.ok")]
struct OkReply;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.ask_ctx")]
struct ForwardCtx;

#[derive(Bound)]
#[kind(name = "test.quine1b.driver")]
struct DriverActor {
    publisher: Handle<Publisher>,
    counter: Option<ProtocolRef<CounterProto>>,
    replies: Vec<u64>,
    unanswered: u32,
}

#[actor(spawns(CounterProto))]
impl DriverActor {
    fn begin(cfg: DriverCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(cfg.publisher)?;
        Ok(Self { publisher, counter: None, replies: Vec::new(), unanswered: 0 })
    }

    #[request]
    fn publish(&mut self, req: PublishCmd, turn: &mut Turn<'_, Self>) -> Result<OkReply, Fault> {
        let _ = turn.load_code(&req.wasm).map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        let _ = turn
            .publish(&self.publisher, &[req.wasm])
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        Ok(OkReply)
    }

    #[request]
    fn spawn(&mut self, cmd: SpawnCmd, turn: &mut Turn<'_, Self>) -> Result<OkReply, Fault> {
        let kind = KindName::new("test.quine1b.counter_state");
        let counter = turn
            .spawn_named::<CounterProto>(&kind, &(), &CounterCfg { initial: cmd.initial })
            .map_err(|_| Fault::of_parts(KindId::of::<OkReply>(), Vec::new()))?;
        self.counter = Some(counter);
        Ok(OkReply)
    }

    #[tell]
    fn add(&mut self, req: AddReq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(counter) = self.counter {
            let _ = turn.to(counter).ask(&req, &ForwardCtx)?;
        }
        Ok(())
    }

    #[answer]
    fn on_add_resp(&mut self, (ans, _ctx): (Answered<AddResp>, ForwardCtx)) -> Result<(), Fault> {
        match ans {
            Answered::Yes(resp) => self.replies.push(resp.total),
            Answered::No(_) => self.unanswered += 1,
        }
        Ok(())
    }
}

/// Builds a v1/v2 counter actor (`{ total: u64 }`) exercising `begin`, `turn`, `encode_state`, `decode_state`,
/// `drop_state`, `upgrade`, `end`, `log` via passive data, `f32::round(2.5) == 3`, `f32::min(NaN, 1.0) == 1`, and
/// `set_fault` when `delta == u64::MAX`.
fn counter_v1_types() -> Vec<(Vec<ValType>, Vec<ValType>)> {
    vec![
        (vec![ValType::I32, ValType::I32, ValType::I32], vec![ValType::I32]),
        (vec![ValType::I32, ValType::I32, ValType::I32, ValType::I64, ValType::I32, ValType::I32], vec![ValType::I32]),
        (vec![ValType::I32, ValType::I32], vec![ValType::I32]),
        (vec![ValType::I32], vec![ValType::I32]),
        (vec![ValType::I32], vec![]),
        (vec![ValType::I32], vec![ValType::I32]),
        (vec![ValType::I32, ValType::I32, ValType::I32], vec![ValType::I32]),
    ]
}

fn build_counter_v1_v2(extra_bonus: i64, emit_names: bool) -> Vec<u8> {
    let template = RuntimeTemplate::parse(QUINE_RUNTIME_WASM).expect("parse embedded QUINE_RUNTIME_WASM");
    let rt = *template.exports();
    let log_msg = b"quine1b.counter.add";
    let log_len = u32::try_from(log_msg.len()).expect("log len");
    let log_seg_idx = template.first_user_data_index();

    let types = counter_v1_types();
    let f_begin = build_begin_v1(rt);
    let f_turn = build_turn_v1(rt, log_seg_idx, log_len, extra_bonus);
    let f_encode = build_encode_8(rt);
    let f_decode = build_decode_8(rt);
    let f_drop = build_drop_sized(rt, 8, 8);
    let f_upgrade = build_upgrade_now();
    let f_end = build_end_ok(rt);

    let made = Made {
        name: KindName::new("test.quine1b.counter_state"),
        id: KindId::of::<CounterStateV1>(),
        config: KindId::of::<CounterCfg>(),
        keyed: Key::Singleton,
        spawner: Spawned::Anyone,
        depends: Vec::new(),
        spawns: Vec::new(),
        handlers: vec![Handled::Kind {
            kind: KindId::of::<AddReq>(),
            answers: Answers::Kind { id: KindId::of::<AddResp>() },
        }],
        state: SchemaNodes::of(&CounterStateV1::SHAPE),
    };

    let plan = SplicePlan {
        actors: vec![SplicedActor {
            declared: made,
            state_size: 8,
            state_align: 8,
            begin: Some(0),
            turn: Some(1),
            end: Some(6),
            encode_state: Some(2),
            decode_state: Some(3),
            drop_state: Some(4),
            upgrade: Some(5),
            take_over: None,
        }],
        passive_data: vec![log_msg.to_vec()],
        types,
        functions: vec![
            SplicedFunction {
                added_type_index: 0,
                body: f_begin,
                debug_name: Some(String::from("Counter::begin")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 1,
                body: f_turn,
                debug_name: Some(String::from("Counter::on_add")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 2,
                body: f_encode,
                debug_name: Some(String::from("Counter::encode_state")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 3,
                body: f_decode,
                debug_name: Some(String::from("Counter::decode_state")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 4,
                body: f_drop,
                debug_name: Some(String::from("Counter::drop_state")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 5,
                body: f_upgrade,
                debug_name: Some(String::from("Counter::upgrade")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 6,
                body: f_end,
                debug_name: Some(String::from("Counter::end")),
                in_table: true,
            },
        ],
        emit_names,
    };

    template.splice(&plan).expect("splice v1/v2 counter wasm")
}

/// Builds a schema-evolved v3 counter actor (`{ total: u64, bonus: u64 }`) under the SAME kind name
/// `"test.quine1b.counter_state"`. Its `take_over` callback migrates `total` by name via `quine_rt_old_field` and
/// initializes the new `bonus` field to `50`.
fn build_counter_v3_evolved() -> Vec<u8> {
    let template = RuntimeTemplate::parse(QUINE_RUNTIME_WASM).expect("parse embedded QUINE_RUNTIME_WASM");
    let rt = *template.exports();
    let field_name = b"total";
    let field_name_len = u32::try_from(field_name.len()).expect("field name len");
    let field_name_seg = template.first_user_data_index();

    let types = vec![
        // 0: begin(ctx, cfg_ptr, cfg_len) -> state_ptr
        (vec![ValType::I32, ValType::I32, ValType::I32], vec![ValType::I32]),
        // 1: turn(ctx, state_ptr, item_tag, kind_id, payload_ptr, payload_len) -> status
        (vec![ValType::I32, ValType::I32, ValType::I32, ValType::I64, ValType::I32, ValType::I32], vec![ValType::I32]),
        // 2: take_over() -> state_ptr
        (vec![], vec![ValType::I32]),
        // 3: end(ctx, state_ptr, why_tag) -> status
        (vec![ValType::I32, ValType::I32, ValType::I32], vec![ValType::I32]),
    ];

    let f_begin = build_begin_v3(rt);
    let f_turn = build_turn_v3(rt);
    let f_take_over = build_take_over_v3(rt, field_name_seg, field_name_len);

    let v3_name = KindName::new("test.quine1b.counter_state");
    let v3_schema = SchemaNodes::of(&CounterStateV3Layout::SHAPE);
    let v3_id = KindId::from_description(&v3_name, &v3_schema);
    let made = Made {
        name: v3_name,
        id: v3_id,
        config: KindId::of::<CounterCfg>(),
        keyed: Key::Singleton,
        spawner: Spawned::Anyone,
        depends: Vec::new(),
        spawns: Vec::new(),
        handlers: vec![Handled::Kind {
            kind: KindId::of::<AddReq>(),
            answers: Answers::Kind { id: KindId::of::<AddResp>() },
        }],
        state: v3_schema,
    };

    let plan = SplicePlan {
        actors: vec![SplicedActor {
            declared: made,
            state_size: 16,
            state_align: 8,
            begin: Some(0),
            turn: Some(1),
            end: Some(3),
            encode_state: None,
            decode_state: None,
            drop_state: None,
            upgrade: None,
            take_over: Some(2),
        }],
        passive_data: vec![field_name.to_vec()],
        types,
        functions: vec![
            SplicedFunction {
                added_type_index: 0,
                body: f_begin,
                debug_name: Some(String::from("CounterV3::begin")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 1,
                body: f_turn,
                debug_name: Some(String::from("CounterV3::on_add")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 2,
                body: f_take_over,
                debug_name: Some(String::from("CounterV3::take_over")),
                in_table: true,
            },
            SplicedFunction {
                added_type_index: 3,
                body: build_end_ok(rt),
                debug_name: Some(String::from("CounterV3::end")),
                in_table: true,
            },
        ],
        emit_names: true,
    };

    template.splice(&plan).expect("splice v3 evolved counter wasm")
}

fn build_begin_v3(rt: RuntimeExports) -> Function {
    let mut f = Function::new([(1, ValType::I32)]);
    f.instruction(&Ins::I32Const(16));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.alloc));
    f.instruction(&Ins::LocalSet(3));
    f.instruction(&Ins::LocalGet(3));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I64Load(MemArg { offset: 0, align: 0, memory_index: 0 }));
    f.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));
    f.instruction(&Ins::LocalGet(3));
    f.instruction(&Ins::I64Const(50));
    f.instruction(&Ins::I64Store(MemArg { offset: 8, align: 3, memory_index: 0 }));
    f.instruction(&Ins::LocalGet(3));
    f.instruction(&Ins::End);
    f
}

fn build_turn_v3(rt: RuntimeExports) -> Function {
    let mut f = Function::new([(2, ValType::I64)]);
    f.instruction(&Ins::LocalGet(4));
    f.instruction(&Ins::I64Load(MemArg { offset: 0, align: 0, memory_index: 0 }));
    f.instruction(&Ins::LocalTee(6));
    f.instruction(&Ins::I64Const(-1));
    f.instruction(&Ins::I64Eq);
    f.instruction(&Ins::If(BlockType::Empty));
    let bad_kind_bits = u64::from_le_bytes(KindId::of::<BadDelta>().plain_bytes());
    f.instruction(&Ins::I64Const(bad_kind_bits.cast_signed()));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::Call(rt.set_fault));
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::Return);
    f.instruction(&Ins::End);

    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I64Load(MemArg { offset: 0, align: 3, memory_index: 0 }));
    f.instruction(&Ins::LocalGet(6));
    f.instruction(&Ins::I64Add);
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I64Load(MemArg { offset: 8, align: 3, memory_index: 0 }));
    f.instruction(&Ins::I64Add);
    f.instruction(&Ins::LocalSet(7));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::LocalGet(7));
    f.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));
    let reply_kind_bits = u64::from_le_bytes(KindId::of::<AddResp>().plain_bytes());
    f.instruction(&Ins::I64Const(reply_kind_bits.cast_signed()));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.reply_raw));
    f.instruction(&Ins::Drop);
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::End);
    f
}

fn build_take_over_v3(rt: RuntimeExports, field_name_seg: u32, field_name_len: u32) -> Function {
    let mut f = Function::new([(3, ValType::I32)]);
    f.instruction(&Ins::I32Const(16));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.alloc));
    f.instruction(&Ins::LocalSet(0));
    f.instruction(&Ins::I32Const(field_name_len.cast_signed()));
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::Call(rt.alloc));
    f.instruction(&Ins::LocalSet(1));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::I32Const(field_name_len.cast_signed()));
    f.instruction(&Ins::MemoryInit { mem: 0, data_index: field_name_seg });
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I32Const(field_name_len.cast_signed()));
    f.instruction(&Ins::LocalGet(0));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.old_field));
    f.instruction(&Ins::LocalSet(2));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I32Const(field_name_len.cast_signed()));
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::Call(rt.dealloc));
    f.instruction(&Ins::LocalGet(2));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::I32Ne);
    f.instruction(&Ins::If(BlockType::Empty));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::Return);
    f.instruction(&Ins::End);
    f.instruction(&Ins::LocalGet(0));
    f.instruction(&Ins::I64Const(50));
    f.instruction(&Ins::I64Store(MemArg { offset: 8, align: 3, memory_index: 0 }));
    f.instruction(&Ins::LocalGet(0));
    f.instruction(&Ins::End);
    f
}

fn build_begin_v1(rt: RuntimeExports) -> Function {
    let mut f = Function::new([(1, ValType::I32)]);
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.alloc));
    f.instruction(&Ins::LocalTee(3));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I64Load(MemArg { offset: 0, align: 0, memory_index: 0 }));
    f.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));
    f.instruction(&Ins::LocalGet(3));
    f.instruction(&Ins::End);
    f
}

fn build_turn_v1(rt: RuntimeExports, log_seg_idx: u32, log_len: u32, extra_bonus: i64) -> Function {
    // local 6: delta (i64), local 7: new_total (i64), local 8: log_buf (i32)
    let mut f = Function::new([(2, ValType::I64), (1, ValType::I32)]);
    f.instruction(&Ins::LocalGet(4));
    f.instruction(&Ins::I64Load(MemArg { offset: 0, align: 0, memory_index: 0 }));
    f.instruction(&Ins::LocalTee(6));
    // When delta == u64::MAX, record a BadDelta fault and fail the turn (exercises `set_fault` path).
    f.instruction(&Ins::I64Const(-1));
    f.instruction(&Ins::I64Eq);
    f.instruction(&Ins::If(BlockType::Empty));
    let bad_kind_bits = u64::from_le_bytes(KindId::of::<BadDelta>().plain_bytes());
    f.instruction(&Ins::I64Const(bad_kind_bits.cast_signed()));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::Call(rt.set_fault));
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::Return);
    f.instruction(&Ins::End);

    // Exercise `now()` (must not trap) and Rust float semantics:
    // `f32::round(2.5) == 3.0` (ties away from zero) + `f32::min(NaN, 1.0) == 1.0` (prefers non-NaN) = 4.
    f.instruction(&Ins::Call(rt.now));
    f.instruction(&Ins::Drop);
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I64Load(MemArg { offset: 0, align: 3, memory_index: 0 }));
    f.instruction(&Ins::LocalGet(6));
    f.instruction(&Ins::I64Add);
    f.instruction(&Ins::F32Const(2.5f32.into()));
    f.instruction(&Ins::Call(rt.f32_round));
    f.instruction(&Ins::I64TruncF32U);
    f.instruction(&Ins::I64Add);
    f.instruction(&Ins::F32Const(f32::NAN.into()));
    f.instruction(&Ins::F32Const(1.0f32.into()));
    f.instruction(&Ins::Call(rt.f32_min));
    f.instruction(&Ins::I64TruncF32U);
    f.instruction(&Ins::I64Add);
    f.instruction(&Ins::I64Const(extra_bonus));
    f.instruction(&Ins::I64Add);
    f.instruction(&Ins::LocalSet(7));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::LocalGet(7));
    f.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));

    f.instruction(&Ins::I32Const(log_len.cast_signed()));
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::Call(rt.alloc));
    f.instruction(&Ins::LocalSet(8));
    f.instruction(&Ins::LocalGet(8));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::I32Const(log_len.cast_signed()));
    f.instruction(&Ins::MemoryInit { mem: 0, data_index: log_seg_idx });
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::LocalGet(8));
    f.instruction(&Ins::I32Const(log_len.cast_signed()));
    f.instruction(&Ins::Call(rt.log));
    f.instruction(&Ins::LocalGet(8));
    f.instruction(&Ins::I32Const(log_len.cast_signed()));
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::Call(rt.dealloc));

    let reply_kind_bits = u64::from_le_bytes(KindId::of::<AddResp>().plain_bytes());
    f.instruction(&Ins::I64Const(reply_kind_bits.cast_signed()));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.reply_raw));
    f.instruction(&Ins::Drop);
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::End);
    f
}

fn build_encode_8(rt: RuntimeExports) -> Function {
    let mut f = Function::new([]);
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::LocalGet(0));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.writer_write_bytes));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::End);
    f
}

fn build_decode_8(rt: RuntimeExports) -> Function {
    let mut f = Function::new([(1, ValType::I32)]);
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.alloc));
    f.instruction(&Ins::LocalSet(1));
    f.instruction(&Ins::LocalGet(0));
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::I32Const(8));
    f.instruction(&Ins::Call(rt.reader_read_bytes));
    f.instruction(&Ins::If(BlockType::Empty));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::Return);
    f.instruction(&Ins::End);
    f.instruction(&Ins::LocalGet(1));
    f.instruction(&Ins::End);
    f
}

fn build_drop_sized(rt: RuntimeExports, size: i32, align: i32) -> Function {
    let mut f = Function::new([]);
    f.instruction(&Ins::LocalGet(0));
    f.instruction(&Ins::I32Const(size));
    f.instruction(&Ins::I32Const(align));
    f.instruction(&Ins::Call(rt.dealloc));
    f.instruction(&Ins::End);
    f
}

fn build_upgrade_now() -> Function {
    let mut f = Function::new([]);
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::End);
    f
}

fn build_end_ok(rt: RuntimeExports) -> Function {
    let mut f = Function::new([]);
    f.instruction(&Ins::I32Const(1));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::Call(rt.log));
    f.instruction(&Ins::I32Const(0));
    f.instruction(&Ins::End);
    f
}

fn has_custom_section(wasm: &[u8], target: &str) -> bool {
    for payload in Parser::new(0).parse_all(wasm) {
        if let Payload::CustomSection(reader) = payload.expect("parse spliced wasm")
            && reader.name() == target
        {
            return true;
        }
    }
    false
}

#[test]
fn spliced_actor_runs_same_schema_and_schema_changing_hot_upgrades_and_faults_cleanly() {
    let wasm_v1 = build_counter_v1_v2(0, true);
    let wasm_v2_release = build_counter_v1_v2(100, false);
    let wasm_v3_evolved = build_counter_v3_evolved();

    validate_wasm(&wasm_v1).expect("v1 valid wasm");
    validate_wasm(&wasm_v2_release).expect("v2 valid wasm");
    validate_wasm(&wasm_v3_evolved).expect("v3 valid wasm");

    // Verify `emit_names` gates the WASM `"name"` custom section while `"aethereal.declared"` is always present.
    assert!(has_custom_section(&wasm_v1, section::NAME));
    assert!(has_custom_section(&wasm_v1, "name"));
    assert!(has_custom_section(&wasm_v2_release, section::NAME));
    assert!(!has_custom_section(&wasm_v2_release, "name"));

    let runtime = Arc::new(Runtime::default());
    let mut engine = Engine::new(NonZeroUsize::new(4).expect("non-zero"), 1 << 20, 1 << 20, 1 << 22, 16)
        .with_guests(runtime)
        .ready();
    let publisher = engine.publisher().expect("publisher");
    let _ = engine.add_root::<DriverActor>(&(), DriverCfg { publisher }).expect("add driver root");
    let mut harness = Harness::bare(engine).expect("bare harness");
    let driver = harness.root::<DriverActor>();

    let blob_v1 = harness.put(wasm_v1).expect("put v1");
    let pub_v1 = harness.ask(driver, &PublishCmd { wasm: blob_v1 }).expect("publish v1");
    assert!(matches!(harness.answer(pub_v1).expect("pub v1"), Answered::Yes(OkReply)));

    let sp = harness.ask(driver, &SpawnCmd { initial: 10 }).expect("spawn");
    assert!(matches!(harness.answer(sp).expect("spawn"), Answered::Yes(OkReply)));

    // v1 add: 10 + 5 + round(2.5)=3 + min(NaN, 1.0)=1 = 19.
    harness.tell(driver, &AddReq { delta: 5 }).expect("tell +5");
    harness.settle();
    // v1 add: 19 + 20 + 4 = 43.
    harness.tell(driver, &AddReq { delta: 20 }).expect("tell +20");
    harness.settle();

    // 1. Live same-schema hot-upgrade v1 -> v2 (exercises custom encode_state, decode_state, drop_state, upgrade):
    //    preserved state 43 + 2 + 4 + extra_bonus(100) = 149.
    let blob_v2 = harness.put(wasm_v2_release).expect("put v2");
    let pub_v2 = harness.ask(driver, &PublishCmd { wasm: blob_v2 }).expect("publish v2");
    assert!(matches!(harness.answer(pub_v2).expect("pub v2"), Answered::Yes(OkReply)));
    harness.settle();

    harness.tell(driver, &AddReq { delta: 2 }).expect("tell +2 on v2");
    harness.settle();

    // 2. Live schema-changing hot-upgrade v2 { total: u64 } -> v3 { total: u64, bonus: u64 }:
    //    v3 `take_over` reads `total = 149` by name via `quine_rt_old_field` and initializes `bonus = 50`.
    //    Next add: 149 + 1 + 50 = 200.
    let blob_v3 = harness.put(wasm_v3_evolved).expect("put v3");
    let pub_v3 = harness.ask(driver, &PublishCmd { wasm: blob_v3 }).expect("publish v3");
    assert!(matches!(harness.answer(pub_v3).expect("pub v3"), Answered::Yes(OkReply)));
    harness.settle();

    harness.tell(driver, &AddReq { delta: 1 }).expect("tell +1 on v3");
    harness.settle();

    // 3. Trigger `set_fault` (delta == u64::MAX) on v3, faulting the actor and running its `end` hook cleanly.
    harness.tell(driver, &AddReq { delta: u64::MAX }).expect("tell fault");
    harness.settle();

    let state = harness.state(driver).expect("driver state");
    assert_eq!(state.replies, vec![19, 43, 149, 200]);
    assert_eq!(state.unanswered, 1);
}
