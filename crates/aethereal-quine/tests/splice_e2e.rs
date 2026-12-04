//! End-to-end verification for PR 1B:
//! 1. `RuntimeTemplate::parse(QUINE_RUNTIME_WASM)` + zero-linker section splicing of a stateful Quine actor using
//!    `aethereal-actor::guest::Type::dynamic`, passive `Data` / `memory.init`, `quine_rt_f32_round`, `reply_raw`,
//!    `log`, and `aethereal.declared` + WASM `"name"` section, executed live inside the real Wasmtime `Engine` +
//!    `Harness` (ADR-0066).
//! 2. `KindCatalog` transitive actor registration (`Files`), exact `type_name` `resolve_use`, ambiguity rejection,
//!    `RustType` precision, and `validate()` completeness checks.

use aethereal_actor::section::{self, Answers, Handled, Key, Made, Spawned};
use aethereal_actor::{
    ActorRef, Answered, Anywhere, Beginning, Bytes, Fault, Given, Handle, ProtocolRef, Publisher, Turn, actor, protocol,
};
use aethereal_data::{Bound, FilePath, KindId, KindName, Plain, RustType, Schema, SchemaNodes, Str, TypeName};
use aethereal_files::Files;
use aethereal_quine::{
    KindCatalog, QUINE_RUNTIME_WASM, ResolveError, RuntimeExports, RuntimeTemplate, SplicePlan, SplicedActor,
    SplicedFunction, validate_wasm,
};
use wasm_encoder::{Function, Instruction as Ins, MemArg, ValType};
use wasmparser::{Parser, Payload};

// -----------------------------------------------------------------------------
// 1. KindCatalog completeness, transitive actor registration, and `use` lookup
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.weird_wire_name")]
struct OddlyNamed {
    path: FilePath,
    note: Str,
}

mod alpha {
    use aethereal_data::Plain;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1b.alpha_item")]
    pub struct DuplicateName {
        pub a: u32,
    }
}

mod beta {
    use aethereal_data::Plain;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine1b.beta_item")]
    pub struct DuplicateName {
        pub b: u64,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.proto_req")]
struct ProtoReq {
    v: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.proto_resp")]
struct ProtoResp {
    v: u32,
}

#[protocol(ProtoReq(answers = ProtoResp))]
struct SampleProtocol;

#[derive(Bound)]
#[kind(name = "test.quine1b.ref_holder_cfg")]
struct RefHolderCfg;

#[derive(Bound)]
#[kind(name = "test.quine1b.ref_holder")]
struct RefHolder {
    files: Option<ActorRef<Files>>,
    proto: Option<ProtocolRef<SampleProtocol>>,
}

#[actor(parent = Anywhere)]
impl RefHolder {
    fn begin(_: RefHolderCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { files: None, proto: None })
    }
}

#[test]
fn catalog_register_actor_files_transitively_pulls_all_kinds_and_validates() {
    let mut catalog = KindCatalog::new();
    catalog.register_actor::<Files>();
    catalog.register_protocol::<SampleProtocol>();
    catalog.register_actor::<RefHolder>();

    // Every config, message, answer, stage, and context kind touched by `Files` must resolve with zero unknown IDs.
    assert_eq!(catalog.validate(), Ok(()));
    assert!(catalog.kind_count() > 5, "expected Files to transitively register its config and messages");

    // Look up `Files` by id, wire name, and exact Rust TypeName.
    let files_actor = catalog.actor_by_id(KindId::of::<Files>()).expect("Files actor registered");
    assert_eq!(files_actor.id, KindId::of::<Files>());
    assert!(catalog.actor_by_type(TypeName::of::<Files>()).is_some());
    assert!(catalog.get_by_id(files_actor.config).is_some());

    // Look up a message handled by `Files` via real Rust `use` path (`aethereal_files::ReadFile`).
    let read_file = catalog
        .resolve_use(&["aethereal_files", "ReadFile"])
        .expect("ReadFile must resolve by (crate, type) without snake_case guessing");
    assert_eq!(read_file.id, KindId::of::<aethereal_files::ReadFile>());

    // Verify `RefHolder` preserves exact `ActorRef<Files>` and `ProtocolRef<SampleProtocol>` targets in `RustType`.
    let holder = catalog.get_by_id(KindId::of::<RefHolder>()).expect("RefHolder kind");
    let RustType::Struct { fields, .. } = holder.rust_type else {
        panic!("expected Struct RustType for RefHolder");
    };
    let RustType::Option(files_inner) = *fields[0].rust_type else {
        panic!("expected Option<ActorRef<Files>>");
    };
    assert_eq!(
        *files_inner,
        RustType::Named { type_name: TypeName::of::<ActorRef<Files>>(), target: Some(TypeName::of::<Files>()) }
    );
    let RustType::Option(proto_inner) = *fields[1].rust_type else {
        panic!("expected Option<ProtocolRef<SampleProtocol>>");
    };
    assert_eq!(
        *proto_inner,
        RustType::Named {
            type_name: TypeName::of::<ProtocolRef<SampleProtocol>>(),
            target: Some(TypeName::of::<SampleProtocol>()),
        }
    );
}

#[test]
fn catalog_resolve_use_handles_non_snake_names_and_rejects_ambiguity() {
    let mut catalog = KindCatalog::new();
    catalog.register_kind::<OddlyNamed>();
    catalog.register_kind::<alpha::DuplicateName>();
    catalog.register_kind::<beta::DuplicateName>();

    // Non-snake-case wire name (`test.quine1b.weird_wire_name`) resolves cleanly by crate + type name.
    let odd = catalog.resolve_use(&["splice_e2e", "OddlyNamed"]).expect("OddlyNamed resolves");
    assert_eq!(odd.id, KindId::of::<OddlyNamed>());
    assert_eq!(odd.name, KindName::new("test.quine1b.weird_wire_name"));

    // Field `RustType` metadata distinguishes `FilePath` from `Str` even though both share `Shape::String`.
    let RustType::Struct { fields, .. } = odd.rust_type else {
        panic!("expected Struct RustType");
    };
    assert_ne!(*fields[0].rust_type, *fields[1].rust_type);
    assert_eq!(*fields[0].rust_type, RustType::FilePath);
    assert_eq!(*fields[1].rust_type, RustType::Str);

    // Two distinct kinds sharing `DuplicateName` in the same crate MUST be rejected as ambiguous.
    let err = catalog.resolve_use(&["splice_e2e", "DuplicateName"]).expect_err("duplicate must fail");
    assert!(matches!(err, ResolveError::Ambiguous { candidates, .. } if candidates.len() == 2));

    // Module-qualified paths disambiguate cleanly.
    let a = catalog.resolve_use(&["splice_e2e", "alpha", "DuplicateName"]).expect("alpha::DuplicateName");
    let b = catalog.resolve_use(&["splice_e2e", "beta", "DuplicateName"]).expect("beta::DuplicateName");
    assert_eq!(a.id, KindId::of::<alpha::DuplicateName>());
    assert_eq!(b.id, KindId::of::<beta::DuplicateName>());
}

// -----------------------------------------------------------------------------
// 2. End-to-end runtime splicing inside the real Wasmtime Engine + Harness
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.counter_cfg")]
struct CounterCfg {
    initial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.counter_state")]
struct CounterState {
    total: u64,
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

#[protocol(AddReq(answers = AddResp))]
struct CounterProto;

#[cfg(not(target_arch = "wasm32"))]
mod engine_e2e {
    use super::*;
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::Harness;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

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
    }

    #[actor(spawns(CounterProto))]
    impl DriverActor {
        fn begin(cfg: DriverCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let publisher = turn.take(cfg.publisher)?;
            Ok(Self { publisher, counter: None, replies: Vec::new() })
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
            if let Answered::Yes(resp) = ans {
                self.replies.push(resp.total);
            }
            Ok(())
        }
    }

    /// Builds a hand-assembled `SplicePlan` for a stateful counter actor using the real `aethereal-quine-runtime`
    /// dynamic guest ABI:
    /// - `begin(ctx, cfg_ptr, cfg_len) -> state_ptr`: allocates 8-byte state, initializes `total = cfg.initial`.
    /// - `turn(ctx, state_ptr, item_tag, kind_id, payload_ptr, payload_len) -> 0`:
    ///   adds `req.delta + roundf(2.5) as u64 + extra_bonus` (testing `libm::roundf` ties-away-from-zero = 3), logs a
    ///   passive-data string via `memory.init` + `quine_rt_log`, and replies `AddResp { total }` via
    ///   `quine_rt_reply_raw`.
    fn build_counter_wasm(extra_bonus: i64) -> Vec<u8> {
        let template = RuntimeTemplate::parse(QUINE_RUNTIME_WASM).expect("parse embedded QUINE_RUNTIME_WASM");
        let rt = *template.exports();
        let log_msg = b"quine1b.counter.add";
        let log_len = u32::try_from(log_msg.len()).expect("log len");
        let log_seg_idx = template.first_user_data_index();

        // Type 0: begin(ctx: i32, cfg_ptr: i32, cfg_len: i32) -> i32
        // Type 1: turn(ctx: i32, state_ptr: i32, item_tag: i32, kind_id: i64, payload_ptr: i32, payload_len: i32) -> i32
        let types = vec![
            (vec![ValType::I32, ValType::I32, ValType::I32], vec![ValType::I32]),
            (
                vec![ValType::I32, ValType::I32, ValType::I32, ValType::I64, ValType::I32, ValType::I32],
                vec![ValType::I32],
            ),
        ];

        // fn 0: Counter::begin
        // local 3: state_ptr (i32)
        let mut f_begin = Function::new([(1, ValType::I32)]);
        f_begin.instruction(&Ins::I32Const(8));
        f_begin.instruction(&Ins::I32Const(8));
        f_begin.instruction(&Ins::Call(rt.alloc));
        f_begin.instruction(&Ins::LocalTee(3));
        // state.total = *(u64 *)cfg_ptr
        f_begin.instruction(&Ins::LocalGet(1));
        f_begin.instruction(&Ins::I64Load(MemArg { offset: 0, align: 0, memory_index: 0 }));
        f_begin.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));
        f_begin.instruction(&Ins::LocalGet(3));
        f_begin.instruction(&Ins::End);

        // fn 1: Counter::on_add
        let f_turn = build_turn_fn(rt, log_seg_idx, log_len, extra_bonus);

        let made = Made {
            name: KindName::new("test.quine1b.counter_state"),
            id: KindId::of::<CounterState>(),
            config: KindId::of::<CounterCfg>(),
            keyed: Key::Singleton,
            spawner: Spawned::Anyone,
            depends: Vec::new(),
            spawns: Vec::new(),
            handlers: vec![Handled::Kind {
                kind: KindId::of::<AddReq>(),
                answers: Answers::Kind { id: KindId::of::<AddResp>() },
            }],
            state: SchemaNodes::of(&CounterState::SHAPE),
        };

        let plan = SplicePlan {
            declared: vec![made],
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
            ],
            actors: vec![SplicedActor {
                state_size: 8,
                state_align: 8,
                begin: Some(0),
                turn: Some(1),
                end: None,
                encode_state: None,
                decode_state: None,
                drop_state: None,
                upgrade: None,
            }],
        };

        template.splice(&plan).expect("splice counter wasm")
    }

    fn build_turn_fn(rt: RuntimeExports, log_seg_idx: u32, log_len: u32, extra_bonus: i64) -> Function {
        // local 6: new_total (i64), local 7: log_buf (i32)
        let mut f_turn = Function::new([(1, ValType::I64), (1, ValType::I32)]);
        // new_total = state.total + req.delta + (quine_rt_f32_round(2.5) as u64) + extra_bonus
        f_turn.instruction(&Ins::LocalGet(1));
        f_turn.instruction(&Ins::I64Load(MemArg { offset: 0, align: 3, memory_index: 0 }));
        f_turn.instruction(&Ins::LocalGet(4));
        f_turn.instruction(&Ins::I64Load(MemArg { offset: 0, align: 0, memory_index: 0 }));
        f_turn.instruction(&Ins::I64Add);
        f_turn.instruction(&Ins::F32Const(2.5f32.into()));
        f_turn.instruction(&Ins::Call(rt.f32_round));
        f_turn.instruction(&Ins::I64TruncF32U);
        f_turn.instruction(&Ins::I64Add);
        f_turn.instruction(&Ins::I64Const(extra_bonus));
        f_turn.instruction(&Ins::I64Add);
        f_turn.instruction(&Ins::LocalSet(6));
        // state.total = new_total
        f_turn.instruction(&Ins::LocalGet(1));
        f_turn.instruction(&Ins::LocalGet(6));
        f_turn.instruction(&Ins::I64Store(MemArg { offset: 0, align: 3, memory_index: 0 }));
        // Copy passive data string into heap buffer and log via `quine_rt_log(Info=1, ptr, len)`
        f_turn.instruction(&Ins::I32Const(log_len.cast_signed()));
        f_turn.instruction(&Ins::I32Const(1));
        f_turn.instruction(&Ins::Call(rt.alloc));
        f_turn.instruction(&Ins::LocalSet(7));
        f_turn.instruction(&Ins::LocalGet(7));
        f_turn.instruction(&Ins::I32Const(0));
        f_turn.instruction(&Ins::I32Const(log_len.cast_signed()));
        f_turn.instruction(&Ins::MemoryInit { mem: 0, data_index: log_seg_idx });
        f_turn.instruction(&Ins::I32Const(1));
        f_turn.instruction(&Ins::LocalGet(7));
        f_turn.instruction(&Ins::I32Const(log_len.cast_signed()));
        f_turn.instruction(&Ins::Call(rt.log));
        f_turn.instruction(&Ins::LocalGet(7));
        f_turn.instruction(&Ins::I32Const(log_len.cast_signed()));
        f_turn.instruction(&Ins::I32Const(1));
        f_turn.instruction(&Ins::Call(rt.dealloc));
        // Reply AddResp { total: new_total } (conveniently already stored at state_ptr as 8 LE bytes)
        let reply_kind_bits = u64::from_le_bytes(KindId::of::<AddResp>().plain_bytes());
        f_turn.instruction(&Ins::I64Const(reply_kind_bits.cast_signed()));
        f_turn.instruction(&Ins::LocalGet(1));
        f_turn.instruction(&Ins::I32Const(8));
        f_turn.instruction(&Ins::Call(rt.reply_raw));
        f_turn.instruction(&Ins::Drop);
        // Return 0 (Ok)
        f_turn.instruction(&Ins::I32Const(0));
        f_turn.instruction(&Ins::End);
        f_turn
    }

    #[test]
    fn spliced_dynamic_actor_validates_runs_and_hot_upgrades_in_wasmtime_engine() {
        let wasm_v1 = build_counter_wasm(0);
        let wasm_v2 = build_counter_wasm(100);
        validate_wasm(&wasm_v1).expect("spliced wasm v1 must pass wasmparser::Validator");
        validate_wasm(&wasm_v2).expect("spliced wasm v2 must pass wasmparser::Validator");

        // Verify both `aethereal.declared` and WASM `name` custom sections were emitted.
        let mut saw_declared = false;
        let mut saw_name = false;
        for payload in Parser::new(0).parse_all(&wasm_v1) {
            if let Payload::CustomSection(reader) = payload.expect("parse spliced") {
                if reader.name() == section::NAME {
                    saw_declared = true;
                } else if reader.name() == "name" {
                    saw_name = true;
                }
            }
        }
        assert!(saw_declared, "missing aethereal.declared custom section");
        assert!(saw_name, "missing WASM name custom section");

        // Publish v1, spawn, and interact with the spliced actor inside the real Engine + Wasmtime Runtime.
        let runtime = Arc::new(Runtime::default());
        let mut engine = Engine::new(NonZeroUsize::new(4).expect("non-zero"), 1 << 20, 1 << 20, 1 << 22, 16)
            .with_guests(runtime)
            .ready();
        let publisher = engine.publisher().expect("publisher");
        let _ = engine.add_root::<DriverActor>(&(), DriverCfg { publisher }).expect("add driver root");
        let mut harness = Harness::bare(engine).expect("bare harness");
        let driver = harness.root::<DriverActor>();

        let blob_v1 = harness.put(wasm_v1).expect("put spliced wasm v1");
        let pub_ask = harness.ask(driver, &PublishCmd { wasm: blob_v1 }).expect("ask publish v1");
        assert!(matches!(harness.answer(pub_ask).expect("pub v1"), Answered::Yes(OkReply)));

        let sp_ask = harness.ask(driver, &SpawnCmd { initial: 10 }).expect("ask spawn");
        assert!(matches!(harness.answer(sp_ask).expect("spawn answer"), Answered::Yes(OkReply)));

        // First add on v1: 10 + 5 + roundf(2.5)=3 = 18.
        harness.tell(driver, &AddReq { delta: 5 }).expect("tell +5");
        harness.settle();
        // Second add on v1: 18 + 20 + roundf(2.5)=3 = 41.
        harness.tell(driver, &AddReq { delta: 20 }).expect("tell +20");
        harness.settle();

        // Live hot-upgrade onto v2 (aethereal_upgrade -> aethereal_take_out -> aethereal_take_over):
        // preserved state 41 + 2 + roundf(2.5)=3 + extra_bonus=100 = 146.
        let blob_v2 = harness.put(wasm_v2).expect("put spliced wasm v2");
        let pub_v2 = harness.ask(driver, &PublishCmd { wasm: blob_v2 }).expect("ask publish v2");
        assert!(matches!(harness.answer(pub_v2).expect("pub v2"), Answered::Yes(OkReply)));
        harness.settle();

        harness.tell(driver, &AddReq { delta: 2 }).expect("tell +2 on v2");
        harness.settle();

        let state = harness.state(driver).expect("driver state");
        assert_eq!(state.replies, vec![18, 41, 146]);
    }
}
