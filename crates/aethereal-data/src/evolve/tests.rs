use crate::{Bare, Budget, Evolve, EvolveError, NamedSchema, Plain, Schema, SchemaNodes, Str, text, to_bytes};

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
struct OldToolCall {
    tool_name: Str,
    content: Str,
    is_error: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Plain, Evolve)]
enum ToolInput {
    Recorded(Str),
    #[default]
    Omitted,
}

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
struct NewToolCall {
    content: Str,
    #[evolve(default)]
    input: ToolInput,
    is_error: bool,
    tool_name: Str,
    #[evolve(default = 42)]
    retry_budget: u32,
}

#[test]
fn additive_and_reordered_fields_evolve_with_explicit_defaults() {
    // Catches broken named-field projection when a newer struct reorders fields and adds defaulted fields.
    let old = OldToolCall { tool_name: text!("read_file"), content: text!("ok"), is_error: false };
    let bytes = to_bytes(&old).expect("encode old");
    let schema = SchemaNodes::of(&OldToolCall::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let evolved = <NewToolCall as Evolve<Bare>>::evolve(&named, &bytes, &mut budget).expect("evolve old -> new");
    assert_eq!(
        evolved,
        NewToolCall {
            content: text!("ok"),
            input: ToolInput::Omitted,
            is_error: false,
            tool_name: text!("read_file"),
            retry_budget: 42,
        }
    );
}

#[test]
fn removed_extra_fields_are_skipped_when_older_reader_reads_newer_layout() {
    // Catches forward-compatibility failure when a newer writer emits extra fields unknown to an older reader.
    let newer = NewToolCall {
        content: text!("done"),
        input: ToolInput::Recorded(Str::from_static(r#"{"a":1}"#)),
        is_error: true,
        tool_name: text!("edit"),
        retry_budget: 7,
    };
    let bytes = to_bytes(&newer).expect("encode new");
    let schema = SchemaNodes::of(&NewToolCall::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let evolved = <OldToolCall as Evolve<Bare>>::evolve(&named, &bytes, &mut budget).expect("evolve new -> old");
    assert_eq!(evolved, OldToolCall { tool_name: text!("edit"), content: text!("done"), is_error: true });
}

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
struct StrictRequired {
    tool_name: Str,
    must_exist: u64,
}

#[test]
fn missing_required_field_fails_loudly_without_inventing_default() {
    // Catches silent zero-defaulting of a required field absent from the prior schema.
    let old = OldToolCall { tool_name: text!("run"), content: text!(""), is_error: false };
    let bytes = to_bytes(&old).expect("encode old");
    let schema = SchemaNodes::of(&OldToolCall::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let error =
        <StrictRequired as Evolve<Bare>>::evolve(&named, &bytes, &mut budget).expect_err("missing field must fail");
    assert_eq!(error, EvolveError::Missing { field: "must_exist" });
}

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
struct ChangedFieldType {
    tool_name: u32,
}

#[test]
fn incompatible_field_layout_returns_mismatch() {
    // Catches misreading bytes when a field kept its name but changed its type.
    let old = OldToolCall { tool_name: text!("run"), content: text!(""), is_error: false };
    let bytes = to_bytes(&old).expect("encode old");
    let schema = SchemaNodes::of(&OldToolCall::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let error =
        <ChangedFieldType as Evolve<Bare>>::evolve(&named, &bytes, &mut budget).expect_err("type change must fail");
    assert_eq!(error, EvolveError::Mismatch { field: "tool_name" });
}

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
struct OuterOld {
    inner: OldToolCall,
}

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
struct OuterNew {
    #[evolve(nested)]
    inner: NewToolCall,
}

#[test]
fn nested_attribute_evolves_inner_struct_recursively() {
    // Catches `#[evolve(nested)]` failing to recurse when an inner struct also changed layout.
    let old = OuterOld { inner: OldToolCall { tool_name: text!("ls"), content: text!("."), is_error: false } };
    let bytes = to_bytes(&old).expect("encode outer old");
    let schema = SchemaNodes::of(&OuterOld::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let evolved = <OuterNew as Evolve<Bare>>::evolve(&named, &bytes, &mut budget).expect("evolve nested");
    assert_eq!(evolved.inner.tool_name, text!("ls"));
    assert_eq!(evolved.inner.input, ToolInput::Omitted);
    assert_eq!(evolved.inner.retry_budget, 42);
}

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
enum OldEvent {
    First { id: u32 },
    Second(Str),
}

#[derive(Debug, PartialEq, Eq, Plain, Evolve)]
enum NewEvent {
    Second(Str),
    First {
        id: u32,
        #[evolve(default)]
        note: Str,
    },
}

#[test]
fn enum_variants_match_by_name_across_reordered_selectors() {
    // Catches selector-only enum decoding breaking when variant order changes between versions.
    let old = OldEvent::First { id: 9 };
    let bytes = to_bytes(&old).expect("encode old enum");
    let schema = SchemaNodes::of(&OldEvent::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let evolved = <NewEvent as Evolve<Bare>>::evolve(&named, &bytes, &mut budget).expect("evolve reordered enum");
    assert_eq!(evolved, NewEvent::First { id: 9, note: Str::default() });
}
