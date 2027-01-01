use crate::{Bare, Budget, Migrate, MigrateError, NamedSchema, Plain, Schema, SchemaNodes, Str, text, to_bytes};

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
struct OldToolCall {
    tool_name: Str,
    content: Str,
    is_error: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Plain, Migrate)]
enum ToolInput {
    Recorded(Str),
    #[default]
    Omitted,
}

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
struct NewToolCall {
    content: Str,
    #[migrate(default)]
    input: ToolInput,
    is_error: bool,
    tool_name: Str,
    #[migrate(default = 42)]
    retry_budget: u32,
}

#[test]
fn additive_and_reordered_fields_migrate_with_explicit_defaults() {
    // Catches broken named-field projection when a newer struct reorders fields and adds defaulted fields.
    let old = OldToolCall { tool_name: text!("read_file"), content: text!("ok"), is_error: false };
    let bytes = to_bytes(&old).expect("encode old");
    let schema = SchemaNodes::of(&OldToolCall::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let migrated = <NewToolCall as Migrate<Bare>>::migrate(&named, &bytes, &mut budget).expect("migrate old -> new");
    assert_eq!(
        migrated,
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

    let migrated = <OldToolCall as Migrate<Bare>>::migrate(&named, &bytes, &mut budget).expect("migrate new -> old");
    assert_eq!(migrated, OldToolCall { tool_name: text!("edit"), content: text!("done"), is_error: true });
}

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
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
        <StrictRequired as Migrate<Bare>>::migrate(&named, &bytes, &mut budget).expect_err("missing field must fail");
    assert_eq!(error, MigrateError::Missing { field: "must_exist" });
}

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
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
        <ChangedFieldType as Migrate<Bare>>::migrate(&named, &bytes, &mut budget).expect_err("type change must fail");
    assert_eq!(error, MigrateError::Mismatch { field: "tool_name" });
}

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
struct OuterOld {
    inner: OldToolCall,
}

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
struct OuterNew {
    #[migrate(nested)]
    inner: NewToolCall,
}

#[test]
fn nested_attribute_migrates_inner_struct_recursively() {
    // Catches `#[migrate(nested)]` failing to recurse when an inner struct also changed layout.
    let old = OuterOld { inner: OldToolCall { tool_name: text!("ls"), content: text!("."), is_error: false } };
    let bytes = to_bytes(&old).expect("encode outer old");
    let schema = SchemaNodes::of(&OuterOld::SHAPE);
    let named = NamedSchema::of(&schema);
    let mut budget = Budget::new(4096);

    let migrated = <OuterNew as Migrate<Bare>>::migrate(&named, &bytes, &mut budget).expect("migrate nested");
    assert_eq!(migrated.inner.tool_name, text!("ls"));
    assert_eq!(migrated.inner.input, ToolInput::Omitted);
    assert_eq!(migrated.inner.retry_budget, 42);
}

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
enum OldEvent {
    First { id: u32 },
    Second(Str),
}

#[derive(Debug, PartialEq, Eq, Plain, Migrate)]
enum NewEvent {
    Second(Str),
    First {
        id: u32,
        #[migrate(default)]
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

    let migrated = <NewEvent as Migrate<Bare>>::migrate(&named, &bytes, &mut budget).expect("migrate reordered enum");
    assert_eq!(migrated, NewEvent::First { id: 9, note: Str::default() });
}
