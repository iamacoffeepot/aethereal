//! End-to-end integration tests for Bloomery's genesis bundles, `GenesisView`, `DeskReactor`, and peer ACP
//! session execution (ADR-0065, ADR-0068, ADR-0069, ADR-0070).
//!
//! Runs the real compiled `.wasm` genesis bundles (`aethereal_bloomery_programs.wasm`, `aethereal_bloomery_views.wasm`,
//! `aethereal_bloomery_reactors.wasm`) inside `Headless` alongside a self-re-exec fake `"agy"` ACP agent speaking real
//! JSON-RPC over stdio and stateless `2026-07-28` MCP over loopback HTTP.

#![cfg(all(feature = "bundled", any(target_os = "linux", target_os = "macos", target_os = "ios")))]
#![allow(
    clippy::disallowed_methods,
    reason = "integration tests re-exec the test binary as a fake ACP agent speaking stdio and loopback HTTP"
)]

use aethereal_acp::protocol::{AgentProfileName as AcpProfileName, SessionUpdate};
use aethereal_acp::{Acp, AcpSettings, AgentProfile};
use aethereal_actor::Answered;
use aethereal_bloomery_acp::{
    AcpSessions, AcpSessionsSettings, AcpStack, AcpStreamEvent, AcpStreamEvents, StreamEvent, SubscribeStream, defaults,
};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, HeadMoved, Journal,
    JournalSettings, Journaled, ReadArtifact, ReadEntries, Ref, Seq, Stage, StagePayload, Staged,
};
use aethereal_bloomery_llm::{SessionFaulted, SessionOpened, TurnCompleted, UserPrompted};
use aethereal_bloomery_program::{DriverSettings, decode};
use aethereal_bloomery_reactor::{QueryView, ReactorSettings, Reactors, View, ViewQueried};
use aethereal_bloomery_tree::archive::{ArchiveEntry, TreeArchive};
use aethereal_bloomery_tree::{Commit, Name, Node, Tree, TreePath};
use aethereal_bloomery_views::{
    DeskId, DeskLife, DeskRequested, DeskSession, DeskSessions, GenesisQuery, GenesisSnapshot, GenesisView,
    MAIN_SOURCE, PickPin, PinTarget, Stroke, TREE_PROGRAMS_KEY, desk_branch,
};
use aethereal_chassis_bloomery::runtime::release::{
    ReleaseVersion, bundled_programs_wasm, bundled_reactors_wasm, bundled_views_wasm, prepare_genesis_from_archive,
};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Budget, Decode, Encode, FixedStr, JsonView, Kind, Str, from_bytes, read_json, text, to_bytes};
use aethereal_math::Vec2;
use aethereal_mcp::Mcp;
use aethereal_process::{Processes, ProcessesSettings};
use aethereal_substrate::harness::{Budget as HarnessBudget, Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tcp::Tcp;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Read as _, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;
use std::{env, fs, process};

const MODE_PREFIX: &str = "bloomery-desk-e2e-agent=";
const AGENT_SESSION: &str = "agy-fake-1";
const MCP_VERSION: &str = "2026-07-28";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FakeMode {
    /// Inspects prompt markup, asks permission with `mcp_bloomery_edit_file`, calls all 4 tree tools over MCP, streams a
    /// chunk, and ends the turn.
    EditWorkspace,
    /// Advertises `oauth-personal` in `initialize` and refuses `session/new` with `-32000`.
    AuthRequired,
}

impl FakeMode {
    const ALL: [Self; 2] = [Self::EditWorkspace, Self::AuthRequired];

    const fn name(self) -> &'static str {
        match self {
            Self::EditWorkspace => "edit-workspace",
            Self::AuthRequired => "auth-required",
        }
    }

    fn token(self) -> String {
        format!("{MODE_PREFIX}{}", self.name())
    }

    fn from_args(args: &[String]) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| args.contains(&mode.token()))
    }

    fn agy_profile(self) -> AgentProfile {
        let Ok(program) = env::current_exe() else {
            panic!("test binary has an executable path");
        };
        let args = vec![
            text!("--exact"),
            text!("fake_agy_agent"),
            text!("--nocapture"),
            text!("--test-threads=1"),
            text!("--quiet"),
            Str::from_owned(self.token()),
        ];

        AgentProfile { program: Str::from_owned(program.display().to_string()), args, ..AgentProfile::agy(None) }
    }
}

/// Self-re-exec entry point for the fake `"agy"` ACP subprocess; no-ops during normal test suite runs.
#[test]
fn fake_agy_agent() {
    let args: Vec<String> = env::args().collect();
    let Some(mode) = FakeMode::from_args(&args) else {
        return;
    };
    serve_acp(io::stdin().lock(), &mut io::stdout(), mode);
    process::exit(0);
}

fn send_frame(out: &mut impl Write, frame: &str) {
    let _ = writeln!(out, "{frame}");
    let _ = out.flush();
}

struct McpEndpoint {
    port: u16,
    authorization: String,
}

fn parse_mcp_endpoint(params: JsonView<'_, '_>) -> McpEndpoint {
    let server = params
        .field("mcpServers")
        .and_then(|servers| servers.elements()?.next())
        .expect("session/new includes bloomery mcp server");
    assert_eq!(server.field("name").and_then(|v| v.text()), Some("bloomery"));
    let url = server.field("url").and_then(|v| v.text()).expect("mcp server url");
    let port: u16 = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/mcp"))
        .and_then(|p| p.parse().ok())
        .expect("loopback mcp url");
    let header = server.field("headers").and_then(|headers| headers.elements()?.next()).expect("authorization header");
    let auth = header.field("value").and_then(|v| v.text()).expect("bearer token");

    McpEndpoint { port, authorization: String::from(auth) }
}

fn post_mcp(endpoint: &McpEndpoint, id: u32, method: &str, tool: Option<&str>, fields: &str) -> (u16, String) {
    let meta = format!(
        r#"{{"io.modelcontextprotocol/protocolVersion":"{MCP_VERSION}","io.modelcontextprotocol/clientCapabilities":{{}}}}"#
    );
    let body = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{{fields}"_meta":{meta}}}}}"#);

    let mut headers = vec![
        ("Authorization", endpoint.authorization.as_str()),
        ("Mcp-Protocol-Version", MCP_VERSION),
        ("Mcp-Method", method),
    ];
    if let Some(tool_name) = tool {
        headers.push(("Mcp-Name", tool_name));
    }

    let mut stream = TcpStream::connect(("127.0.0.1", endpoint.port)).expect("connect to loopback mcp");
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nAccept: application/json, \
         text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        endpoint.port,
        body.len()
    );
    for (name, value) in headers {
        let _ = write!(request, "{name}: {value}\r\n");
    }
    request.push_str("\r\n");
    request.push_str(&body);
    stream.write_all(request.as_bytes()).expect("write mcp request");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read mcp response");
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, payload) = raw.split_once("\r\n\r\n").expect("http response split");
    let status: u16 = head.split(' ').nth(1).and_then(|s| s.parse().ok()).expect("http status");
    let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        unchunk(payload)
    } else {
        String::from(payload)
    };

    (status, body)
}

fn unchunk(mut input: &str) -> String {
    let mut out = String::new();
    while let Some((size_str, rest)) = input.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size_str.trim(), 16) else {
            break;
        };
        if size == 0 || rest.len() < size {
            break;
        }
        out.push_str(&rest[..size]);
        input = rest[size..].trim_start_matches("\r\n");
    }

    out
}

fn serve_acp(mut input: impl BufRead, out: &mut impl Write, mode: FakeMode) {
    let mut endpoint: Option<McpEndpoint> = None;
    let mut line = String::new();
    while input.read_line(&mut line).unwrap_or(0) > 0 {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            line.clear();
            continue;
        }
        let Ok(doc) = read_json(trimmed, &mut Budget::new(1 << 20)) else {
            line.clear();
            continue;
        };
        let root = JsonView::root(&doc);
        let method = root.field("method").and_then(|v| v.text()).unwrap_or_default();
        let id = root.field("id").map_or_else(|| String::from("0"), |v| String::from(v.json().as_str()));

        match method {
            "initialize" => {
                let auth_methods = match mode {
                    FakeMode::EditWorkspace => "[]",
                    FakeMode::AuthRequired => {
                        r#"[{"id":"oauth-personal","name":"Login with Google","description":"Sign in"}]"#
                    }
                };
                send_frame(
                    out,
                    &format!(
                        r#"{{"jsonrpc":"2.0","id":{id},"result":{{"protocolVersion":1,"agentCapabilities":{{"loadSession":false,"promptCapabilities":{{"image":true}},"mcpCapabilities":{{"http":true}}}},"authMethods":{auth_methods}}}}}"#
                    ),
                );
            }
            "session/new" => match mode {
                FakeMode::AuthRequired => {
                    send_frame(
                        out,
                        &format!(
                            r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32000,"message":"Authentication required"}}}}"#
                        ),
                    );
                }
                FakeMode::EditWorkspace => {
                    if let Some(params) = root.field("params") {
                        if params.field("mcpServers").and_then(|servers| servers.elements()?.next()).is_some() {
                            endpoint = Some(parse_mcp_endpoint(params));
                        }
                    }
                    send_frame(
                        out,
                        &format!(
                            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"sessionId":"{AGENT_SESSION}","models":{{"currentModelId":"gemini-live-pro","availableModels":[{{"modelId":"gemini-live-pro","name":"Gemini Live Pro"}},{{"modelId":"claude-live-opus","name":"Claude Live Opus"}}]}} }}}}"#
                        ),
                    );
                }
            },
            "session/prompt" => {
                let mcp = endpoint.as_ref().expect("mcp endpoint configured before prompt");
                handle_edit_prompt(&mut input, out, mcp, root, &id);
            }
            _ => {}
        }
        line.clear();
    }
}

fn handle_edit_prompt(
    input: &mut impl BufRead,
    out: &mut impl Write,
    mcp: &McpEndpoint,
    root: JsonView<'_, '_>,
    id: &str,
) {
    let prompt_text = root
        .field("params")
        .and_then(|p| p.field("prompt"))
        .and_then(|blocks| {
            let mut combined = String::new();
            for block in blocks.elements()? {
                if let Some(t) = block.field("text").and_then(|v| v.text()) {
                    combined.push_str(t);
                }
            }
            Some(combined)
        })
        .unwrap_or_default();
    assert!(prompt_text.contains("Update the greeting"), "missing prompt prose: {prompt_text}");
    assert!(prompt_text.contains("[Viewport markup]"), "missing markup section: {prompt_text}");
    assert!(prompt_text.contains("Pin :pin_1: at (120, 240)"), "missing pin: {prompt_text}");
    assert!(prompt_text.contains("Box (Forge Amber)"), "missing box stroke: {prompt_text}");

    let (status, list_body) = post_mcp(mcp, 1, "tools/list", None, "");
    assert_eq!(status, 200, "tools/list status: {list_body}");
    // Catches a tool offered to the agent that the session's system prompt, sent ahead of the first prompt, never
    // tells it of, as `manage_board` once was.
    for tool in [
        "list_tree",
        "search_tree",
        "read_file",
        "edit_file",
        "diff_trees",
        "submit_patch",
        "inspect_screen",
        "test_screen",
        "read_diagnostics",
        "read_history",
        "describe_sabi_base",
        "manage_board",
        "manage_agents",
        "manage_git_links",
    ] {
        assert!(list_body.contains(tool), "tools/list missing {tool}: {list_body}");
        assert!(prompt_text.contains(&format!("`{tool}`")), "the system prompt never names {tool}: {prompt_text}");
    }

    send_frame(
        out,
        &format!(
            r#"{{"jsonrpc":"2.0","id":77,"method":"session/request_permission","params":{{"sessionId":"{AGENT_SESSION}","toolCall":{{"toolCallId":"call-edit-1","name":"mcp_bloomery_edit_file","title":"Run mcp_bloomery_edit_file"}},"options":[{{"optionId":"allow_once","name":"Allow once","kind":"allow_once"}},{{"optionId":"reject_once","name":"Reject","kind":"reject_once"}}]}}}}"#
        ),
    );
    let mut reply_line = String::new();
    input.read_line(&mut reply_line).expect("permission reply");
    assert!(reply_line.contains("allow_once"), "expected allow_once for mcp_bloomery_edit_file: {reply_line}");

    let (s_list, b_list) = post_mcp(
        mcp,
        2,
        "tools/call",
        Some("list_tree"),
        r#""name":"list_tree","arguments":{"path":null,"recursive":true},"#,
    );
    assert_eq!(s_list, 200, "list_tree failed: {b_list}");
    assert!(b_list.contains("note.txt"), "list_tree missing note.txt: {b_list}");

    let (s_read, b_read) =
        post_mcp(mcp, 3, "tools/call", Some("read_file"), r#""name":"read_file","arguments":{"path":"note.txt"},"#);
    assert_eq!(s_read, 200, "read_file failed: {b_read}");
    assert!(b_read.contains("hello before"), "read_file unexpected body: {b_read}");

    let (s_edit, b_edit) = post_mcp(
        mcp,
        4,
        "tools/call",
        Some("edit_file"),
        r#""name":"edit_file","arguments":{"path":"note.txt","edit":{"Write":{"content":"hello after\n"}}},"#,
    );
    assert_eq!(s_edit, 200, "edit_file failed: {b_edit}");

    let (s_diff, b_diff) = post_mcp(mcp, 5, "tools/call", Some("diff_trees"), r#""name":"diff_trees","arguments":{},"#);
    assert_eq!(s_diff, 200, "diff_trees failed: {b_diff}");
    assert!(b_diff.contains("note.txt"), "diff_trees missing note.txt: {b_diff}");

    send_frame(
        out,
        &format!(
            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{AGENT_SESSION}","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Updated note.txt"}}}}}}}}"#
        ),
    );
    send_frame(out, &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"stopReason":"end_turn"}}}}"#));
}

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let root = env::temp_dir().join(format!("bloomery-desk-e2e-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create test temp dir");

        Self(root)
    }

    fn journal_settings(&self) -> JournalSettings {
        JournalSettings {
            root: self.0.join("journal").display().to_string(),
            most_artifact_bytes: 16 << 20,
            most_batch_events: 64,
            most_read_entries: 64,
            ..JournalSettings::default()
        }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_harness(dir: &TestDir, mode: FakeMode) -> Result<Harness<Headless>, Unheard> {
    let driver = DriverSettings { most_concurrent_runs: 4, memory_limit_bytes: 64 << 20, ..DriverSettings::default() };
    let reactors = ReactorSettings {
        view_fuel_limit: 500_000_000,
        view_memory_limit_bytes: 64 << 20,
        reactor_fuel_limit: 500_000_000,
        reactor_memory_limit_bytes: 64 << 20,
        ..ReactorSettings::default()
    };
    let agy_name = AcpProfileName::parse(Str::from_static("agy")).expect("valid agy profile name");
    let acp_settings = AcpSettings::default().with_profile(agy_name, mode.agy_profile());

    // Compiles the bundled `reactors` and `programs` WASM modules back-to-back inside a single wait while running
    // alongside other Wasmtime tests on loaded CI runners, so give the harness headroom above the 30s default.
    Ok(Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 20, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .root_by::<aethereal_chassis_bloomery::host::NativeJournal>(dir.journal_settings())
            .root_by::<aethereal_chassis_bloomery::host::NativeDriver>(driver)
            .root_by::<aethereal_chassis_bloomery::host::NativeReactors>(reactors)
            .root::<Tcp>()
            .root_with::<Processes>(ProcessesSettings { kill_after_millis: 30_000 })
            .root_with::<Acp>(acp_settings)
            .root::<Mcp>()
            .root_by::<aethereal_chassis_bloomery::host::NativeAcpSessions>(AcpSessionsSettings::default())
            .root_with::<AcpStack>(defaults()),
    )?
    .with_budget(HarnessBudget::Real(Duration::from_secs(90))))
}

fn journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("journal answered GetHead");
    };

    Ok(head)
}

fn commit_batch(harness: &mut Harness<Headless>, batch: &Batch) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    loop {
        let expect_head = journal_head(harness)?;
        let bytes = harness.put(to_bytes(batch)?)?;
        let asked = harness.ask(journal, &Append { expect_head, batch: bytes })?;
        let Answered::Yes(appended) = harness.answer(asked)? else {
            panic!("journal answered Append");
        };
        match appended {
            Appended::Committed { first, .. } => return Ok(first),
            Appended::HeadMoved { .. } => {}
            other => panic!("unexpected Append reply: {other:?}"),
        }
    }
}

fn append_event<K: Kind + Encode<Journaled>>(harness: &mut Harness<Headless>, event: &K) -> Result<Seq, Unheard> {
    let mut batch = Batch::new();
    batch.event(event, Cause::Seed)?;

    commit_batch(harness, &batch)
}

fn read_all_entries(harness: &mut Harness<Headless>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let mut entries: Vec<Entry> = Vec::new();
    loop {
        let since = entries.last().map_or(Seq::ZERO, |entry| entry.seq);
        let asked = harness.ask(journal, &ReadEntries { since, limit: 64 })?;
        let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
            panic!("journal read entries");
        };
        let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
        let page = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 24))?;
        if page.is_empty() {
            return Ok(entries);
        }
        entries.extend(page);
    }
}

fn read_artifact<K: Kind + Decode<Journaled>>(
    harness: &mut Harness<Headless>,
    reference: Ref<K>,
) -> Result<K, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
        panic!("artifact found for {reference:?}");
    };
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(decode::<K>(&bytes)?)
}

fn query_genesis(harness: &mut Harness<Headless>, asked: &GenesisQuery) -> Result<Option<GenesisSnapshot>, Unheard> {
    let reactors = harness.root::<Reactors>();
    let query = harness.put(to_bytes(asked)?)?;
    let asked = harness.ask(reactors, &QueryView { view: GenesisView::NAME, query })?;
    let Answered::Yes(ViewQueried::Answer { payload, .. }) = harness.answer(asked)? else {
        return Ok(None);
    };
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(Some(from_bytes::<GenesisSnapshot>(&bytes, &mut Budget::new(1 << 20))?))
}

fn seed_genesis(harness: &mut Harness<Headless>) -> Result<Ref<Commit>, Unheard> {
    let mut archive = TreeArchive::new();
    archive
        .entries
        .insert(TreePath::parse("note.txt").expect("valid path"), ArchiveEntry::File(b"hello before\n".to_vec()));
    let mut programs = BTreeMap::new();
    programs.insert(
        FixedStr::<64>::try_from(TREE_PROGRAMS_KEY).expect("valid programs key"),
        bundled_programs_wasm().expect("bundled programs wasm").to_vec(),
    );
    let prepared = prepare_genesis_from_archive(
        &archive,
        ReleaseVersion::current(),
        &programs,
        &BTreeMap::new(),
        bundled_views_wasm(),
        bundled_reactors_wasm(),
        1_000,
    )
    .expect("prepare genesis");

    let journal = harness.root::<Journal>();
    for blob in &prepared.blobs {
        let payload = harness.put(blob.bytes.clone())?;
        let asked = harness.ask(journal, &Stage { payload: StagePayload::Bytes(payload) })?;
        let Answered::Yes(Staged::Stored { .. }) = harness.answer(asked)? else {
            panic!("stage genesis blob");
        };
    }
    commit_batch(harness, &prepared.batch)?;

    // Wait until Reactors loads the genesis ReactorSet and GenesisView folds the initial heads.
    let ready = harness.wait_until(|harness| {
        let Some(snapshot) = query_genesis(harness, &GenesisQuery::Current)? else {
            return Ok(None);
        };
        let is_released = snapshot.release.is_some();
        let is_at_genesis = snapshot.main_source == Some(prepared.commit);

        Ok((is_released && is_at_genesis).then_some(()))
    });
    assert!(ready.is_ok(), "GenesisView did not become ready after genesis commit: {ready:?}");

    Ok(prepared.commit)
}

#[test]
fn desk_request_runs_acp_agent_tools_and_commits_to_its_feature_branch_not_engine_main() -> Result<(), Unheard> {
    // Catches a desk turn committed onto `engine/main` directly, so the canonical source changes with no merge and
    // drifts from what is deployed; a session that opens without its feature branch; and a branch commit parented
    // elsewhere than where the session began.
    let dir = TestDir::new("edit");
    let mut harness = build_harness(&dir, FakeMode::EditWorkspace)?;
    let genesis_commit = seed_genesis(&mut harness)?;

    let desk = DeskSession::first(DeskId(text!("desk")));
    let session_1 = desk.id().expect("a desk session's id");
    let listener = harness.protocol::<AcpStreamEvents>();
    let acp_sessions = harness.root::<AcpSessions>();
    harness.tell(acp_sessions, &SubscribeStream { session: session_1.clone(), listener })?;

    append_event(
        &mut harness,
        &DeskRequested {
            session: desk,
            text: Str::from_static("Update the greeting in note.txt"),
            viewport: Vec2::new(1280.0, 800.0),
            strokes: vec![Stroke::Box { ink: 3, start: Vec2::new(10.0, 20.0), end: Vec2::new(100.0, 80.0) }],
            pins: vec![PickPin {
                id: 1,
                label: Str::from_static(":pin_1:"),
                at: Vec2::new(120.0, 240.0),
                target: PinTarget::Spot,
            }],
            media: Vec::new(),
            pin_sources: Vec::new(),
            pin_viewers: Vec::new(),
        },
    )?;

    loop {
        let AcpStreamEvent { session, event } = harness.heard::<AcpStreamEvent>()?;
        if let StreamEvent::StderrLine(ref line) = event {
            panic!("fake_agy stderr: {line}");
        }
        if session == session_1 {
            if let StreamEvent::Update(SessionUpdate::AgentMessageChunk { text, .. }) = event {
                if text.as_str().contains("Updated note.txt") {
                    break;
                }
            }
        }
    }

    let branch = desk_branch(&session_1).expect("a desk session has a feature branch");
    let branch_moves = |entries: &[Entry]| -> Vec<Ref<Commit>> {
        entries
            .iter()
            .filter(|e| e.kind_key == HeadMoved::KEY)
            .filter_map(|e| decode::<HeadMoved>(&e.payload).ok())
            .filter(|moved| moved.symbol == branch.symbol())
            .filter_map(|moved| moved.to.typed::<Commit>())
            .collect()
    };
    let edited = harness.wait_until(|harness| {
        let moves = branch_moves(&read_all_entries(harness)?);
        Ok(moves.last().copied().filter(|commit| *commit != genesis_commit))
    });
    let edited = edited.expect("DeskReactor committed the turn to the session's feature branch");

    let commit = read_artifact::<Commit>(&mut harness, edited)?;
    assert_eq!(commit.parents, vec![genesis_commit], "the branch's commit must parent on where the session began");

    let tree = read_artifact::<Tree>(&mut harness, commit.tree)?;
    let note_name = Name::parse("note.txt").expect("valid tree name");
    let Some(Node::File(blob)) = tree.get(&note_name).cloned() else {
        panic!("note.txt missing from the feature branch's tree");
    };
    let blob_val = read_artifact::<Blob>(&mut harness, blob)?;
    assert_eq!(blob_val.0.as_slice(), b"hello after\n");
    let main = query_genesis(&mut harness, &GenesisQuery::Current)?.and_then(|snapshot| snapshot.main_source);
    assert_eq!(main, Some(genesis_commit), "engine/main stays where genesis put it");

    let entries = read_all_entries(&mut harness)?;
    let opened: Vec<SessionOpened> = entries
        .iter()
        .filter(|e| e.kind_key == SessionOpened::KEY)
        .filter_map(|e| decode::<SessionOpened>(&e.payload).ok())
        .collect();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].session, session_1);

    let prompted: Vec<UserPrompted> = entries
        .iter()
        .filter(|e| e.kind_key == UserPrompted::KEY)
        .filter_map(|e| decode::<UserPrompted>(&e.payload).ok())
        .collect();
    assert_eq!(prompted.len(), 1);
    assert!(prompted[0].content.as_str().contains("[Viewport markup]"));

    let completed_count = entries
        .iter()
        .filter(|e| e.kind_key == TurnCompleted::KEY)
        .filter_map(|e| decode::<TurnCompleted>(&e.payload).ok())
        .count();
    assert_eq!(completed_count, 1);

    let main_move_count = entries
        .iter()
        .filter(|e| e.kind_key == HeadMoved::KEY)
        .filter_map(|e| decode::<HeadMoved>(&e.payload).ok())
        .filter(|moved| moved.symbol == MAIN_SOURCE.symbol())
        .count();
    assert_eq!(main_move_count, 1, "engine/main moved at genesis alone, never by a desk turn");
    assert_eq!(branch_moves(&entries), [genesis_commit, edited], "the branch began at engine/main, then took the turn");

    Ok(())
}

#[test]
fn desk_auth_required_faults_session_and_next_request_opens_fresh_session() -> Result<(), Unheard> {
    let dir = TestDir::new("auth");
    let mut harness = build_harness(&dir, FakeMode::AuthRequired)?;
    let _genesis_commit = seed_genesis(&mut harness)?;

    let desk = DeskId(text!("desk"));
    let first = DeskSession::first(desk.clone());
    let session_1 = first.id().expect("a desk session's id");
    let listener = harness.protocol::<AcpStreamEvents>();
    let acp_sessions = harness.root::<AcpSessions>();
    harness.tell(acp_sessions, &SubscribeStream { session: session_1.clone(), listener })?;

    append_event(
        &mut harness,
        &DeskRequested {
            session: first.clone(),
            text: Str::from_static("First prompt before login"),
            viewport: Vec2::new(1280.0, 800.0),
            strokes: Vec::new(),
            pins: Vec::new(),
            media: Vec::new(),
            pin_sources: Vec::new(),
            pin_viewers: Vec::new(),
        },
    )?;

    loop {
        let AcpStreamEvent { session, event } = harness.heard::<AcpStreamEvent>()?;
        if session == session_1 {
            if let StreamEvent::AuthRequired { methods, .. } = event {
                if methods.iter().any(|m| m.id.as_str() == "oauth-personal") {
                    break;
                }
            }
        }
    }

    let ended_first = DeskSessions { last: first, life: DeskLife::Ended };
    let faulted_first = harness.wait_until(|harness| {
        let told = query_genesis(harness, &GenesisQuery::ForDesk(desk.clone()))?.and_then(|snapshot| snapshot.desk);

        Ok(told.filter(|told| *told == ended_first))
    });
    let second = faulted_first.expect("GenesisView marks the desk's faulted session ended").next_request();
    assert_eq!(second.generation, 2, "a desk whose session ended asks its next");
    let session_2 = second.id().expect("a desk session's id");

    // The desk asking again after its session faulted names its second session, which `DeskReactor` opens.
    append_event(
        &mut harness,
        &DeskRequested {
            session: second,
            text: Str::from_static("Second prompt after login"),
            viewport: Vec2::new(1280.0, 800.0),
            strokes: Vec::new(),
            pins: Vec::new(),
            media: Vec::new(),
            pin_sources: Vec::new(),
            pin_viewers: Vec::new(),
        },
    )?;

    let opened_second = harness.wait_until(|harness| {
        let entries = read_all_entries(harness)?;
        let has_second = entries
            .iter()
            .filter(|e| e.kind_key == SessionOpened::KEY)
            .filter_map(|e| decode::<SessionOpened>(&e.payload).ok())
            .any(|opened| opened.session == session_2);
        let has_first_fault = entries
            .iter()
            .filter(|e| e.kind_key == SessionFaulted::KEY)
            .filter_map(|e| decode::<SessionFaulted>(&e.payload).ok())
            .any(|faulted| faulted.session == session_1);

        Ok((has_second && has_first_fault).then_some(()))
    });
    assert!(
        opened_second.is_ok(),
        "DeskReactor did not open the desk's second session after its first faulted: {opened_second:?}"
    );

    Ok(())
}

#[test]
fn desk_query_profile_models_discovers_live_acp_catalog() -> Result<(), Unheard> {
    use aethereal_bloomery_acp::{ProfileModels, QueryProfileModels};
    use aethereal_bloomery_llm::{AgentProfileName, ModelId};

    let dir = TestDir::new("probe_models");
    let mut harness = build_harness(&dir, FakeMode::EditWorkspace)?;
    let acp_sessions = harness.root::<AcpSessions>();
    let profile = AgentProfileName::parse("agy").map_err(|why| Unheard::Program(format!("{why:?}")))?;

    let asked = harness.ask(acp_sessions, &QueryProfileModels { profile: profile.clone() })?;
    let Answered::Yes(reply) = harness.answer(asked)? else {
        panic!("QueryProfileModels unanswered");
    };

    let expected_pro = ModelId::parse("gemini-live-pro").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let expected_opus = ModelId::parse("claude-live-opus").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    assert_eq!(
        reply,
        ProfileModels::Known {
            profile: profile.clone(),
            current: Some(expected_pro.clone()),
            available: vec![expected_pro.clone(), expected_opus.clone()],
        }
    );

    // Second query returns immediately from AcpSessions's live profile cache without re-opening a subprocess.
    let cached_ask = harness.ask(acp_sessions, &QueryProfileModels { profile: profile.clone() })?;
    harness.settle();
    assert_eq!(
        harness.answer(cached_ask)?,
        Answered::Yes(ProfileModels::Known {
            profile,
            current: Some(expected_pro.clone()),
            available: vec![expected_pro, expected_opus],
        })
    );

    Ok(())
}
