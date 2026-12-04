//! Integration tests for `KindCatalog`: transitive actor registration (`Files`), exact `type_name` `use` resolution,
//! generic non-collision, partial-suffix rejection, ambiguity rejection, `RustType` precision, and `validate()`
//! completeness failure reporting (ADR-0066).

use aethereal_actor::{ActorRef, Anywhere, Beginning, Declared, Fault, ProtocolRef, actor, protocol};
use aethereal_data::{Bound, FilePath, KindId, KindName, Plain, RustType, Str, TypeName};
use aethereal_files::Files;
use aethereal_quine::{CatalogError, KindCatalog, ResolveError};

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.weird_wire_name")]
struct OddlyNamed {
    path: FilePath,
    note: Str,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.quine1b.wrapper")]
struct Wrapper<T> {
    value: T,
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

mod outer {
    pub mod inner {
        use aethereal_data::Plain;

        #[derive(Debug, Clone, PartialEq, Eq, Plain)]
        #[kind(name = "test.quine1b.nested_item")]
        pub struct NestedItem {
            pub x: u32,
        }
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

    #[request]
    fn on_req(&mut self, req: ProtoReq) -> Result<ProtoResp, Fault> {
        Ok(ProtoResp { v: req.v })
    }
}

#[test]
fn catalog_register_actor_files_transitively_pulls_all_kinds_and_validates() {
    let mut catalog = KindCatalog::new();
    catalog.register_actor::<Files>();
    catalog.register_protocol::<SampleProtocol>();
    catalog.register_actor::<RefHolder>();

    assert_eq!(catalog.validate(), Ok(()));
    assert!(catalog.kind_count() > 5, "expected Files to transitively register its config and messages");

    let files_actor = catalog.actor_by_id(KindId::of::<Files>()).expect("Files actor registered");
    assert_eq!(files_actor.id, KindId::of::<Files>());
    assert!(catalog.actor_by_type(TypeName::of::<Files>()).is_some());
    assert!(catalog.get_by_id(files_actor.config).is_some());

    let read_file = catalog
        .resolve_use(&["aethereal_files", "ReadFile"])
        .expect("ReadFile must resolve by (crate, type) without snake_case guessing");
    assert_eq!(read_file.id, KindId::of::<aethereal_files::ReadFile>());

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
fn catalog_resolve_use_handles_non_snake_names_rejects_ambiguity_and_rejects_partial_suffixes() {
    let mut catalog = KindCatalog::new();
    catalog.register_kind::<OddlyNamed>();
    catalog.register_kind::<alpha::DuplicateName>();
    catalog.register_kind::<beta::DuplicateName>();
    catalog.register_kind::<outer::inner::NestedItem>();

    let odd = catalog.resolve_use(&["catalog", "OddlyNamed"]).expect("OddlyNamed resolves");
    assert_eq!(odd.id, KindId::of::<OddlyNamed>());
    assert_eq!(odd.name, KindName::new("test.quine1b.weird_wire_name"));

    let RustType::Struct { fields, .. } = odd.rust_type else {
        panic!("expected Struct RustType");
    };
    assert_ne!(*fields[0].rust_type, *fields[1].rust_type);
    assert_eq!(*fields[0].rust_type, RustType::FilePath);
    assert_eq!(*fields[1].rust_type, RustType::Str);

    let err = catalog.resolve_use(&["catalog", "DuplicateName"]).expect_err("duplicate must fail");
    assert!(matches!(err, ResolveError::Ambiguous { candidates, .. } if candidates.len() == 2));

    let a = catalog.resolve_use(&["catalog", "alpha", "DuplicateName"]).expect("alpha::DuplicateName");
    let b = catalog.resolve_use(&["catalog", "beta", "DuplicateName"]).expect("beta::DuplicateName");
    assert_eq!(a.id, KindId::of::<alpha::DuplicateName>());
    assert_eq!(b.id, KindId::of::<beta::DuplicateName>());

    // Partial module suffix that rustc rejects must NOT resolve in Quine.
    let partial =
        catalog.resolve_use(&["catalog", "inner", "NestedItem"]).expect_err("partial suffix path must be rejected");
    assert!(matches!(partial, ResolveError::NotFound { .. }));

    // Exact full module path resolves cleanly.
    let exact = catalog.resolve_use(&["catalog", "outer", "inner", "NestedItem"]).expect("exact full path resolves");
    assert_eq!(exact.id, KindId::of::<outer::inner::NestedItem>());
}

#[test]
fn catalog_generic_instantiations_do_not_collide() {
    let mut catalog = KindCatalog::new();
    catalog.register_kind::<Wrapper<u32>>();
    catalog.register_kind::<Wrapper<u64>>();

    let w32 = catalog.get_by_type(TypeName::of::<Wrapper<u32>>()).expect("Wrapper<u32> present");
    let w64 = catalog.get_by_type(TypeName::of::<Wrapper<u64>>()).expect("Wrapper<u64> present");
    assert_eq!(w32.id, KindId::of::<Wrapper<u32>>());
    assert_eq!(w64.id, KindId::of::<Wrapper<u64>>());
    assert_ne!(w32.id, w64.id);

    // Generic kinds are not indexed under the bare non-generic `(crate, Wrapper)` short name.
    assert!(matches!(catalog.resolve_use(&["catalog", "Wrapper"]), Err(ResolveError::NotFound { .. })));
}

#[test]
fn catalog_validate_reports_missing_actor_config_and_handler_kinds() {
    let mut catalog = KindCatalog::new();
    catalog.register_declared(Declared::of::<RefHolder>());

    let errors = catalog.validate().expect_err("raw Declared without kinds must fail validate");
    assert!(errors.iter().any(|err| matches!(err, CatalogError::MissingActorKind { .. })));
    assert!(errors.iter().any(|err| matches!(err, CatalogError::MissingConfigKind { .. })));
    assert!(
        errors.iter().any(
            |err| matches!(err, CatalogError::MissingHandlerKind { kind, .. } if *kind == KindId::of::<ProtoReq>())
        )
    );
    assert!(
        errors.iter().any(
            |err| matches!(err, CatalogError::MissingHandlerKind { kind, .. } if *kind == KindId::of::<ProtoResp>())
        )
    );
}
