use super::{Made, bootstrap, command, spec, volumes};
use crate::Bearer;
use crate::sessions::effort::Effort;
use crate::sessions::record::Conversation;
use crate::sessions::settings::SessionsSettings;
use crate::{Label, Variable};

fn settings() -> SessionsSettings {
    SessionsSettings {
        model: String::from("opus"),
        prompt: String::from("You run in a container."),
        label: String::from("hub"),
        labels: vec![String::from("aethereal.test=1")],
        hub_url: String::from("http://172.17.0.1:8893/mcp"),
        git_url: String::from("http://172.17.0.1:8893/git"),
        bootstrap_secs: 300,
        ..SessionsSettings::default()
    }
}

#[test]
fn a_session_s_container_is_written_from_the_settings_and_the_session_alone() {
    // Tripwire: the create body of session 7's second run, which resumes Claude's conversation. It binds nothing of
    // the machine but its drop box, as Claude Code is the image's. A limit, a mount, the
    // model, the prompt, the label a list finds it by, or the resume missing from it runs the session unbounded,
    // unfound, on print mode's own model, untold where it is, or as a new conversation; a home or target volume named
    // apart from its session's is a new one each run, where `--resume` finds no conversation and cargo builds the
    // world again; and a cargo home named for the session is a registry fetched again by every session. The bearer
    // reaches its MCP config and git only through the environment, never the command, and the container is on a
    // network of its own, where the owner's port on the loopback is not. The command is Claude Code's alone, its tree
    // readied by the run's bootstrap container before; without the session's number or the repository's URL, it
    // cannot name its branches, and git's credential helper answers nothing when it pushes; and the hub's own
    // variables come after the credential's, so a line of its file never stands in for one.
    let conversation = Conversation::Begun(String::from("0f4c2a9e-5b1d-4e3f-8a7b-6c5d4e3f2a1b"));
    let env = vec![Variable { name: String::from("TOKEN"), value: String::from("t") }];
    let bearer = Bearer([0xab; 16]);
    let drop_box = String::from("/srv/store/drops/7");
    let made = Made { session: 7, run: 2, conversation: &conversation, effort: None, env, bearer, drop_box };
    let Ok(spec) = spec(&settings(), made) else {
        panic!("the settings' labels are labels");
    };
    let body = spec.body();
    let expected = [
        r#"{"Image":"aethereal-session","User":"1000:1000","WorkingDir":"/session/home","#,
        r#""Cmd":["/usr/bin/claude","-p","#,
        r#""--input-format","stream-json","--output-format","stream-json","#,
        r#""--verbose","--model","opus","--dangerously-skip-permissions","#,
        r#""--append-system-prompt","You run in a container.","#,
        r#""--resume","0f4c2a9e-5b1d-4e3f-8a7b-6c5d4e3f2a1b","--mcp-config","#,
        r#""{\"mcpServers\":{\"aethereal\":{\"type\":\"http\",\"url\":\"http://172.17.0.1:8893/mcp\","#,
        r#"\"headers\":{\"Authorization\":\"Bearer ${AETHEREAL_HUB_BEARER}\"}}}}"],"#,
        r#""Env":["HOME=/session/home","CARGO_HOME=/session/cargo","CARGO_TARGET_DIR=/session/target","TOKEN=t","#,
        r#""AETHEREAL_SESSION=7","AETHEREAL_GIT_URL=http://172.17.0.1:8893/git","#,
        &format!(r#""AETHEREAL_HUB_BEARER={}","#, bearer.hex()),
        r#""RUSTC_WRAPPER=/usr/local/bin/sccache","SCCACHE_WEBDAV_ENDPOINT=http://172.17.0.1:8893/sccache","#,
        r#""SCCACHE_WEBDAV_DISABLE_CREATE_DIR=true","CARGO_INCREMENTAL=0"],"#,
        r#""Labels":{"aethereal.sessions":"hub","aethereal.test":"1","aethereal.session":"7"},"#,
        r#""OpenStdin":true,"StdinOnce":false,"AttachStdin":true,"AttachStdout":true,"AttachStderr":true,"Tty":false,"#,
        r#""HostConfig":{"NetworkMode":"bridge","NanoCpus":4000000000,"Memory":8589934592,"Mounts":["#,
        r#"{"Type":"bind","Source":"/srv/store/drops/7","Target":"/session/drop","ReadOnly":false},"#,
        r#"{"Type":"volume","Source":"aethereal-session-hub-7","Target":"/session/home","ReadOnly":false},"#,
        r#"{"Type":"volume","Source":"aethereal-session-hub-7-target","Target":"/session/target","ReadOnly":false},"#,
        r#"{"Type":"volume","Source":"aethereal-cargo-hub","Target":"/session/cargo","ReadOnly":false}]}}"#,
    ]
    .concat();
    assert_eq!(body.as_deref(), Ok(expected.as_str()));
    assert_eq!(spec.name, "aethereal-session-hub-7-2");
}

#[test]
fn a_session_s_bootstrap_container_is_given_only_what_its_start_script_needs() {
    // Tripwire: the create body of session 7's second run's bootstrap container. Its command is the start script
    // alone, which exits, so nothing of Claude Code runs in it; it is given the session's number, the repository's URL,
    // the steps' limit, and its bearer, which its git presents, in its environment, never the command, and never the
    // credential, which nothing in it needs, nor the drop box or a volume but the home, the one place it readies. Its
    // stdin is closed, as nothing is written to it; it runs as the session's user, on its network of its own, within
    // the limits; and it carries the bootstrap label, its run, beside every container's, by which a hub that starts
    // again tells it from the session's Claude Code container, which its name never is.
    let bearer = Bearer([0xcd; 16]);
    let Ok(spec) = bootstrap(&settings(), 7, 2, bearer) else {
        panic!("the settings' labels are labels");
    };
    let body = spec.body();
    let expected = [
        r#"{"Image":"aethereal-session","User":"1000:1000","WorkingDir":"/session/home","#,
        r#""Cmd":["/usr/local/bin/aethereal-session-start"],"#,
        r#""Env":["HOME=/session/home","AETHEREAL_SESSION=7","AETHEREAL_GIT_URL=http://172.17.0.1:8893/git","#,
        r#""AETHEREAL_BOOTSTRAP_SECS=300","#,
        &format!(r#""AETHEREAL_HUB_BEARER={}"],"#, bearer.hex()),
        r#""Labels":{"aethereal.sessions":"hub","aethereal.test":"1","aethereal.session":"7","aethereal.bootstrap":"2"},"#,
        r#""OpenStdin":false,"StdinOnce":false,"AttachStdin":false,"AttachStdout":true,"AttachStderr":true,"Tty":false,"#,
        r#""HostConfig":{"NetworkMode":"bridge","NanoCpus":4000000000,"Memory":8589934592,"Mounts":["#,
        r#"{"Type":"volume","Source":"aethereal-session-hub-7","Target":"/session/home","ReadOnly":false}]}}"#,
    ]
    .concat();
    assert_eq!(body.as_deref(), Ok(expected.as_str()));
    assert_eq!(spec.name, "aethereal-session-hub-7-2-bootstrap");
}

#[test]
fn a_session_s_own_volumes_carry_its_number_and_the_shared_cargo_home_the_hub_s_labels_alone() {
    // Catches the shared cargo home labelled for the session that made it first, so it reads as that session's and
    // is taken with it, and a session's own volume made without its number, which nothing finds it by.
    let Ok(volumes) = volumes(&settings(), 7) else {
        panic!("the settings' labels are labels, and its label names a volume");
    };
    let hub = [("aethereal.sessions", "hub"), ("aethereal.test", "1")];
    let session = [("aethereal.sessions", "hub"), ("aethereal.test", "1"), ("aethereal.session", "7")];
    let labelled = |pairs: &[(&str, &str)]| -> Vec<Label> {
        pairs.iter().map(|(key, value)| Label { key: String::from(*key), value: String::from(*value) }).collect()
    };
    let made: Vec<(&str, &[Label])> =
        volumes.iter().map(|volume| (volume.name.as_str(), volume.labels.as_slice())).collect();

    let own = labelled(&session);
    let shared = labelled(&hub);
    let expected: [(&str, &[Label]); 3] =
        [("aethereal-session-hub-7", &own), ("aethereal-session-hub-7-target", &own), ("aethereal-cargo-hub", &shared)];
    assert_eq!(made, expected);
}

#[test]
fn empty_sccache_url_omits_sccache_environment_variables() {
    // Catches an empty `sccache_url` still enabling `RUSTC_WRAPPER` or leaking `SCCACHE_WEBDAV_*` into containers.
    let mut disabled = settings();
    disabled.sccache_url = String::new();
    let Ok(container) = spec(
        &disabled,
        Made {
            session: 7,
            run: 2,
            conversation: &Conversation::Begun(String::from("0f4c2a9e-5b1d-4e3f-8a7b-6c5d4e3f2a1b")),
            effort: None,
            env: Vec::new(),
            bearer: Bearer([0xab; 16]),
            drop_box: String::from("/srv/store/drops/7"),
        },
    ) else {
        panic!("spec builds with sccache disabled");
    };
    let body = container.body().expect("container body serializes");
    assert!(!body.contains("RUSTC_WRAPPER"), "RUSTC_WRAPPER must be omitted when sccache_url is empty: {body}");
    assert!(!body.contains("SCCACHE_WEBDAV_"), "SCCACHE_WEBDAV_* must be omitted when sccache_url is empty: {body}");
}

#[test]
fn a_session_s_own_effort_wins_over_the_settings_and_neither_leaves_claude_code_its_default() {
    // Catches the settings' effort given over the one a session was opened with, an effort given when neither names
    // one, so Claude Code's own default is overridden by a guess, and one given apart from its flag or spelled
    // otherwise than Claude Code takes it.
    let with = |effort| SessionsSettings { effort, ..settings() };
    let cases = [
        (None, None, None),
        (Some(Effort::High), None, Some("high")),
        (None, Some(Effort::Xhigh), Some("xhigh")),
        (Some(Effort::High), Some(Effort::Low), Some("low")),
        (Some(Effort::Low), Some(Effort::Max), Some("max")),
    ];
    for (settings_effort, session_effort, expected) in cases {
        let words = command(&with(settings_effort), &Conversation::Unbegun, session_effort);
        let at = words.iter().position(|word| word == "--effort");
        let given = at.and_then(|at| words.get(at + 1)).map(String::as_str);
        assert_eq!(given, expected, "settings {settings_effort:?}, session {session_effort:?}: {words:?}");
        let flags = words.iter().filter(|word| *word == "--effort").count();
        assert_eq!(flags, usize::from(expected.is_some()), "{words:?}");
    }
}
