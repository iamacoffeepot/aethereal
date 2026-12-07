# ADR-0070: The Agent Client Protocol client (`aethereal-acp`)

- **Status:** Proposed
- **Date:** 2026-12-06

## Context

A coding agent that speaks the Agent Client Protocol (ACP) runs as a program of its own and is driven by a client: the client opens sessions, prompts turns, streams the agent's updates, and answers the permissions the agent asks before a tool runs. The engine is to be such a client, so an actor can hand work to an agent and watch it run.

ACP is JSON-RPC 2.0. Its stdio transport carries one JSON value per line (newline-delimited JSON) over the agent's stdin and stdout, and the agent's stderr is its log. A Streamable HTTP or WebSocket transport carries the same messages over other framing. Its methods are `initialize`, `authenticate`, `session/new`, `session/load`, `session/prompt`, and the notification `session/cancel` from the client; the notification `session/update` and the request `session/request_permission` from the agent. An agent may refuse a request with `-32000` (`auth_required`) until it is logged in, through one of the `authMethods` its `initialize` answer lists: one it runs itself when asked to `authenticate`, or one a person runs in a terminal.

What is already decided:

- **Programs are started beneath `Processes`** (ADR-0040: `Start`, `Started::Running { process, pipe, stderr }`, `Stdio::Connected`, `Stderr::Connected`, `Environment::InheritedWith`, `Exited`, `Stop`), each in a process group of its own, watched by its starter, so no program outlives the actor that wanted it.
- **A program's pipe speaks what a connection speaks** (ADR-0033, ADR-0040: `Pipe`, `Reading`, `Write`, `Wrote`, `Finish`, `Shut`), and `Transport` names any byte stream that reads and writes as one does.
- **JSON is read and written through `aethereal-data`** (ADR-0007, ADR-0038: `read_json`, `JsonTree`, `JsonValue`, `Json`, `write_json_string`), as MCP's front does (ADR-0037).
- **Text is ADR-0062's `Str` and `BoundedStr<N>`.**

## Decision

**A new crate, `aethereal-acp`, holds the protocol as a sans-I/O machine over `aethereal-data` alone, and, behind its default feature `stdio`, a capability that starts agents named by trusted profiles beneath `Processes` and pumps ACP's newline-delimited frames between each agent and the machine.**

```
caller ── OpenConnection { profile, working_dir, listener } ──> Acp ── spawns AcpConnection:n
  AcpConnection:n ── Start { profile's program, stdio and stderr Connected } ──> Processes
  AcpConnection:n ── Launched ──> Acp ── answers Opened::Connected(AcpConnection:n)
caller ── Initialize / Authenticate / NewSession / LoadSession / Prompt ──> AcpConnection:n   (each answered)
caller ── Cancel / AnswerPermission / Close ──> AcpConnection:n                              (told)
AcpConnection:n ── AcpEvent::{Update, PermissionRequested, StderrLine, Disconnected} ──> listener
```

### The machine

- **`AcpMachine` speaks JSON-RPC 2.0 frames as text, with no I/O.** Each request the client makes (`initialize`, `authenticate`, `new_session`, `load_session`, `prompt`) is written as one frame into its outbox and answered with its `RequestId`; `cancel` and `answer_permission` write theirs; `take_frames` empties the outbox in order. `receive_frame` reads one frame from the agent and answers with what it meant, `MachineEvent::{Answered { id, answer }, Update, PermissionRequested}`.
- **It correlates each response to its request by id,** in whatever order the agent answers, and reads its result as that request's: `Initialized`, `Authenticated`, `SessionOpened`, or `Prompted`, each `Failed(RequestFailure)` when the agent answered an error (`Rpc(RpcError)`, whose `is_auth_required` is `code == -32000`), when its result does not read as ACP's (`Malformed`), or when the connection ended first (`Disconnected`). An id the agent echoes as a string of the integer is taken, as some agents echo one so.
- **It speaks protocol versions 1 and 2** (`SUPPORTED_VERSIONS`), asks for 1 (`PROTOCOL_VERSION`), and refuses an `initialize` whose agent chose another with `RequestFailure::UnsupportedVersion`, as ACP has a client that cannot speak the agent's choice end the connection. A version written as a number or as a string of one is read.
- **It keeps the agent's permission requests until they are answered,** under the id the agent gave, an integer or a string (`RpcId`), written back as it came. `cancel` answers every permission request of its session still waiting as cancelled, as ACP asks of a client that cancels, and an answer to a request not waiting is refused, `ProtocolError::UnknownPermission`.
- **What the client does not take never ends the machine.** A request of the agent's for a method the client offers nothing for (it offers no `fs/*` or `terminal/*` unless its capabilities say so, and this crate serves neither) is answered `-32601`, so the agent does not wait for good; a notification it does not know is passed over; a frame that is not JSON-RPC 2.0 is refused with `ProtocolError::Malformed` and the next frame read. A `session/update` of a kind the vocabulary does not name, or a chunk of content that is not text, is handed on whole, `SessionUpdate::Other { raw: Json }`.
- **The vocabulary is typed plain data** (`protocol`): every value a request takes and an answer or an event holds, each a kind named `aether.acp.*`, so it crosses mail as it is. The machine writes and reads ACP's camel-case JSON itself rather than through `to_json` and `from_json`, whose names are the Rust fields'.
- **`NdjsonFramer` cuts a byte stream into stdio's frames:** at each `\n`, a `\r` before it dropped, blank keepalive lines passed over, a last line with no `\n` taken once the stream ends. A line is kept to `max_line_bytes` (16 MiB by default, room for an image in Base64); past it the line is refused once, `FrameError::TooLong`, and the rest of it passed over unkept up to its `\n`, so memory stays bounded and the next line reads whole. A line that is not UTF-8 is refused, `FrameError::InvalidUtf8`.
- **The core depends on `aethereal-data` alone.** Built with `--no-default-features` it pulls in no actor, process, TCP, or HTTP crate, so a later `http` feature (Streamable HTTP's POST and SSE, or a WebSocket) frames the same messages differently and shares all of the machine.

### The `stdio` capability

- **`Acp` is a root, bootstrapped for every host from its settings** (`#[derive(Bootstrap)]`, section `acp`), which list its `AgentProfile`s, each under an `AgentProfileName`, and `max_line_bytes`. A profile is a program and its arguments, the directory it runs in unless a connection names one, the variables it sets over and removes from the host's environment (`Environment::InheritedWith`), and the `ClientCapabilities` the client offers its agent. `AgentProfile::agy` is `agy acp`, offered none of the client's methods.
- **The profile is the security boundary.** A caller names a profile, never a program: `AgentProfileName` is 1 to 64 of `[A-Za-z0-9_-]`, checked as it is parsed and as its bytes are decoded, so a name from mail or a tool's input only ever looks a profile up. A name not listed is refused, `AcpStartError::UnknownProfile`, before anything runs. What an agent may do once running is the agent's own sandbox and the capabilities its profile offers: this crate serves the agent no file or terminal method.
- **`OpenConnection` stands up an `AcpConnection` beneath the root, which starts the profile's program itself** beneath `Processes`, its stdin, stdout, and stderr each `Connected`, and is its starter. The program's process and pipes watch the connection, so they end with it, whatever ends it. The connection tells the root `Launched` once the program runs, or why not, and the root answers `Opened::Connected` or `Opened::Refused(AcpStartError)`, `StartError`'s cases kept (`NotFound`, `PermissionDenied`, `InvalidWorkingDir`, `Unsupported`, `Failed { detail }`).
- **`AttachTransport` stands the same connection up over any `Transport`,** with no program started and no `Processes` asked: the stdio of an agent in a container, a TCP connection, or a test's stream. The connection reads and writes it as it does a program's pipe.
- **A connection pumps frames, paced both ways.** It reads its agent's output through a `Reading` stream whose credit it grants a part at a time, so an agent that writes faster than the engine reads is held back; it hands each line to the machine, answers the request each response answers, and tells its listener each update and permission request. It writes the machine's frames one `Write` at a time, each at most 64 KiB, well under what a pipe or a TCP connection holds unsent by default, a frame of any length cut across writes, so a large frame is not answered `Full` and a slow agent holds back what is written to it. A program's stderr is read beside its stdout, and each line told to the listener as `AcpEvent::StderrLine` as the agent runs, and logged at `Debug`; a line or a frame that means nothing is logged at `Warn` and passed over.
- **A connection ends once, and tells its listener why:** `Close` asked, or its listener ended (it watches its listener), as `DisconnectReason::Closed`; its program exited and its output ended, as `Exited { status }`; or its transport hung up, as `HungUp { how }`. Every request still waiting is answered `Failed(Disconnected)`. A program's stdin is finished, its pipes shut, and the program asked to `Stop`, so it is signalled and killed if it lingers, and reaped by the launcher (ADR-0040): no agent outlives its connection, and none is left a zombie. A program whose output ends first is stopped, and the connection ends once it is told the exit.
- **`ProbeAgent` learns how an agent stands without keeping it.** The root opens a connection to the profile's agent, listening itself, asks it to `initialize` offering the profile's capabilities, closes it, and answers `ProbeResult::Ready { protocol_version, capabilities }` when the agent offers no auth method, `AuthRequired { protocol_version, capabilities, methods }` when it offers some, `Unavailable(AcpStartError)` when it was not started, or `Failed { detail }` when it did not initialize. An agent that offers a login may still open sessions for a person already logged in; only `session/new`'s `-32000` says it insists.
- **Logging in is the caller's,** with what the probe or `initialize` answered: an `AuthMethodKind::Agent` method is run by asking the connection to `Authenticate` with it, and a `Terminal { args, env }` method by running the profile's program with those arguments in a terminal a person uses, which a client offering `auth_terminal` says it can. After either, the caller asks `NewSession` again.

## Consequences

- An actor drives a coding agent as it drives any connection: typed requests, typed answers, and a listener of typed events, with no JSON in its code.
- The host decides which agents run, in its settings; nothing a caller sends names a program, a path, or an argument.
- The machine is shared by every transport: a later `http` feature adds framing and a transport actor, not protocol.
- The client offers agents no file or terminal methods yet: an agent works in its own working directory, with its own tools. Serving `fs/*` or `terminal/*` is a later decision, through the capabilities a profile offers.
- A listener's engine must read an update whole: an agent's raw tool input or output is carried as JSON in mail, so a program that drives agents whose tool calls are large sets its engine's `read_limit` to match.
- An agent's stray stdout that is not a frame, as a test harness's banner, is logged and passed over, not fatal.

## Alternatives considered

- **`serde_json` and the ACP schema crate.** A second JSON stack beside `aethereal-data`'s, and a dependency on a third party's protocol types, which are not plain data and could not cross mail.
- **The connection's protocol in the actor, with no machine.** One fewer type, but the protocol could then be tested only with an actor and a program, and an HTTP transport would copy it.
- **The root starts the program and hands the connection its pipes.** The root would be the program's starter, so a connection that ended would leave its program running until the root noticed; with the connection as starter, the process and its pipes watch it, and nothing is left behind.
- **Callers name a program, with an allow-list.** A list of programs is a list of paths and arguments to check, and every check a hole; a profile name selects what the host wrote, and nothing else.
- **`ProbeAgent` opens a session to learn whether login is required.** It would make a session on the agent's side, in some working directory, to learn one bit; the methods `initialize` lists are what a caller needs to offer a login.
