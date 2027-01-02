//! The JSON a session's agent writes for Bloomery's core tools, read as the session reads it: the examples the agent is
//! shown, and the ids it writes as integers.

use super::BLOOMERY_ACP_AGENT_MD;
use aethereal_bloomery_journal::{Batch, Blob, Ref, Seq, Symbol};
use aethereal_bloomery_llm::codec::{encode_tool_input, tool_declaration};
use aethereal_bloomery_llm::{FieldName, SlotDecl, SlotName, ToolName, ToolOffer};
use aethereal_bloomery_program::{Program, ProgramManifest, ProgramRef};
use aethereal_bloomery_programs::{
    BuildProgram, ReadDiagnosticsProgram, ReadHistoryProgram, ScreenTestTarget, SearchTreeProgram,
    SteeredEditFileProgram, SyncBranchProgram, TestScreenInput, TestScreenProgram,
};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_tree::programs::{ListTree, ReadFile};
use aethereal_bloomery_views::{MAIN_SOURCE, OWNED_BRANCH_SLOT, OwnedBranch};
use aethereal_data::{Budget, Json, SchemaNode, from_bytes};
use std::collections::BTreeMap;

/// The most bytes reading or declaring one tool's input spends.
const BUDGET_BYTES: usize = 1 << 20;

/// The names of the fields of the input `manifest` declares, a struct as every tool's is.
fn field_names(manifest: &ProgramManifest) -> impl Iterator<Item = &str> {
    let SchemaNode::Struct { fields, .. } = manifest.input.schema.root() else {
        panic!("a tool's input is a struct");
    };

    fields.iter().map(|field| field.name.as_str())
}

/// A core tool as a session offers it: its program's manifest, and the slot its `tree` is filled from, when it has one.
struct CoreTool {
    offer: ToolOffer,
    manifest: ProgramManifest,
    slots: BTreeMap<SlotName, SlotDecl>,
}

impl CoreTool {
    /// `P` offered as `name`, its `tree` and `owned_branch` filled from session slots when its input has them.
    fn of<P: Program>(name: &str) -> Self {
        let manifest = ProgramManifest::of::<P>();
        let mut batch = Batch::new();
        let bundle = batch.stage(&Blob(b"bundle".to_vec())).expect("a blob is staged");
        let tree: Ref<Tree> = batch.stage(&Tree::default()).expect("an empty tree is staged");
        let owned: Ref<OwnedBranch> = batch
            .stage(&OwnedBranch::new(Symbol::parse("branch/fix").expect("a branch symbol"), MAIN_SOURCE.symbol()))
            .expect("an owned branch is staged");
        let workspace = SlotName::parse("workspace").expect("a slot name");
        let owned_slot = SlotName::parse(OWNED_BRANCH_SLOT).expect("an owned branch slot name");
        let tree_field = FieldName::parse("tree").expect("a field name");
        let owned_field = FieldName::parse("owned_branch").expect("a field name");
        let mut input_bindings = BTreeMap::new();
        for field in field_names(&manifest) {
            if field == tree_field.as_str() {
                input_bindings.insert(tree_field.clone(), workspace.clone());
            } else if field == owned_field.as_str() {
                input_bindings.insert(owned_field.clone(), owned_slot.clone());
            }
        }
        let offer = ToolOffer {
            tool_name: ToolName::parse(name).expect("a tool name"),
            description: None,
            program: ProgramRef { bundle, name: P::NAME },
            input_bindings,
            output_binding: None,
        };

        Self {
            offer,
            manifest,
            slots: BTreeMap::from([
                (workspace, SlotDecl::Filled(tree.erase())),
                (owned_slot, SlotDecl::Filled(owned.erase())),
            ]),
        }
    }

    /// The input's bytes for the arguments `json`, or why they are refused, as the agent is told.
    fn read(&self, json: &str) -> Result<Vec<u8>, String> {
        let mut budget = Budget::new(BUDGET_BYTES);
        let arguments = Json::parse(json, &mut budget).map_err(|error| error.to_string())?;

        encode_tool_input(&self.offer, &self.manifest, &arguments, &self.slots, &mut budget)
            .map(|encoded| encoded.payload)
            .map_err(|error| error.to_string())
    }
}

/// Every core tool the agent profile writes the arguments of.
fn core_tools() -> [CoreTool; 9] {
    [
        CoreTool::of::<ListTree>("list_tree"),
        CoreTool::of::<SearchTreeProgram>("search_tree"),
        CoreTool::of::<ReadFile>("read_file"),
        CoreTool::of::<SteeredEditFileProgram>("edit_file"),
        CoreTool::of::<SyncBranchProgram>("sync_branch"),
        CoreTool::of::<BuildProgram>("build"),
        CoreTool::of::<TestScreenProgram>("test_screen"),
        CoreTool::of::<ReadDiagnosticsProgram>("read_diagnostics"),
        CoreTool::of::<ReadHistoryProgram>("read_history"),
    ]
}

/// The arguments written out in `doc`: each quoted span that is a JSON object with a member.
fn examples(doc: &str) -> Vec<&str> {
    doc.split('`').filter(|span| span.starts_with("{\"")).collect()
}

/// The target `json` names, read as a call of `test_screen` with no steps.
fn target(json: &str) -> Result<ScreenTestTarget, String> {
    let arguments = ["{\"steps\":[],\"target\":", json, "}"].concat();
    let bytes = CoreTool::of::<TestScreenProgram>("test_screen").read(&arguments)?;
    let input = from_bytes::<TestScreenInput>(&bytes, &mut Budget::new(BUDGET_BYTES)).expect("the input decodes");

    Ok(input.target)
}

#[test]
fn a_screen_test_takes_its_ids_as_integers_or_as_strings_of_digits() {
    // Catches an agent's `1370` refused where a build or a sandbox is named, read as another id than its digits, or an
    // id that is no exact `u64` let through to name one the agent did not mean.
    for build in ["1370", "\"1370\""] {
        let read = target(&format!(r#"{{"Build":{{"build":{build},"kind":"bloomery.pong"}}}}"#));
        let is_named = matches!(&read, Ok(ScreenTestTarget::Build { build, .. }) if *build == Seq::new(1370));
        assert!(is_named, "{build}: {read:?}");
    }
    for id in ["10", "\"10\""] {
        let read = target(&format!(r#"{{"Environment":{{"environment_id":{id}}}}}"#));
        assert_eq!(read, Ok(ScreenTestTarget::Environment { environment_id: 10 }), "{id}");
    }

    for refused in ["-1", "\"-1\"", "1.5", "\"ten\"", "9007199254740993", "\"18446744073709551616\"", "null"] {
        let read = target(&format!(r#"{{"Environment":{{"environment_id":{refused}}}}}"#));
        assert!(read.as_ref().is_err_and(|why| why.contains("Environment.environment_id")), "{refused}: {read:?}");
    }
}

#[test]
fn every_example_a_nested_tool_shows_is_a_call_it_takes() {
    // Catches an example that a renamed field or variant leaves behind, which the agent would copy and be refused, a
    // tool described with none, and a line's lost continuation, which sends the source's indent to the agent.
    for tool in core_tools().iter().skip(4) {
        let (name, doc) = (tool.offer.tool_name.as_str(), tool.manifest.doc.as_str());
        let shown = examples(doc);

        assert!(shown.len() >= 2, "`{name}` shows its nested argument's forms: {doc}");
        assert!(!doc.contains("  "), "`{name}` is described in single-spaced prose: {doc}");
        for example in shown {
            assert_eq!(tool.read(example).err(), None, "`{name}` takes {example}");
        }
    }
}

#[test]
fn a_nested_tool_declares_to_the_agent_only_what_the_agent_gives() {
    // Catches the workspace's tree asked of the agent, or an id described as a string alone, which an agent that writes
    // what the schema says would quote and a strict client would refuse as an integer.
    for tool in core_tools().iter().skip(4) {
        let declared = tool_declaration(&tool.offer, &tool.manifest, &mut Budget::new(BUDGET_BYTES));
        let schema = declared.expect("the tool declares").input_schema;

        assert!(!schema.as_str().contains(r#""tree":"#), "{schema:?}");
        assert!(!schema.as_str().contains(r#""owned_branch":"#), "{schema:?}");
        let ids = schema.as_str().matches(r#""pattern":"^(0|[1-9][0-9]*)$""#).count();
        let integers = schema
            .as_str()
            .matches(r#"{"type":"integer","minimum":0,"maximum":9007199254740991},{"type":"string""#)
            .count();
        assert_eq!(ids, integers, "each id is an integer or its digits: {schema:?}");
    }
}

#[test]
fn a_query_given_as_a_json_encoded_string_is_told_to_be_an_object() {
    // Catches the refusal of a stringified argument losing what to pass instead, which sent agents to read the source.
    let query = CoreTool::of::<ReadHistoryProgram>("read_history").read(r#"{"query":"{\"Log\":{}}"}"#);

    assert!(query.as_ref().is_err_and(|why| why.contains("pass an unquoted JSON object")), "{query:?}");
}

#[test]
fn the_agent_profile_writes_out_a_call_each_core_tool_takes() {
    // Catches a shape in the profile that its tool no longer takes, or a core tool left out of it.
    for tool in core_tools() {
        let name = tool.offer.tool_name.as_str();
        let entry = BLOOMERY_ACP_AGENT_MD.lines().find_map(|line| line.strip_prefix(&format!("- `{name}`: ")));
        let shown = entry.map(examples).unwrap_or_default();

        assert_eq!(shown.len(), 1, "the profile writes one call of `{name}`");
        for example in shown {
            assert_eq!(tool.read(example).err(), None, "`{name}` takes {example}");
        }
    }
}
