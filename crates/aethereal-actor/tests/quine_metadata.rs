//! Tests for ADR-0066 PR 1A metadata (`ActorDescription`, `ProtocolDescription`, framework `RUST_TYPE`) and the
//! dynamic guest actor seam (`DynamicActor`, `DynamicBeginning`, `DynamicTurn`, `DynamicEnding`, `guest::Type::dynamic`).

use aethereal_actor::{
    ActorDescription, ActorRef, Answered, Anywhere, Beginning, Bytes, Ended, ErasedActorRef, Fault, Given, Handle,
    Held, JobId, ProtocolDescription, ProtocolRef, Resource, Subscribers, Turn, Utf8, actor, protocol,
};
use aethereal_data::{Bound, FilePath, KindDescription, KindId, Plain, RustType, Schema, Str, TypeName};

struct DummyRes;
impl Resource for DummyRes {}

#[derive(Bound)]
#[kind(name = "test.quine1a.cfg")]
struct SampleCfg {
    path: FilePath,
    given: Option<Given<DummyRes>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1a.ping")]
struct Ping {
    n: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1a.pong")]
struct Pong {
    n: u64,
    note: Str,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1a.bump")]
struct Bump;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1a.ctx")]
struct AskCtx {
    tag: u32,
}

#[protocol(Ping(answers = Pong), Bump)]
struct SampleProto;

#[derive(Bound)]
#[kind(name = "test.quine1a.sample_actor")]
struct SampleActor {
    self_ref: Option<ActorRef<Self>>,
    proto: Option<ProtocolRef<SampleProto>>,
    erased: Option<ErasedActorRef>,
    blob: Option<Bytes>,
    text: Option<Utf8>,
    handle: Option<Handle<DummyRes>>,
    held: Option<Held<Pong>>,
    job: Option<JobId>,
    subs: Subscribers<SampleProto>,
}

#[actor(parent = Anywhere, key = u64)]
impl SampleActor {
    fn begin(_: SampleCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            self_ref: None,
            proto: None,
            erased: None,
            blob: None,
            text: None,
            handle: None,
            held: None,
            job: None,
            subs: Subscribers::new(),
        })
    }

    #[request]
    fn on_ping(&mut self, ping: Ping) -> Result<Pong, Fault> {
        Ok(Pong { n: ping.n, note: Str::empty() })
    }

    #[tell]
    fn on_bump(&mut self, _: Bump, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    fn on_pong(&mut self, _: (Answered<Pong>, AskCtx)) -> Result<(), Fault> {
        Ok(())
    }

    #[ended]
    fn on_ended(&mut self, _: Ended) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
fn actor_description_transitively_exposes_config_handlers_and_answers() {
    let desc = ActorDescription::of::<SampleActor>();
    assert_eq!(desc.declared.id(), KindId::of::<SampleActor>());
    assert_eq!(desc.actor, KindDescription::of::<SampleActor>());
    assert_eq!(desc.config, KindDescription::of::<SampleCfg>());
    assert_eq!(desc.key, TypeName::of::<u64>());
    assert_eq!(desc.handlers.len(), 4);

    // 1. #[request] Ping -> Pong
    assert_eq!(desc.handlers[0].mail, Some(KindDescription::of::<Ping>()));
    assert_eq!(desc.handlers[0].answer, Some(KindDescription::of::<Pong>()));
    // 2. #[tell] Bump -> None
    assert_eq!(desc.handlers[1].mail, Some(KindDescription::of::<Bump>()));
    assert_eq!(desc.handlers[1].answer, None);
    // 3. #[answer] (Answered<Pong>, AskCtx)
    assert_eq!(desc.handlers[2].mail, Some(KindDescription::of::<Pong>()));
    assert_eq!(desc.handlers[2].answer, Some(KindDescription::of::<AskCtx>()));
    // 4. #[ended]
    assert_eq!(desc.handlers[3].mail, None);
    assert_eq!(desc.handlers[3].answer, None);
}

#[test]
fn protocol_description_exposes_kinds_and_answers() {
    let desc = ProtocolDescription::of::<SampleProto>();
    assert!(desc.type_name.as_str().ends_with("SampleProto"));
    assert_eq!(desc.handlers.len(), 2);
    assert_eq!(desc.handlers[0].mail, Some(KindDescription::of::<Ping>()));
    assert_eq!(desc.handlers[0].answer, Some(KindDescription::of::<Pong>()));
    assert_eq!(desc.handlers[1].mail, Some(KindDescription::of::<Bump>()));
    assert_eq!(desc.handlers[1].answer, None);
}

#[test]
fn framework_wrappers_preserve_exact_rust_types_and_targets() {
    let RustType::Struct { fields, .. } = SampleActor::RUST_TYPE else {
        panic!("expected SampleActor struct RustType");
    };
    let RustType::Option(inner) = *fields[0].rust_type else {
        panic!("expected Option<ActorRef<SampleActor>>");
    };
    assert_eq!(
        *inner,
        RustType::Named {
            type_name: TypeName::of::<ActorRef<SampleActor>>(),
            target: Some(TypeName::of::<SampleActor>()),
        }
    );

    let RustType::Option(proto_inner) = *fields[1].rust_type else {
        panic!("expected Option<ProtocolRef<SampleProto>>");
    };
    assert_eq!(
        *proto_inner,
        RustType::Named {
            type_name: TypeName::of::<ProtocolRef<SampleProto>>(),
            target: Some(TypeName::of::<SampleProto>()),
        }
    );

    assert_eq!(Bytes::RUST_TYPE, RustType::Named { type_name: TypeName::of::<Bytes>(), target: None });
    assert_eq!(Utf8::RUST_TYPE, RustType::Named { type_name: TypeName::of::<Utf8>(), target: None });
    assert_eq!(
        Handle::<DummyRes>::RUST_TYPE,
        RustType::Named { type_name: TypeName::of::<Handle<DummyRes>>(), target: Some(TypeName::of::<DummyRes>()) }
    );
    assert_eq!(
        Given::<DummyRes>::RUST_TYPE,
        RustType::Named { type_name: TypeName::of::<Given<DummyRes>>(), target: Some(TypeName::of::<DummyRes>()) }
    );
    assert_eq!(
        Held::<Pong>::RUST_TYPE,
        RustType::Named { type_name: TypeName::of::<Held<Pong>>(), target: Some(TypeName::of::<Pong>()) }
    );
    assert_eq!(JobId::RUST_TYPE, RustType::Named { type_name: TypeName::of::<JobId>(), target: None });
    assert_eq!(
        Subscribers::<SampleProto>::RUST_TYPE,
        RustType::Named {
            type_name: TypeName::of::<Subscribers<SampleProto>>(),
            target: Some(TypeName::of::<SampleProto>()),
        }
    );
}

#[cfg(feature = "guest")]
mod dynamic_guest_tests {
    use super::*;
    use aethereal_actor::guest::{DynamicActor, Type, lodge_dynamic};
    use aethereal_actor::{
        Actors, Closing, Declared, DynamicBeginning, DynamicEnding, DynamicTurn, Item, Level, Preparing, Runs, Turning,
        Upgrade, Within, Written,
    };
    use aethereal_data::{Decode, DecodeError, Encode, EncodeError, Reader, SchemaNodes, Writer};

    struct DynCounter {
        declared: &'static Declared,
        total: u64,
    }

    impl Runs for DynCounter {
        fn declared(&self) -> &'static Declared {
            self.declared
        }

        fn prepares(&self) -> bool {
            false
        }

        fn prepare(&mut self, _: Preparing<'_>) {}

        fn turn(&mut self, item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault> {
            let mut turn: DynamicTurn<'_> = turning.into_dynamic(self.declared);
            if let Item::Mail(mail) = item
                && mail.kind() == KindId::of::<Ping>()
            {
                let ping = turn.read_mail_with(&mail, Ping::decode)?;
                self.total += ping.n;
                turn.log(Level::Info, format_args!("dyn total={}", self.total));
                let _ =
                    turn.reply_with(KindId::of::<Pong>(), |out| Pong { n: self.total, note: Str::empty() }.encode(out));
            }
            turn.settled()
        }

        fn end(self: Box<Self>, closing: Closing<'_>) -> Result<(), Fault> {
            let mut ending: DynamicEnding<'_> = closing.into_dynamic(self.declared);
            ending.log(Level::Info, format_args!("dyn end={}", self.total));
            Ok(())
        }
    }

    impl DynamicActor for DynCounter {
        fn upgrade(&self) -> Upgrade {
            Upgrade::Now
        }

        fn encode_state(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
            self.total.encode(out)
        }
    }

    fn dyn_begin(
        declared: &'static Declared,
        config: &mut Reader<'_, Actors>,
        begin: &mut DynamicBeginning<'_>,
    ) -> Result<Box<dyn DynamicActor>, Fault> {
        let start = if config.input().is_empty() {
            0
        } else {
            u64::decode(config)?
        };
        begin.log(Level::Info, format_args!("dyn begin={start}"));
        Ok(Box::new(DynCounter { declared, total: start }))
    }

    fn dyn_take_in(
        declared: &'static Declared,
        reader: &mut Reader<'_, Within>,
    ) -> Result<Box<dyn DynamicActor>, DecodeError> {
        let total = u64::decode(reader)?;
        Ok(Box::new(DynCounter { declared, total }))
    }

    fn dyn_take_over(
        declared: &'static Declared,
        state: &Written,
        _schema: &SchemaNodes,
        limit: usize,
    ) -> Result<Box<dyn DynamicActor>, String> {
        let total: u64 = state.read(limit).map_err(|error| error.to_string())?;
        Ok(Box::new(DynCounter { declared, total: total + 100 }))
    }

    #[test]
    fn dynamic_type_constructs_and_lodges() {
        let declared = Declared::of::<SampleActor>();
        let ty = Type::dynamic(declared, dyn_begin, dyn_take_in, dyn_take_over);
        assert_eq!(ty.declared().id(), declared.id());
        let wrapped = lodge_dynamic(Box::new(DynCounter { declared, total: 42 }));
        assert_eq!(wrapped.declared().id(), declared.id());
    }
}
