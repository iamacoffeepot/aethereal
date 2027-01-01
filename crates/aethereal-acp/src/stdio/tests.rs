//! End-to-end actor integration tests driving `Acp` -> `AcpConnection` -> `Processes` -> fake Claude `stream-json`
//! subprocess pipes through the real `Acp` protocol and `AcpEvent` stream (ADR-0070).

use super::{
    Acp, AcpConnection, AcpEvent, AcpEvents, AcpSettings, AcpStartError, AgentProfile, AnswerPermission, Cancel, Close,
    DisconnectReason, Initialize, ListProfiles, LoadSession, NewSession, OpenConnection, Opened, ProbeAgent,
    ProbeResult, Prompt, SetSessionConfigOption,
};
use crate::claude::{PERMISSION_ALLOW_ONCE, claude_capabilities};
use crate::machine::PROTOCOL_VERSION;
use crate::protocol::{
    AcpStopReason, AcpUsage, AgentProfileName, ClientCapabilities, ConfigOptionSet, InitializeParams, Initialized,
    LoadSessionParams, McpHeader, McpServer, NewSessionParams, PermissionDecision, PromptContent, PromptOutcome,
    PromptParams, Prompted, SessionOpened, SessionUpdate, SetSessionConfigOptionParams, ToolLoading,
};
use aethereal_actor::{
    ActorRef, Answered, JobId, JobType, Never, Outcome, ServiceFuture, Services, Time, Timer, WallTime,
};
use aethereal_data::{Budget, JsonView, Str, read_json, text};
use aethereal_process::{
    Ends, ExitStatus, Exited, Exiting, Invocation, Launcher, PipeRead, PipeWrite, Processes, ProcessesSettings,
    ReadEnd, Signal, StartError, Starting, Unready, Unwaited, WriteEnd,
};
use aethereal_substrate::harness::{Budget as HarnessBudget, Harness, Steps, Unheard};
use aethereal_substrate::{Clock, Engine, Finish, Jobs, Taken};
use aethereal_tcp::{Interest, Readying};
use core::future::Future;
use core::num::NonZeroUsize;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, IoSlice};
use std::sync::{Arc, Mutex};

/// Single-threaded pumped job queue handed to `Engine::set_jobs` so `Processes` jobs run without OS threads.
///
/// The `Jobs` seam requires `Send + Sync`, so incoming submissions and cancellations pass through a `Mutex` drained
/// on the test thread inside `TestHost::run_step`.
struct PumpedJobs {
    // Required by the `Send + Sync` `Jobs` trait seam; only accessed synchronously on the test thread.
    incoming: Mutex<Vec<(JobId, JobType, Taken)>>,
    // Required by the `Send + Sync` `Jobs` trait seam; only accessed synchronously on the test thread.
    cancelled: Mutex<Vec<JobId>>,
}

struct PendingJob {
    id: JobId,
    future: Pin<Box<dyn Future<Output = Outcome>>>,
    finish: Option<Finish>,
}

impl PumpedJobs {
    fn new() -> Self {
        Self { incoming: Mutex::new(Vec::new()), cancelled: Mutex::new(Vec::new()) }
    }

    fn take_incoming(&self) -> Vec<(JobId, JobType, Taken)> {
        self.incoming.lock().map(|mut guard| std::mem::take(&mut *guard)).unwrap_or_default()
    }

    fn take_cancelled(&self) -> Vec<JobId> {
        self.cancelled.lock().map(|mut guard| std::mem::take(&mut *guard)).unwrap_or_default()
    }
}

impl Jobs for PumpedJobs {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        if let Ok(mut guard) = self.incoming.lock() {
            guard.push((id, of, job));
        }
    }

    fn most(&self) -> usize {
        usize::MAX
    }

    fn stop(&self, id: JobId) {
        if let Ok(mut guard) = self.cancelled.lock() {
            guard.push(id);
        }
    }
}

/// Zero-cost monotonic test clock for `TestHost`.
struct FixedClock;

impl Clock for FixedClock {
    fn nanos(&self) -> u64 {
        0
    }
}

/// Minimal in-process host stepping `Engine` and driving queued `Processes` futures on the test thread.
struct TestHost {
    engine: Engine,
    jobs: Arc<PumpedJobs>,
    services: Arc<Services>,
    timer: Arc<dyn Timer>,
    active: Vec<PendingJob>,
}

impl TestHost {
    fn pump_jobs(&mut self) {
        let cancelled = self.jobs.take_cancelled();
        if !cancelled.is_empty() {
            self.active.retain(|job| !cancelled.contains(&job.id));
        }
        for (id, of, taken) in self.jobs.take_incoming() {
            let Taken { bytes, lent, limit, finish } = taken;
            let future = of.drive(bytes, lent, limit, Arc::clone(&self.timer), Arc::clone(&self.services));
            self.active.push(PendingJob { id, future, finish: Some(finish) });
        }
        let mut remaining = Vec::new();
        let mut cx = Context::from_waker(Waker::noop());
        for mut job in self.active.drain(..) {
            match job.future.as_mut().poll(&mut cx) {
                Poll::Ready(outcome) => {
                    if let Some(finish) = job.finish.take() {
                        finish.done(outcome);
                    }
                }
                Poll::Pending => remaining.push(job),
            }
        }
        self.active = remaining;
    }
}

impl Steps for TestHost {
    const BUDGET: HarnessBudget = HarnessBudget::Steps(1 << 12);

    fn engine(&mut self) -> &mut Engine {
        &mut self.engine
    }

    fn run_step(&mut self) {
        self.pump_jobs();
        self.engine.bring();
        self.engine.step(Time::ZERO, WallTime::ZERO, &FixedClock);
        self.pump_jobs();
    }
}

/// One simulated Claude CLI subprocess behind `FakeClaudeLauncher`.
struct FakeClaudeProcess {
    stdout: VecDeque<u8>,
    stderr: VecDeque<u8>,
    stdin_buf: Vec<u8>,
    session_id: String,
    active_prompt: bool,
    exited: Option<ExitStatus>,
}

impl FakeClaudeProcess {
    fn new(invocation: &Invocation) -> Self {
        let session_id = flag_value(&invocation.args, "--session-id")
            .or_else(|| flag_value(&invocation.args, "--resume"))
            .unwrap_or_else(|| "probe-session".to_owned());
        let args_joined: Vec<&str> = invocation.args.iter().map(Str::as_str).collect();
        let cwd = invocation.working_dir.as_deref().unwrap_or("");
        let banner = format!("spawn cwd={cwd} args={}\n", args_joined.join(" "));
        let mut stderr = VecDeque::new();
        stderr.extend(banner.as_bytes());

        Self { stdout: VecDeque::new(), stderr, stdin_buf: Vec::new(), session_id, active_prompt: false, exited: None }
    }

    fn push_stdout(&mut self, line: &str) {
        self.stdout.extend(line.as_bytes());
        self.stdout.push_back(b'\n');
    }

    fn on_stdin_bytes(&mut self, bytes: &[u8]) {
        self.stdin_buf.extend_from_slice(bytes);
        while let Some(pos) = self.stdin_buf.iter().position(|b| *b == b'\n') {
            let line_bytes: Vec<u8> = self.stdin_buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes).trim().to_owned();
            if !line.is_empty() {
                self.handle_line(&line);
            }
        }
    }

    fn handle_line(&mut self, line: &str) {
        let Ok(tree) = read_json(line, &mut Budget::for_json(line)) else {
            return;
        };
        let root = JsonView::root(&tree);
        let Some(frame_type) = root.field("type").and_then(|v| v.text()) else {
            return;
        };
        match frame_type {
            "control_request" => self.handle_control_request(root),
            "control_response" => self.handle_control_response(root),
            "user" => self.handle_user_prompt(root),
            _ => {}
        }
    }

    fn handle_control_request(&mut self, root: JsonView<'_, '_>) {
        let rid = root.field("request_id").and_then(|v| v.text()).unwrap_or("r0").to_owned();
        let subtype = root.field("request").and_then(|req| req.field("subtype")).and_then(|v| v.text()).unwrap_or("");
        match subtype {
            "initialize" => {
                let resp = format!(
                    r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{rid}","response":{{"models":[{{"value":"default","resolvedModel":"claude-opus-5-6"}},{{"value":"opus"}},{{"value":"sonnet"}}],"current_permission_mode":"default"}}}}}}"#
                );
                self.push_stdout(&resp);
            }
            "set_model" | "set_permission_mode" | "set_max_thinking_tokens" => {
                let resp = format!(
                    r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{rid}","response":{{}}}}}}"#
                );
                self.push_stdout(&resp);
            }
            "interrupt" => {
                let resp = format!(
                    r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{rid}","response":{{"still_queued":false}}}}}}"#
                );
                self.push_stdout(&resp);
                if self.active_prompt {
                    self.active_prompt = false;
                    let sid = self.session_id.clone();
                    let aborted = format!(
                        r#"{{"type":"result","subtype":"error_during_execution","is_error":true,"session_id":"{sid}","errors":["Request aborted"]}}"#
                    );
                    self.push_stdout(&aborted);
                }
            }
            _ => {
                let resp = format!(
                    r#"{{"type":"control_response","response":{{"subtype":"error","request_id":"{rid}","error":"unsupported"}}}}"#
                );
                self.push_stdout(&resp);
            }
        }
    }

    fn handle_user_prompt(&mut self, root: JsonView<'_, '_>) {
        let prompt_text = root
            .field("message")
            .and_then(|m| m.field("content"))
            .and_then(|c| c.elements())
            .and_then(|mut elems| elems.next())
            .and_then(|first| first.field("text"))
            .and_then(|t| t.text())
            .unwrap_or("")
            .to_owned();
        let sid = self.session_id.clone();
        self.active_prompt = true;
        self.push_stdout(&format!(
            r#"{{"type":"system","subtype":"init","session_id":"{sid}","model":"claude-opus-5-6","tools":[],"mcp_servers":[]}}"#
        ));
        if prompt_text == "wait_for_cancel" {
            self.push_stdout(r#"{"type":"stream_event","event":{"type":"message_start"}}"#);
            self.push_stdout(&format!(
                r#"{{"type":"stream_event","session_id":"{sid}","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"working..."}}}}}}"#
            ));
            return;
        }
        if prompt_text == "use_tool" {
            self.push_stdout(r#"{"type":"stream_event","event":{"type":"message_start"}}"#);
            self.push_stdout(&format!(
                r#"{{"type":"stream_event","session_id":"{sid}","event":{{"type":"content_block_delta","delta":{{"type":"thinking_delta","thinking":"checking file"}}}}}}"#
            ));
            self.push_stdout(&format!(
                r#"{{"type":"assistant","session_id":"{sid}","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"call_42","name":"mcp__bloomery__read_file","input":{{"path":"src/lib.rs"}}}}]}}}}"#
            ));
            self.push_stdout(
                r#"{"type":"control_request","request_id":"perm_42","request":{"subtype":"can_use_tool","tool_name":"mcp__bloomery__read_file","tool_use_id":"call_42","input":{"path":"src/lib.rs"}}}"#,
            );
            return;
        }
        self.push_stdout(r#"{"type":"stream_event","event":{"type":"message_start"}}"#);
        self.push_stdout(&format!(
            r#"{{"type":"stream_event","session_id":"{sid}","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"resumed ok"}}}}}}"#
        ));
        self.push_stdout(&format!(
            r#"{{"type":"assistant","session_id":"{sid}","message":{{"role":"assistant","content":[{{"type":"text","text":"resumed ok"}}]}}}}"#
        ));
        self.active_prompt = false;
        self.push_stdout(&format!(
            r#"{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","session_id":"{sid}","usage":{{"input_tokens":5,"output_tokens":3,"cache_read_input_tokens":2,"cache_creation_input_tokens":1,"output_tokens_details":{{"thinking_tokens":4}}}}}}"#
        ));
    }

    fn handle_control_response(&mut self, root: JsonView<'_, '_>) {
        let behavior = root
            .field("response")
            .and_then(|r| r.field("response"))
            .and_then(|inner| inner.field("behavior"))
            .and_then(|b| b.text())
            .unwrap_or("deny");
        let sid = self.session_id.clone();
        let is_error = behavior != "allow";
        let content = if is_error {
            "denied"
        } else {
            "file contents"
        };
        self.push_stdout(&format!(
            r#"{{"type":"user","session_id":"{sid}","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"call_42","is_error":{is_error},"content":"{content}"}}]}}}}"#
        ));
        self.push_stdout(r#"{"type":"stream_event","event":{"type":"message_start"}}"#);
        self.push_stdout(&format!(
            r#"{{"type":"stream_event","session_id":"{sid}","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"done"}}}}}}"#
        ));
        self.push_stdout(&format!(
            r#"{{"type":"assistant","session_id":"{sid}","message":{{"role":"assistant","content":[{{"type":"text","text":"done"}}]}}}}"#
        ));
        self.active_prompt = false;
        self.push_stdout(&format!(
            r#"{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","session_id":"{sid}","usage":{{"input_tokens":12,"output_tokens":8,"cache_read_input_tokens":3,"cache_creation_input_tokens":1,"output_tokens_details":{{"thinking_tokens":5}}}}}}"#
        ));
    }
}

/// Shared process table behind the `Send + Sync` `Launcher` seam.
struct FakeLauncherState {
    processes: BTreeMap<u64, FakeClaudeProcess>,
}

/// In-memory `Launcher` driving simulated Claude CLI `stream-json` subprocesses with zero threads or OS pipes.
struct FakeClaudeLauncher {
    // Required by the `Send + Sync` `Launcher` trait seam; accessed synchronously on the single test thread.
    state: Arc<Mutex<FakeLauncherState>>,
}

impl FakeClaudeLauncher {
    fn new() -> Self {
        Self { state: Arc::new(Mutex::new(FakeLauncherState { processes: BTreeMap::new() })) }
    }
}

struct FakePipeRead {
    process: u64,
    is_stderr: bool,
    token: u64,
    state: Arc<Mutex<FakeLauncherState>>,
}

impl PipeRead for FakePipeRead {
    fn token(&self) -> u64 {
        self.token
    }

    fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        let Ok(mut guard) = self.state.lock() else {
            return Ok(0);
        };
        let Some(proc_state) = guard.processes.get_mut(&self.process) else {
            return Ok(0);
        };
        let queue = if self.is_stderr {
            &mut proc_state.stderr
        } else {
            &mut proc_state.stdout
        };
        if queue.is_empty() {
            if proc_state.exited.is_some() {
                return Ok(0);
            }
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        let mut written = 0;
        while written < bytes.len() {
            let Some(byte) = queue.pop_front() else {
                break;
            };
            bytes[written] = byte;
            written += 1;
        }

        Ok(written)
    }
}

struct FakePipeWrite {
    process: u64,
    token: u64,
    state: Arc<Mutex<FakeLauncherState>>,
}

impl PipeWrite for FakePipeWrite {
    fn token(&self) -> u64 {
        self.token
    }

    fn write(&self, slices: &[IoSlice<'_>]) -> io::Result<usize> {
        let Ok(mut guard) = self.state.lock() else {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        };
        let Some(proc_state) = guard.processes.get_mut(&self.process) else {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        };
        if proc_state.exited.is_some() {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        let mut total = 0;
        for slice in slices {
            proc_state.on_stdin_bytes(slice);
            total += slice.len();
        }

        Ok(total)
    }
}

struct FakeWait {
    process: u64,
    state: Arc<Mutex<FakeLauncherState>>,
}

impl Future for FakeWait {
    type Output = Result<Exited, Unwaited>;

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Ok(mut guard) = self.state.lock() else {
            return Poll::Ready(Err(Unwaited));
        };
        let Some(proc_state) = guard.processes.get(&self.process) else {
            return Poll::Ready(Err(Unwaited));
        };
        let Some(status) = proc_state.exited else {
            return Poll::Pending;
        };
        guard.processes.remove(&self.process);

        Poll::Ready(Ok(Exited { status, stderr: Str::default() }))
    }
}

struct FakeReady {
    token: u64,
    interest: Interest,
    state: Arc<Mutex<FakeLauncherState>>,
}

impl Future for FakeReady {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if matches!(self.interest, Interest::Writable) {
            return Poll::Ready(());
        }
        let process = self.token >> 2;
        let is_stderr = (self.token & 0b11) == 2;
        let Ok(guard) = self.state.lock() else {
            return Poll::Ready(());
        };
        let Some(proc_state) = guard.processes.get(&process) else {
            return Poll::Ready(());
        };
        let queue = if is_stderr {
            &proc_state.stderr
        } else {
            &proc_state.stdout
        };
        if !queue.is_empty() || proc_state.exited.is_some() {
            return Poll::Ready(());
        }

        Poll::Pending
    }
}

impl Launcher for FakeClaudeLauncher {
    fn start(&self, process: u64, invocation: Invocation) -> Starting<'_> {
        if invocation.program.as_str() == "/nonexistent/claude" {
            return ServiceFuture::ready(Err(StartError::NotFound));
        }
        if let Ok(mut guard) = self.state.lock() {
            guard.processes.insert(process, FakeClaudeProcess::new(&invocation));
        }
        let ends = Ends {
            stdin: Some(WriteEnd::new(Box::new(FakePipeWrite {
                process,
                token: (process << 2) | 1,
                state: Arc::clone(&self.state),
            }))),
            stdout: Some(ReadEnd::new(Box::new(FakePipeRead {
                process,
                is_stderr: false,
                token: process << 2,
                state: Arc::clone(&self.state),
            }))),
            stderr: Some(ReadEnd::new(Box::new(FakePipeRead {
                process,
                is_stderr: true,
                token: (process << 2) | 2,
                state: Arc::clone(&self.state),
            }))),
        };

        ServiceFuture::ready(Ok(ends))
    }

    fn wait(&self, process: u64) -> Exiting<'_> {
        ServiceFuture::pending(FakeWait { process, state: Arc::clone(&self.state) })
    }

    fn signal(&self, process: u64, signal: Signal) {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(proc_state) = guard.processes.get_mut(&process) {
                let code = match signal {
                    Signal::Terminate => 15,
                    Signal::Kill => 9,
                };
                proc_state.exited = Some(ExitStatus::Signal(code));
            }
        }
    }

    fn abandon(&self, process: u64) {
        if let Ok(mut guard) = self.state.lock() {
            guard.processes.remove(&process);
        }
    }

    fn ready(&self, token: u64, interest: Interest) -> Result<Readying<'_>, Unready> {
        Ok(Box::pin(FakeReady { token, interest, state: Arc::clone(&self.state) }))
    }
}

fn flag_value(args: &[Str], flag: &str) -> Option<String> {
    let pos = args.iter().position(|arg| arg.as_str() == flag)?;
    args.get(pos + 1).map(|val| val.as_str().to_owned())
}

fn profile_name(raw: &str) -> AgentProfileName {
    AgentProfileName::parse(Str::copy_str(raw)).expect("valid profile name")
}

fn build_harness() -> Result<Harness<TestHost>, Unheard> {
    let launcher: Arc<dyn Launcher> = Arc::new(FakeClaudeLauncher::new());
    let services = Arc::new(Services::none().with(launcher));
    let jobs = Arc::new(PumpedJobs::new());
    let settings =
        AcpSettings::default().with_profile(profile_name("claude"), AgentProfile::claude(None)).with_profile(
            profile_name("missing-claude"),
            AgentProfile { program: text!("/nonexistent/claude"), ..AgentProfile::claude(None) },
        );

    let parts = NonZeroUsize::new(256).expect("non-zero parts");
    let mut engine = Engine::new(parts, 256 * 1024, 4 * 1024 * 1024, 4 * 1024 * 1024, 64)
        .add_root::<Processes>(&(), ProcessesSettings { kill_after_millis: 5_000 }.config())?
        .add_root::<Acp>(&(), settings)?
        .ready();
    engine.set_jobs(Arc::clone(&jobs) as Arc<dyn Jobs>);

    Harness::over(TestHost { engine, jobs, services, timer: Arc::new(Never), active: Vec::new() })
}

fn open_claude(harness: &mut Harness<TestHost>) -> Result<ActorRef<AcpConnection>, Unheard> {
    let root = harness.root::<Acp>();
    let listener = harness.protocol::<AcpEvents>();
    let asked = harness.ask(root, &OpenConnection { profile: profile_name("claude"), working_dir: None, listener })?;
    let Answered::Yes(Opened::Connected(connection)) = harness.answer(asked)? else {
        panic!("claude connection must open");
    };

    Ok(connection)
}

#[test]
fn claude_profile_lists_probes_and_reports_missing_binary() -> Result<(), Unheard> {
    // Catches broken `AgentProtocol::ClaudeStreamJson` dispatch in `ListProfiles` and `ProbeAgent`, including missing
    // binary error mapping and live probe capability reporting.
    let mut harness = build_harness()?;
    let root = harness.root::<Acp>();

    let listed = harness.ask(root, &ListProfiles)?;
    let Answered::Yes(list) = harness.answer(listed)? else {
        panic!("ListProfiles must answer");
    };
    assert_eq!(list.profiles, vec![profile_name("claude"), profile_name("missing-claude")]);

    let ready_ask = harness.ask(root, &ProbeAgent { profile: profile_name("claude"), working_dir: None })?;
    let Answered::Yes(probed) = harness.answer(ready_ask)? else {
        panic!("ProbeAgent must answer");
    };
    assert_eq!(probed, ProbeResult::Ready { protocol_version: PROTOCOL_VERSION, capabilities: claude_capabilities() });

    let missing_ask = harness.ask(root, &ProbeAgent { profile: profile_name("missing-claude"), working_dir: None })?;
    let Answered::Yes(missing) = harness.answer(missing_ask)? else {
        panic!("missing ProbeAgent must answer");
    };
    assert_eq!(missing, ProbeResult::Unavailable(AcpStartError::NotFound));

    Ok(())
}

#[test]
fn claude_end_to_end_new_session_prompt_permission_cancel_resume_and_close() -> Result<(), Unheard> {
    // Catches any break across the full `Acp` -> `AcpConnection` -> `Processes` -> `ClaudeMachine` lifecycle:
    // `--mcp-config` Bearer injection, `--tools ""`, model/mode/thought config options, streaming thinking/text/tool
    // updates, `can_use_tool` permission approval, mid-turn cancel, `--resume` via `LoadSession`, and clean `Close`.
    let mut harness = build_harness()?;
    let connection = open_claude(&mut harness)?;

    let init_ask = harness.ask(connection, &Initialize(InitializeParams::new(ClientCapabilities::default())))?;
    let Answered::Yes(Initialized::Ready(init)) = harness.answer(init_ask)? else {
        panic!("Initialize must succeed");
    };
    assert_eq!(init.agent_capabilities, claude_capabilities());

    let mcp_servers = vec![McpServer::Http {
        name: text!("bloomery"),
        url: text!("http://127.0.0.1:41234/mcp"),
        headers: vec![McpHeader { name: text!("Authorization"), value: text!("Bearer tok_abc") }],
        loading: ToolLoading::Upfront,
    }];
    let new_ask = harness.ask(
        connection,
        &NewSession(NewSessionParams { cwd: text!("/work/proj"), mcp_servers: mcp_servers.clone() }),
    )?;
    let Answered::Yes(SessionOpened::Ready(created)) = harness.answer(new_ask)? else {
        panic!("NewSession must succeed");
    };
    assert_eq!(created.session_id.len(), 36);
    assert_eq!(created.current_model.as_deref(), Some("claude-opus-5-6"));
    assert_eq!(created.available_models, vec![text!("opus"), text!("sonnet")]);

    let cfg_ask = harness.ask(
        connection,
        &SetSessionConfigOption(SetSessionConfigOptionParams {
            session_id: created.session_id.clone(),
            config_id: text!("model"),
            value: text!("sonnet"),
        }),
    )?;
    assert_eq!(harness.answer(cfg_ask)?, Answered::Yes(ConfigOptionSet::Done));

    let prompt_ask = harness.ask(
        connection,
        &Prompt(PromptParams {
            session_id: created.session_id.clone(),
            content: vec![PromptContent::Text(text!("use_tool"))],
        }),
    )?;

    let mut saw_spawn_banner = false;
    let mut saw_thought = false;
    let mut saw_tool_call = false;
    let mut saw_tool_result = false;
    let mut answered_permission = false;

    loop {
        let event: AcpEvent = harness.heard()?;
        match event {
            AcpEvent::StderrLine(line) => {
                if line.as_str().contains("cwd=/work/proj")
                    && line.as_str().contains("--strict-mcp-config")
                    && line.as_str().contains("Bearer tok_abc")
                    && line.as_str().contains("--session-id")
                {
                    saw_spawn_banner = true;
                }
            }
            AcpEvent::Update(SessionUpdate::AgentThoughtChunk { text, .. }) => {
                assert_eq!(text.as_str(), "checking file");
                saw_thought = true;
            }
            AcpEvent::Update(SessionUpdate::ToolCall { tool_call_id, name, .. }) => {
                assert_eq!(tool_call_id.as_str(), "call_42");
                assert_eq!(name.as_deref(), Some("mcp__bloomery__read_file"));
                saw_tool_call = true;
            }
            AcpEvent::PermissionRequested(request) => {
                assert_eq!(request.name.as_deref(), Some("mcp__bloomery__read_file"));
                harness.tell(
                    connection,
                    &AnswerPermission {
                        request_id: request.request_id,
                        decision: PermissionDecision::Selected { option_id: Str::from_static(PERMISSION_ALLOW_ONCE) },
                    },
                )?;
                answered_permission = true;
            }
            AcpEvent::Update(SessionUpdate::ToolCallUpdate { tool_call_id, status, .. }) => {
                assert_eq!(tool_call_id.as_str(), "call_42");
                assert_eq!(status.as_deref(), Some("completed"));
                saw_tool_result = true;
            }
            AcpEvent::Update(SessionUpdate::AgentMessageChunk { text, .. }) => {
                assert_eq!(text.as_str(), "done");
                break;
            }
            other => panic!("unexpected event during prompt turn: {other:?}"),
        }
    }

    assert!(saw_spawn_banner);
    assert!(saw_thought);
    assert!(saw_tool_call);
    assert!(answered_permission);
    assert!(saw_tool_result);

    let Answered::Yes(Prompted::Done(outcome)) = harness.answer(prompt_ask)? else {
        panic!("Prompt must complete cleanly");
    };
    assert_eq!(
        outcome,
        PromptOutcome {
            stop_reason: AcpStopReason::EndTurn,
            usage: Some(AcpUsage {
                input_tokens: 12,
                output_tokens: 8,
                cached_read_tokens: 3,
                cached_write_tokens: 1,
                thought_tokens: 5,
                total_tokens: 24,
            }),
        }
    );

    // Mid-turn cancellation sends `interrupt` and resolves the prompt as `Cancelled`.
    let cancel_ask = harness.ask(
        connection,
        &Prompt(PromptParams {
            session_id: created.session_id.clone(),
            content: vec![PromptContent::Text(text!("wait_for_cancel"))],
        }),
    )?;
    let chunk: AcpEvent = harness.heard()?;
    assert!(matches!(chunk, AcpEvent::Update(SessionUpdate::AgentMessageChunk { .. })));
    harness.tell(connection, &Cancel(crate::protocol::CancelParams { session_id: created.session_id.clone() }))?;
    let Answered::Yes(Prompted::Done(cancelled)) = harness.answer(cancel_ask)? else {
        panic!("cancelled prompt must resolve cleanly");
    };
    assert_eq!(cancelled.stop_reason, AcpStopReason::Cancelled);

    // `LoadSession` replaces the subprocess with `--resume <session_id>`.
    let load_ask = harness.ask(
        connection,
        &LoadSession(LoadSessionParams {
            session_id: created.session_id.clone(),
            cwd: text!("/work/proj"),
            mcp_servers,
        }),
    )?;
    let Answered::Yes(SessionOpened::Ready(loaded)) = harness.answer(load_ask)? else {
        panic!("LoadSession must succeed");
    };
    assert_eq!(loaded.session_id, created.session_id);

    let resume_banner: AcpEvent = harness.heard()?;
    let AcpEvent::StderrLine(banner) = resume_banner else {
        panic!("expected resume spawn banner, got {resume_banner:?}");
    };
    assert!(banner.as_str().contains("--resume"));
    assert!(banner.as_str().contains(created.session_id.as_str()));

    let resumed_prompt = harness.ask(
        connection,
        &Prompt(PromptParams {
            session_id: loaded.session_id.clone(),
            content: vec![PromptContent::Text(text!("ping"))],
        }),
    )?;
    let resumed_chunk: AcpEvent = harness.heard()?;
    assert_eq!(
        resumed_chunk,
        AcpEvent::Update(SessionUpdate::AgentMessageChunk { session_id: loaded.session_id, text: text!("resumed ok") })
    );
    let Answered::Yes(Prompted::Done(resumed_done)) = harness.answer(resumed_prompt)? else {
        panic!("resumed prompt must complete");
    };
    assert_eq!(resumed_done.stop_reason, AcpStopReason::EndTurn);

    harness.tell(connection, &Close)?;
    let disconnected: AcpEvent = harness.heard()?;
    assert_eq!(disconnected, AcpEvent::Disconnected { reason: DisconnectReason::Closed });

    Ok(())
}
