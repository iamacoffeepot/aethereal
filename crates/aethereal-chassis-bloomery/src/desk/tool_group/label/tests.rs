use super::{bare, target_of};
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
