use super::{
    DescribeHubTool, Docker, EngineSettings, FileRoots, Files, Headless, Host, Http, HttpSettings, NAME, Sessions,
    SessionsTools, Store, StoreSettings, StoreTools, Tcp, Tickets, TicketsTools, hub,
};
use aethereal_actor::{Actor, Answered, Beginning, Fault, Root, actor};
use aethereal_chassis_headless::native::{Invocation, Invoked, NativeLayers};
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{Plain, Str, fixed};
use aethereal_sessions::{DockerSettings, SessionsToolsConfig};
use aethereal_store::StoreToolsConfig;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_tools::{Call, Called, Caller, Tool, ToolScope, unfit_sheets};

#[test]
fn the_hub_reads_its_sections_and_flags_with_no_two_of_one_name() {
    // Catches a bare name the hub gives one of its flags that another of its flags already has: the hub would refuse
    // to start, as it did when `Http` and `Docker` each suggested `--window`, before sections named their flags.
    let invocation = Invocation::new([NAME], Vec::<(String, String)>::new());

    let read = hub().read(NAME, invocation);

    let runs = matches!(read, Ok(Invoked::Run(_)));
    assert!(runs, "the hub reads an invocation of no arguments: {:?}", read.err());
}

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
    assert_eq!(unfit_sheets(&DescribeHubTool::sheets(), &[]), []);
}

/// The hub's unit, as it is deployed.
const UNIT: &str = include_str!("../deploy/aethereal-hub.service");

/// What the deploy fills in the unit's command line, each with a value to test it by: systemd's specifiers and the
/// variables of the host's own file.
const FILLED: [(&str, &str); 5] = [
    ("%h", "/home/hub"),
    ("%U", "1000"),
    ("%G", "1000"),
    ("${SESSION_IMAGE}", "aethereal-session:test"),
    ("${SESSION_CREDENTIAL}", "/srv/hub/claude.env"),
];

/// The arguments of the unit's `ExecStart=`, its lines joined where one ends in `\`, each filled in by [`FILLED`].
fn deployed_args() -> Vec<String> {
    let joined = UNIT.replace("\\\n", " ");
    let exec_start = joined.lines().find_map(|line| line.strip_prefix("ExecStart=")).unwrap_or_default();

    exec_start
        .split_whitespace()
        .map(|word| FILLED.iter().fold(String::from(word), |word, (from, to)| word.replace(from, to)))
        .collect()
}

#[test]
fn the_deployed_command_line_is_one_the_hub_reads() {
    // Catches a flag renamed or removed, or a `--set` key moved, with the deployed unit left naming the old one: the
    // rebuilt hub would refuse its command line and the service crash-loop, as it did when `--mcp-port` became
    // `--set local_stack.port`. The command line is read and configured as running the hub first does, every key and
    // value decoded into its section, which `--describe` does not do: it describes the defaults without reading the
    // `--set` keys, so a key moved would pass it.
    let args = deployed_args();
    let unfilled: Vec<&String> = args.iter().filter(|arg| arg.contains('%') || arg.contains("${")).collect();
    assert!(args.len() > 1, "the unit's ExecStart= names the hub and its arguments: {args:?}");
    assert!(unfilled.is_empty(), "the test fills every specifier and variable the unit uses: {unfilled:?}");

    let invocation = Invocation::new(args, Vec::<(String, String)>::new());
    let read = hub().read(NAME, invocation);

    let Ok(Invoked::Run(program)) = read else {
        panic!("the hub reads the deployed command line: {:?}", read.err());
    };
    let configured = program.configuration();
    assert!(configured.is_ok(), "the hub configures the deployed command line: {:?}", configured.err());
}

/// What [`Scoper`] is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.hub.test.scoper_config")]
struct ScoperConfig;

/// Mints a scope, as only an actor may.
#[derive(Debug, Plain)]
#[kind(name = "aether.hub.test.scoper")]
struct Scoper {
    scope: ToolScope,
}

#[actor]
impl Scoper {
    fn begin(_: ScoperConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { scope: ToolScope::beginning(turn, fixed!("run")) })
    }
}

/// The hub's store, tickets, and sessions with the tools of each, kept beneath `dir`, where no Docker listens.
fn tools_of_the_hub(dir: &Scratch) -> Result<Harness<Headless>, Unheard> {
    let files = FileRoots {
        assets: dir.named("assets"),
        save: dir.named("save"),
        code: dir.named("code"),
        cache: dir.named("cache"),
        readers: 1,
    };
    let http = HttpSettings::default();
    let read_limit = u32::try_from(http.most_read_bytes()).unwrap_or(u32::MAX);
    let program = Headless::program()
        .with_engine(EngineSettings { read_limit, ..EngineSettings::default() })
        .root::<Tcp>()
        .root_with::<Http>(http)
        .root_with::<Store>(StoreSettings { root: dir.named("store"), ..StoreSettings::default() })
        .root_with::<Files>(files)
        .root::<Tickets>()
        .root_with::<Docker>(DockerSettings { socket: dir.named("docker.sock"), ..DockerSettings::default() })
        .root::<Sessions>();
    let mut harness = Harness::of(program)?;
    harness.add_root::<StoreTools>(&(), StoreToolsConfig)?;
    harness.add_root::<TicketsTools>(&(), <TicketsTools as Actor>::Config::default())?;
    harness.add_root::<SessionsTools>(&(), SessionsToolsConfig)?;

    Ok(harness)
}

/// Asserts that every tool `T` offers refuses `caller`, saying `why`. The call's input is empty, so a tool that read
/// its input before it looked at its caller says something else.
fn assert_refuses_every_tool<T: Tool + Root>(
    harness: &mut Harness<Headless>,
    caller: Caller,
    why: &'static str,
) -> Result<(), Unheard> {
    let worker = T::worker(harness.root::<T>());
    for sheet in T::sheets() {
        let input = harness.put(Vec::new())?;
        let asked = harness.ask(worker, &Call { tool: sheet.name.clone(), input, caller })?;
        let refusal = Answered::Yes(Called::Refused(Str::from_static(why)));
        assert_eq!(harness.answer(asked)?, refusal, "`{}` called by {caller:?}", sheet.name);
    }

    Ok(())
}

#[test]
fn a_tool_that_is_not_its_caller_s_to_call_refuses_it_before_it_reads_its_input() -> Result<(), Unheard> {
    // Catches one tool of a worker served without the check of who calls that the rest have: a scoped caller, an
    // agent's own client, reading the store or the tickets, or a session opening, speaking to, or ending another.
    let dir = Scratch::new("hub-callers");
    let mut harness = tools_of_the_hub(&dir)?;
    harness.add_root::<Scoper>(&(), ScoperConfig)?;
    let minter = harness.root::<Scoper>();
    let scoped = Caller::Scoped { scope: harness.state(minter)?.scope };
    let session = Caller::Session { session: 1 };

    let not_the_stores = "the store is reached only by the owner and its sessions";
    assert_refuses_every_tool::<StoreTools>(&mut harness, scoped, not_the_stores)?;
    let not_the_tickets = "the hub's tickets are reached only by the owner and its sessions";
    assert_refuses_every_tool::<TicketsTools>(&mut harness, scoped, not_the_tickets)?;
    let not_a_session_s = "the session tools are the owner's, not a session's";
    assert_refuses_every_tool::<SessionsTools>(&mut harness, session, not_a_session_s)?;
    let not_a_scoped_caller_s = "the session tools are the owner's, not a scoped caller's";
    assert_refuses_every_tool::<SessionsTools>(&mut harness, scoped, not_a_scoped_caller_s)
}
