use super::{ToolStatus, bare, describe, target_of};
use aethereal_data::{Budget, Json, text};

/// `text` read as JSON, as an agent sends a call's input.
fn json(text: &str) -> Json {
    let Ok(json) = Json::parse(text, &mut Budget::new(1 << 16)) else {
        panic!("the tests' input is JSON: {text}");
    };

    json
}

#[test]
fn a_server_prefix_is_cut_in_either_spelling_and_any_other_name_is_left_whole() {
    // Catches the server's name kept as the tool's, a `mcp__server__tool` name read as the single-underscore
    // spelling, and a tool whose own name holds underscores cut short.
    let bares =
        ["mcp_bloomery_list_tree", "mcp__bloomery__read_file", "mcp__claude_ai__edit_file", "list_resources", "mcp_x"]
            .map(bare);

    assert_eq!(bares, ["list_tree", "read_file", "edit_file", "list_resources", "x"]);
}

#[test]
fn a_target_is_the_first_named_path_and_nothing_when_the_input_names_none() {
    // Catches a later field preferred over `path`, a number taken as a path, and input that is no object, which an
    // agent may send, failing rather than naming nothing.
    let targets = [r#"{"root":"b","path":"a"}"#, r#"{"path":3,"file_path":"c.rs"}"#, r#"{"limit":3}"#, r#"["a"]"#]
        .map(|input| target_of(&json(input)));

    assert_eq!(targets, [text!("a"), text!("c.rs"), text!(""), text!("")]);
}

#[test]
fn search_and_history_tools_describe_their_target_in_plain_words() {
    // Catches newly added search/history tools falling back to raw snake_case names instead of readable summaries.
    assert_eq!(
        describe(&text!("mcp_bloomery_search_tree"), &text!(""), &text!("src/ui"), ToolStatus::Running),
        text!("Searching src/ui")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_commit_log"), &text!(""), &text!("engine/main"), ToolStatus::Done),
        text!("Read history of engine/main")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_show_commit"), &text!(""), &text!("engine/main"), ToolStatus::Done),
        text!("Inspected commit engine/main")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_read_file_at"), &text!(""), &text!("src/example.rs"), ToolStatus::Done),
        text!("Read src/example.rs")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_read_recent"), &text!(""), &text!(""), ToolStatus::Running),
        text!("Reading recent logs")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_actor_logs"), &text!(""), &text!("/desk"), ToolStatus::Done),
        text!("Read logs for /desk")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_capture_frame"), &text!(""), &text!(""), ToolStatus::Done),
        text!("Captured frame")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_engine_stats"), &text!(""), &text!(""), ToolStatus::Done),
        text!("Read engine stats")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_render_stats"), &text!(""), &text!(""), ToolStatus::Done),
        text!("Read render stats")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_recent_stalls"), &text!(""), &text!(""), ToolStatus::Done),
        text!("Read recent stalls")
    );
    assert_eq!(
        target_of(&json(r#"{"crate_dir":"crates/aethereal-chassis-bloomery/guests/calc"}"#)),
        text!("crates/aethereal-chassis-bloomery/guests/calc")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_deploy_crate"), &text!(""), &text!("guests/calc"), ToolStatus::Running),
        text!("Deploying guests/calc")
    );
    assert_eq!(
        describe(&text!("mcp_bloomery_deploy_crate"), &text!(""), &text!("guests/calc"), ToolStatus::Done),
        text!("Deployed guests/calc")
    );
}

#[test]
fn fit_label_shortens_long_paths_from_the_start_preserving_verb_and_filename() {
    use super::fit_label;

    let label = text!("Read crates/aethereal-chassis-bloomery/src/desk/styles.rs");
    assert_eq!(fit_label(&label, 29), text!("Read …/src/desk/styles.rs"));

    let pong = text!("Read crates/aethereal-chassis-bloomery/guests/pong/src/lib.rs");
    assert_eq!(fit_label(&pong, 29), text!("Read …/guests/pong/src/lib.rs"));

    let short = text!("Read crates/desk/view.rs");
    assert_eq!(fit_label(&short, 29), short);
}

#[test]
fn internal_agent_harness_paths_summarize_cleanly_without_leaking_host_paths() {
    // Catches internal MCP tool schema reads and step output logs polluting the live user step stream.
    assert_eq!(
        describe(
            &text!("read_file"),
            &text!(""),
            &text!("/var/agent/.gemini/antigravity/mcp/bloomery/read_file.json"),
            ToolStatus::Done,
        ),
        text!("Read tool schema"),
    );
    assert_eq!(
        describe(
            &text!("read_file"),
            &text!(""),
            &text!("/var/agent/.gemini/antigravity/brain/abc/.system_generated/steps/9/output.txt"),
            ToolStatus::Running,
        ),
        text!("Reading tool output"),
    );
    assert_eq!(
        describe(&text!("read_file"), &text!(""), &text!("/tmp/run/steps/14/output.txt"), ToolStatus::Done,),
        text!("Read tool output"),
    );
    assert_eq!(
        describe(
            &text!("custom_probe"),
            &text!("Reading /var/agent/.gemini/antigravity/mcp/aethereal/read_file.json"),
            &text!(""),
            ToolStatus::Running,
        ),
        text!("Reading tool schema"),
    );
}
