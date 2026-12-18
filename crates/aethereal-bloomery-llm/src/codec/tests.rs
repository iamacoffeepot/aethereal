//! The codec end to end, against a program's real typed input and result: what it encodes stages as the typed input
//! does, and what it decodes is what the typed result holds.

use super::*;
use crate::samples::{field, program, slot, tool};
use crate::{OutputBinding, SlotDecl, SlotName, ToolOffer};
use aethereal_bloomery_journal::{Batch, Blob, ErasedRef, KindSchema, Ref, StagedArtifact};
use aethereal_bloomery_program::{Mode, ProgramManifest, ProgramName};
use aethereal_data::{Budget, Json, Kind, KindId, Plain, Str, json_schema, text, to_json};
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// The most bytes any test spends.
const BUDGET_BYTES: usize = 1 << 16;

/// A directory of files: the artifact the `workspace` slot holds.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.sample.workspace")]
struct Workspace {
    files: BTreeMap<Str, Ref<Blob>>,
}

/// How an edit writes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum EditMode {
    Replace,
    Append { separator: Str },
}

/// An editing program's input: two fields a slot fills, a `Ref<K>` and an `ErasedRef`, among fields the model gives.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.sample.edit_input")]
struct EditInput {
    workspace: Ref<Workspace>,
    path: Str,
    mode: EditMode,
    origin: ErasedRef,
    lines: Option<Vec<u32>>,
    note: Option<Str>,
    attachment: Option<Ref<Blob>>,
    size: u64,
}

/// What an edit counted.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Summary {
    lines_added: u32,
    warnings: Vec<Str>,
}

/// An editing program's result: two references a slot takes, among fields the model is shown.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.sample.edit_result")]
struct EditResult {
    workspace: Ref<Workspace>,
    changed: bool,
    backup: ErasedRef,
    summary: Summary,
}

/// A program whose input is not an object.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.sample.pair")]
struct Pair(u32, u32);

/// A budget no test exhausts.
fn budget() -> Budget {
    Budget::new(BUDGET_BYTES)
}

/// The manifest of a program taking `I` and making `R`.
fn manifest_of<I: Kind, R: Kind>() -> ProgramManifest {
    ProgramManifest {
        name: ProgramName::new("edit"),
        mode: Mode::Pure,
        doc: text!("Edits one file of a workspace."),
        input: KindSchema::of::<I>(),
        result: KindSchema::of::<R>(),
        effects: Vec::new(),
    }
}

/// The editing program's manifest.
fn edit_manifest() -> ProgramManifest {
    manifest_of::<EditInput, EditResult>()
}

/// The JSON `text`.
fn json(text: &str) -> Json {
    let Ok(json) = Json::parse(text, &mut budget()) else {
        panic!("{text:?} is JSON");
    };
    json
}

/// `value` staged alone: its reference and the artifact staged.
fn staged<K: Kind + aethereal_data::Encode<aethereal_bloomery_journal::Journaled>>(
    value: &K,
) -> (Ref<K>, StagedArtifact) {
    let mut batch = Batch::new();
    let Ok(reference) = batch.stage(value) else {
        panic!("a value is staged");
    };
    let Some(artifact) = batch.artifacts().last().cloned() else {
        panic!("the batch holds the artifact");
    };
    (reference, artifact)
}

/// A blob of `bytes`.
fn blob(bytes: &[u8]) -> Ref<Blob> {
    staged(&Blob(bytes.into())).0
}

/// A workspace holding `bytes` at `lib.rs`.
fn workspace(bytes: &[u8]) -> Ref<Workspace> {
    staged(&Workspace { files: BTreeMap::from([(text!("lib.rs"), blob(bytes))]) }).0
}

/// The slots: `workspace` holding a workspace, `origin` holding a blob, and `result` empty for an edit's result.
fn slots() -> BTreeMap<SlotName, SlotDecl> {
    BTreeMap::from([
        (slot("workspace"), SlotDecl::Filled(workspace(b"fn main() {}").erase())),
        (slot("origin"), SlotDecl::Filled(blob(b"origin").erase())),
        (slot("result"), SlotDecl::Empty { kind_key: EditResult::KEY, kind_id: KindId::of::<EditResult>() }),
    ])
}

/// The editing tool, its input's `workspace` and `origin` filled from the slots of those names, and its result bound
/// as `output`.
fn edit_offer(output: Option<OutputBinding>) -> ToolOffer {
    ToolOffer {
        tool_name: tool("edit_file"),
        description: None,
        program: program(),
        input_bindings: BTreeMap::from([(field("workspace"), slot("workspace")), (field("origin"), slot("origin"))]),
        output_binding: output,
    }
}

/// The result bound by field: its workspace to the `workspace` slot, its backup to the `origin` slot.
fn by_fields() -> OutputBinding {
    OutputBinding::Fields(BTreeMap::from([(field("workspace"), slot("workspace")), (field("backup"), slot("origin"))]))
}

/// The reference `slots` hold in `name`.
fn held(slots: &BTreeMap<SlotName, SlotDecl>, name: &str) -> ErasedRef {
    let Some(reference) = slots.get(name).and_then(SlotDecl::erased_ref) else {
        panic!("slot {name} is filled");
    };
    reference
}

#[test]
fn an_encoded_input_stages_exactly_as_the_typed_input_does() {
    // Catches a bound field written at the wrong place or width, citations out of the order the bytes hold them, an
    // option left out written as other than none, and a 64-bit integer, a nested enum, or a sequence read as other
    // bytes than its Rust type writes: any of them stages another digest, or is refused by `stage_erased`.
    let slots = slots();
    let workspace = held(&slots, "workspace");
    let origin = held(&slots, "origin");
    let Some(workspace_ref) = workspace.typed::<Workspace>() else {
        panic!("the slot holds a workspace");
    };
    let typed = EditInput {
        workspace: workspace_ref,
        path: text!("src/lib.rs"),
        mode: EditMode::Append { separator: text!("\n") },
        origin,
        lines: Some(vec![1, 2, 40]),
        note: None,
        attachment: None,
        size: u64::MAX,
    };
    let args = json(
        r#"{"size":"18446744073709551615","mode":{"Append":{"separator":"\n"}},"path":"src/lib.rs","lines":[1,2,40],"attachment":null}"#,
    );

    let encoded = encode_tool_input(&edit_offer(None), &edit_manifest(), &args, &slots, &mut budget());
    let Ok(encoded) = encoded else {
        panic!("the arguments encode: {encoded:?}");
    };
    assert_eq!(encoded.citations, vec![workspace, origin]);

    let (typed_ref, typed_artifact) = staged(&typed);
    let mut batch = Batch::new();
    let staged = batch.stage_erased(KindSchema::of::<EditInput>(), encoded.payload, encoded.citations);
    assert_eq!(staged, Ok(typed_ref.erase()));
    let Some(erased_artifact) = batch.artifacts().first() else {
        panic!("the batch holds the artifact");
    };
    assert_eq!(erased_artifact.framed(), typed_artifact.framed());
    assert_eq!(erased_artifact.payload(), typed_artifact.payload());
    assert_eq!(erased_artifact.citations(), typed_artifact.citations());
}

#[test]
fn arguments_the_model_may_not_give_are_refused() {
    // Catches arguments that set a field a slot fills, members the input has no field for, a required field left out,
    // and a reference the model names itself, each of which would run the program on what the session did not give.
    let slots = slots();
    let offer = edit_offer(None);
    let manifest = edit_manifest();
    let encode = |text: &str| encode_tool_input(&offer, &manifest, &json(text), &slots, &mut budget()).map(|_| ());
    let valid = r#""path":"a","mode":"Replace","size":"1""#;

    assert_eq!(encode(&["{", valid, "}"].concat()), Ok(()));
    let bound = encode(&["{", valid, r#","workspace":"00""#, "}"].concat());
    assert_eq!(bound, Err(ToolEncodeError::UnknownArgument { name: text!("workspace") }));
    let unknown = encode(&["{", valid, r#","colour":1"#, "}"].concat());
    assert_eq!(unknown, Err(ToolEncodeError::UnknownArgument { name: text!("colour") }));
    let missing = encode(r#"{"path":"a","size":"1"}"#);
    assert_eq!(missing, Err(ToolEncodeError::MissingArgument { name: text!("mode") }));
    let invalid = encode(r#"{"path":"a","mode":"Rewrite","size":"1"}"#);
    let is_invalid = matches!(&invalid, Err(ToolEncodeError::InvalidArgument { name, .. }) if name == "mode");
    assert!(is_invalid, "{invalid:?}");
    assert_eq!(encode("[1]"), Err(ToolEncodeError::ArgumentsNotObject));
    let digest = blob(b"elsewhere").digest().to_string();
    let linked = encode(&["{", valid, r#","attachment":""#, &digest, r#""}"#].concat());
    assert_eq!(linked, Err(ToolEncodeError::UncitedLink));
}

#[test]
fn an_empty_bound_slot_is_refused_by_name() {
    // Catches an empty slot written as zero bytes or skipped, which would stage an input naming no artifact.
    let mut slots = slots();
    slots.insert(slot("origin"), SlotDecl::Empty { kind_key: Blob::KEY, kind_id: KindId::of::<Blob>() });
    let args = json(r#"{"path":"a","mode":"Replace","size":"1"}"#);
    let encoded = encode_tool_input(&edit_offer(None), &edit_manifest(), &args, &slots, &mut budget());
    assert_eq!(encoded, Err(ToolEncodeError::EmptySlot { slot: slot("origin") }));
}

#[test]
fn a_declaration_hides_bound_fields_and_is_otherwise_the_input_schema() {
    // Catches a bound field left in `properties` or `required`, where the model would be asked for a digest, an option
    // listed as required, and a schema written otherwise than `aethereal-data` writes the input's, which `from_json`
    // reads back.
    let manifest = edit_manifest();
    let Ok(hidden) = tool_declaration(&edit_offer(None), &manifest, &mut budget()) else {
        panic!("the editing tool declares");
    };
    let text = hidden.input_schema.as_str();
    assert!(!text.contains("\"workspace\"") && !text.contains("\"origin\""), "{text}");
    assert!(text.contains(r#""required":["path","mode","size"]"#), "{text}");
    assert_eq!(hidden.description, "Edits one file of a workspace.");
    assert_eq!(hidden.name, tool("edit_file"));

    let unbound = ToolOffer { input_bindings: BTreeMap::new(), description: Some(text!("Edit.")), ..edit_offer(None) };
    let Ok(whole) = tool_declaration(&unbound, &manifest, &mut budget()) else {
        panic!("the editing tool declares");
    };
    assert_eq!(Ok(String::from(whole.input_schema.as_str())), json_schema(&manifest.input.schema, &mut budget()));
    assert_eq!(whole.description, "Edit.");
}

#[test]
fn declarations_are_sorted_by_name_whatever_order_tools_are_offered_in() {
    // Catches declarations in offer order, which changes the prompt's prefix and spoils its cache when a session's
    // tools are listed in another order, and two tools of one name both declared.
    let manifests = BTreeMap::from([(program(), edit_manifest())]);
    let named = |name: &str| ToolOffer { tool_name: tool(name), ..edit_offer(None) };
    let offers = [named("write"), named("append"), named("read")];
    let declared = tool_declarations(&offers, &manifests, &mut budget());
    let listed: Result<Vec<String>, _> =
        declared.map(|all| all.iter().map(|one| String::from(one.name.as_str())).collect());
    assert_eq!(listed, Ok(vec![String::from("append"), String::from("read"), String::from("write")]));

    let repeated = tool_declarations(&[named("read"), named("read")], &manifests, &mut budget());
    assert_eq!(repeated, Err(DeclarationError::RepeatedTool { tool: tool("read") }));
    let missing = tool_declarations(&offers, &BTreeMap::new(), &mut budget());
    assert_eq!(missing, Err(DeclarationError::MissingManifest { tool: tool("append") }));
}

#[test]
fn a_fitting_offer_is_valid() {
    // Catches a validator that refuses a `Ref<K>` of the slot's kind, an `ErasedRef` bound to a slot of any kind, or a
    // result bound whole to an empty slot declared with its kind.
    let slots = slots();
    let manifest = edit_manifest();
    assert_eq!(validate_offer(&edit_offer(None), &manifest, &slots), Ok(()));
    assert_eq!(validate_offer(&edit_offer(Some(by_fields())), &manifest, &slots), Ok(()));
    let whole = edit_offer(Some(OutputBinding::Root(slot("result"))));
    assert_eq!(validate_offer(&whole, &manifest, &slots), Ok(()));
}

#[test]
fn input_bindings_must_link_to_their_slots_kind() {
    // Catches a binding to an undeclared slot or field, to a field of plain bytes rather than a link, and a `Ref<K>`
    // field bound to a slot of another kind, which would hand the program an artifact of the wrong kind.
    let slots = slots();
    let manifest = edit_manifest();
    let binding = |bound: &str, to: &str| ToolOffer {
        input_bindings: BTreeMap::from([(field(bound), slot(to))]),
        ..edit_offer(None)
    };

    assert_eq!(
        validate_offer(&binding("workspace", "nowhere"), &manifest, &slots),
        Err(OfferError::UnknownSlot { slot: slot("nowhere") })
    );
    assert_eq!(
        validate_offer(&binding("missing", "origin"), &manifest, &slots),
        Err(OfferError::UnknownInputField { field: field("missing") })
    );
    assert_eq!(
        validate_offer(&binding("path", "origin"), &manifest, &slots),
        Err(OfferError::InputFieldNotSlotLink { field: field("path"), slot: slot("origin") })
    );
    assert_eq!(
        validate_offer(&binding("workspace", "origin"), &manifest, &slots),
        Err(OfferError::InputFieldNotSlotLink { field: field("workspace"), slot: slot("origin") })
    );
    assert_eq!(validate_offer(&binding("origin", "workspace"), &manifest, &slots), Ok(()));
}

#[test]
fn output_bindings_must_fill_their_slots_with_their_kind_once() {
    // Catches a result bound whole to a slot of another kind, a field bound to a slot of another kind, two fields
    // filling one slot, and fields bound on a result that has none.
    let slots = slots();
    let manifest = edit_manifest();
    let output = |binding| edit_offer(Some(binding));

    let whole = output(OutputBinding::Root(slot("workspace")));
    assert_eq!(
        validate_offer(&whole, &manifest, &slots),
        Err(OfferError::ResultNotSlotKind { slot: slot("workspace") })
    );
    let crossed = output(OutputBinding::Fields(BTreeMap::from([(field("workspace"), slot("origin"))])));
    assert_eq!(
        validate_offer(&crossed, &manifest, &slots),
        Err(OfferError::ResultFieldNotSlotLink { field: field("workspace"), slot: slot("origin") })
    );
    let twice = output(OutputBinding::Fields(BTreeMap::from([
        (field("workspace"), slot("workspace")),
        (field("backup"), slot("workspace")),
    ])));
    assert_eq!(validate_offer(&twice, &manifest, &slots), Err(OfferError::SlotBoundTwice { slot: slot("workspace") }));

    let pair = manifest_of::<EditInput, Pair>();
    let by_field = output(OutputBinding::Fields(BTreeMap::from([(field("0"), slot("origin"))])));
    assert_eq!(validate_offer(&by_field, &pair, &slots), Err(OfferError::ResultNotObject));
}

#[test]
fn manifests_that_misstate_or_take_no_object_are_refused() {
    // Catches a manifest trusted though its description names another kind, and a program taking a value that is not
    // a JSON object, which no provider's tool can take.
    let slots = slots();
    let mut misstated = edit_manifest();
    misstated.input.kind_id = KindId::of::<Pair>();
    assert_eq!(validate_offer(&edit_offer(None), &misstated, &slots), Err(OfferError::InputInconsistent));
    let mut misstated = edit_manifest();
    misstated.result.kind_id = KindId::of::<Pair>();
    assert_eq!(validate_offer(&edit_offer(None), &misstated, &slots), Err(OfferError::ResultInconsistent));
    let pair = manifest_of::<Pair, EditResult>();
    assert_eq!(validate_offer(&edit_offer(None), &pair, &slots), Err(OfferError::InputNotObject));
}

/// An edit's typed result, and its reference and bytes as staged.
fn edit_result() -> (EditResult, ErasedRef, Vec<u8>) {
    let result = EditResult {
        workspace: workspace(b"fn main() { edited(); }"),
        changed: true,
        backup: blob(b"backup").erase(),
        summary: Summary { lines_added: 3, warnings: vec![text!("unused \"x\"")] },
    };
    let (reference, artifact) = staged(&result);
    (result, reference.erase(), artifact.payload().to_vec())
}

#[test]
fn fields_bound_out_fill_their_slots_and_the_rest_is_shown() {
    // Catches a `Ref<K>` field's digest paired with another kind than its slot's, an `ErasedRef` field read at the wrong
    // place, a bound field shown to the model as a digest, and fields left out of or reordered in what it is shown.
    let slots = slots();
    let (result, reference, bytes) = edit_result();
    let decoded = decode_tool_result(
        &edit_offer(Some(by_fields())),
        &edit_manifest(),
        reference,
        &bytes,
        &slots,
        1024,
        &mut budget(),
    );
    let Ok(decoded) = decoded else {
        panic!("the result decodes: {decoded:?}");
    };
    assert_eq!(
        decoded.slot_updates,
        BTreeMap::from([(slot("workspace"), result.workspace.erase()), (slot("origin"), result.backup)])
    );
    assert_eq!(decoded.content, r#"{"changed":true,"summary":{"lines_added":3,"warnings":["unused \"x\""]}}"#);
}

#[test]
fn a_result_bound_whole_or_not_at_all_is_shown_as_ok_or_whole() {
    // Catches a result bound whole shown as its JSON, its reference not given to its slot, and an unbound result shown
    // as other than its whole JSON.
    let slots = slots();
    let manifest = edit_manifest();
    let (_, reference, bytes) = edit_result();
    let whole = edit_offer(Some(OutputBinding::Root(slot("result"))));
    let bound = decode_tool_result(&whole, &manifest, reference, &bytes, &slots, 1024, &mut budget());
    assert_eq!(
        bound,
        Ok(DecodedToolResult {
            content: text!("ok"),
            attachments: Vec::new(),
            slot_updates: BTreeMap::from([(slot("result"), reference)]),
        })
    );

    let unbound = decode_tool_result(&edit_offer(None), &manifest, reference, &bytes, &slots, 1024, &mut budget());
    let shown = unbound.map(|decoded| (String::from(decoded.content.as_str()), decoded.slot_updates.len()));
    assert_eq!(
        shown,
        to_json(&manifest.result.schema, &bytes, &mut budget()).map_err(ToolDecodeError::Json).map(|json| (json, 0))
    );
}

#[test]
fn a_result_of_another_kind_or_other_bytes_is_refused() {
    // Catches a result read under a manifest it was not made by, or bytes paired with a reference to others, either of
    // which would fill a slot with what no program made.
    let slots = slots();
    let manifest = edit_manifest();
    let (_, reference, bytes) = edit_result();
    let offer = edit_offer(Some(by_fields()));
    let other = blob(b"other").erase();
    let wrong_kind = decode_tool_result(&offer, &manifest, other, &bytes, &slots, 1024, &mut budget());
    assert_eq!(wrong_kind, Err(ToolDecodeError::WrongKind { kind_key: other.kind_key(), kind_id: other.kind_id() }));
    let mut changed = bytes;
    if let Some(last) = changed.last_mut() {
        *last ^= 1;
    }
    let wrong_bytes = decode_tool_result(&offer, &manifest, reference, &changed, &slots, 1024, &mut budget());
    assert_eq!(wrong_bytes, Err(ToolDecodeError::WrongBytes));
}

#[test]
fn an_erased_field_of_another_kind_than_its_slot_is_refused() {
    // Catches an `ErasedRef` result field put in its slot unchecked, so a slot declared for a blob holds a workspace.
    let slots = slots();
    let result = EditResult {
        workspace: workspace(b"a"),
        changed: false,
        backup: workspace(b"b").erase(),
        summary: Summary { lines_added: 0, warnings: Vec::new() },
    };
    let (reference, artifact) = staged(&result);
    let decoded = decode_tool_result(
        &edit_offer(Some(by_fields())),
        &edit_manifest(),
        reference.erase(),
        artifact.payload(),
        &slots,
        1024,
        &mut budget(),
    );
    assert_eq!(decoded, Err(ToolDecodeError::NotSlotKind { slot: slot("origin") }));
}

#[test]
fn a_long_result_is_cut_for_the_model() {
    // Catches the bound on what the model is shown left unapplied to a decoded result, or applied to the result's
    // bytes rather than the text shown.
    let slots = slots();
    let (_, reference, bytes) = edit_result();
    let offer = edit_offer(Some(by_fields()));
    let decode = |most| {
        decode_tool_result(&offer, &edit_manifest(), reference, &bytes, &slots, most, &mut budget())
            .map(|decoded| String::from(decoded.content.as_str()))
    };
    let Ok(whole) = decode(1024) else {
        panic!("the result decodes");
    };
    let omitted = whole.len() - 10;
    assert_eq!(decode(10), Ok(alloc::format!("{{\"changed\"[truncated: {omitted} bytes omitted]")));
}

#[test]
fn a_media_result_decodes_its_text_and_attachments() {
    // Catches `MediaResult` being serialized as raw JSON instead of surfacing its `text` and `MediaRef` attachments,
    // or bypassing `max_tool_result_bytes` truncation on its text.
    let manifest = manifest_of::<EditInput, crate::MediaResult>();
    let offer = ToolOffer {
        tool_name: tool("capture"),
        program: program(),
        description: None,
        input_bindings: BTreeMap::new(),
        output_binding: None,
    };
    assert!(is_media_result(&offer, &manifest));

    let png = blob(b"fake-png-bytes");
    let media = crate::MediaRef { media_type: crate::MediaType::ImagePng, data: png };
    let result = crate::MediaResult { text: text!("frame 1280x720"), attachments: alloc::vec![media] };
    let (reference, artifact) = staged(&result);

    let decoded = decode_tool_result(
        &offer,
        &manifest,
        reference.erase(),
        artifact.payload(),
        &BTreeMap::new(),
        1024,
        &mut budget(),
    );
    assert_eq!(
        decoded,
        Ok(DecodedToolResult {
            content: text!("frame 1280x720"),
            attachments: alloc::vec![media],
            slot_updates: BTreeMap::new(),
        })
    );

    let cut = decode_tool_result(
        &offer,
        &manifest,
        reference.erase(),
        artifact.payload(),
        &BTreeMap::new(),
        5,
        &mut budget(),
    );
    assert_eq!(
        cut,
        Ok(DecodedToolResult {
            content: text!("frame[truncated: 9 bytes omitted]"),
            attachments: alloc::vec![media],
            slot_updates: BTreeMap::new(),
        })
    );
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.codec.inner_edit")]
enum InnerEdit {
    Replace { old: Str, new: Str },
    ReplaceLines { start_line: u32, end_line: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.codec.outer_edit")]
enum OuterEdit {
    Replace { old: Str, new: Str },
    Batch { edits: Vec<InnerEdit> },
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.codec.enum_edit_input")]
struct EnumEditInput {
    path: Str,
    edit: OuterEdit,
}

#[test]
fn enum_argument_errors_nudge_stringified_objects_and_nested_variants() {
    // Catches opaque `unknown variant` / `expected variant` errors that omit valid variants or echo a giant
    // stringified JSON blob back verbatim when a model passes an enum object as a JSON string.
    let manifest = manifest_of::<EnumEditInput, EditInput>();
    let offer = ToolOffer {
        tool_name: tool("edit_file"),
        program: program(),
        description: None,
        input_bindings: BTreeMap::new(),
        output_binding: None,
    };

    // 1. Giant stringified JSON object passed for `edit`.
    let big_stringified = r#"{"path":"src/lib.rs","edit":"{\"Batch\":{\"edits\":[{\"Replace\":{\"old\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"new\":\"b\"}}]}}"}"#;
    let args = Json::parse(big_stringified, &mut budget()).expect("valid JSON");
    let err = encode_tool_input(&offer, &manifest, &args, &BTreeMap::new(), &mut budget())
        .expect_err("stringified object must fail");
    let msg = alloc::format!("{err}");
    assert!(msg.contains("received a JSON string; pass an unquoted JSON object"), "unexpected message: {msg}");
    assert!(msg.contains("{\"Batch\": {...}}"), "missing Batch hint: {msg}");
    assert!(msg.contains("\"Delete\""), "missing Delete hint: {msg}");
    assert!(!msg.contains("aaaaaaaaaaaaaaaaaaaaaaaa"), "must not echo huge stringified blob: {msg}");

    // 2. Empty object `{}` triggers `expected variant` with valid variants listed.
    let args = Json::parse(r#"{"path":"src/lib.rs","edit":{}}"#, &mut budget()).expect("valid JSON");
    let err = encode_tool_input(&offer, &manifest, &args, &BTreeMap::new(), &mut budget())
        .expect_err("empty object must fail");
    let msg = alloc::format!("{err}");
    assert!(msg.contains("expected one of:"), "missing expected-one-of hint: {msg}");
    assert!(msg.contains("{\"Replace\": {...}}"), "missing Replace hint: {msg}");

    // 3. Nested inner enum (`Batch.edits[0]`) stringified also surfaces inner enum's variants.
    let args = Json::parse(
        r#"{"path":"src/lib.rs","edit":{"Batch":{"edits":["{\"Replace\":{\"old\":\"a\",\"new\":\"b\"}}"]}}}"#,
        &mut budget(),
    )
    .expect("valid JSON");
    let err = encode_tool_input(&offer, &manifest, &args, &BTreeMap::new(), &mut budget())
        .expect_err("stringified inner enum must fail");
    let msg = alloc::format!("{err}");
    assert!(msg.contains("received a JSON string"), "missing inner string hint: {msg}");
    assert!(msg.contains("{\"ReplaceLines\": {...}}"), "missing inner ReplaceLines hint: {msg}");
}
