# ADR-0040: The hub spawns its engines

- **Status:** Accepted
- **Date:** 2026-11-02

## Context

The last slice of the hub stack. ADR-0038 linked engines to their hub, each started by hand and dialing in. ADR-0039 gave the hub a store of checked-in binaries, each named by its hash, and kept a build while something holds it, so a hub that starts only what was checked in needs no list of what it may run. What is left: the hub starts an engine from the store, knows which connection is the process it started, stops it, and tells the agent how it went.

What is already decided:

- **An engine dials its hub, and `Hello` opens the link** (ADR-0038: `Link`, `Engines`, `Engine`, `Up::Hello`, `REVISION`). A hand-started engine dials with no proof of who it is, the hub on loopback takes it, and its `Link` dials again whenever the hub goes.
- **A token minted by the hub for an engine is good for one `Hello`** (ADR-0038, "Who dialed"), so one read from the process list after the engine has linked gains nothing.
- **The store keeps a held build, and a hold lasts while its holder lives** (ADR-0039: `Store`, `Hold`, `Digest`, `StoreName`). The store never answers a binary's bytes.
- **No actor ends another; one asks it to end, by mail** (ADR-0009), **and an actor may end its program** (ADR-0020: `turn.quit`).
- **Work that waits is a job, and what a job needs of its host is a service its capability defines** (ADR-0018, ADR-0034). A blocking service waits on threads of its own (ADR-0032, ADR-0033).

Nothing in the engine starts a process yet. The earlier engine's hub started its engines, stopped them with a signal, a grace period, and a kill, and ran each from a copy of the stored bytes named for the binary, so a desktop engine's menu bar showed its name, not a hash.

## Decision

**Every engine links with a token the hub minted for it, and every engine ends when its link ends. The hub mints one as it spawns an engine from the store, through a new capability, `Processes`, and mints one on request for an engine started outside it. Each engine the hub spawns reads guest modules from a `Code` of its own, where the hub places modules checked into its store.**

```
agent ── spawn_engine { binary, args } ──> Engines ── spawns Spawned:n, mints its token
  Spawned ── Launch { binary } ──> Store              a launch copy to run, and an empty code/<n>; the build held while Spawned lives
  Spawned ── Start { program, args } ──> Processes ── Process:m          the engine's process, its --files.code at code/<n>
  engine  ══ Hello { revision, name, token } ══> Engines ── tells Spawned:n it linked, as engine id k
  Spawned answers spawn_engine: Linked { engine: k }, or how it failed

agent ── mint_token {} ──> Engines ── answers a token, and the arguments to start an engine with
  the agent starts the engine itself; its Hello brings the token, and it is listed as external

agent ── place_modules { engine, modules } ──> Engines ── PlaceModules ──> Spawned:n
  Spawned ── Place { launch: n, modules } ──> Store ── copies each to code/<n>/<hash>.wasm
  the agent then calls the engine's own publish { paths } with the returned paths (ADR-0054)
```

### Tokens

- **A token is 16 bytes of the host's randomness,** minted by `Engines` and kept in its table with what it is for: a spawn (`Spawned:n`) or an engine started outside the hub.
- **It is good for one `Hello`.** An `Engine` whose `Hello` brings a token asks `Engines` whose it is, and `Engines` takes it out of its table. A token it never minted, or one used, is refused, as a wrong revision is (`Down::Refused`), and that connection is shut. A `Hello` with no token cannot be read: the field is required.
- **A token minted for an engine outside the hub lasts `token_within_millis`** (ten minutes by default), long enough to start an engine by hand, and the table keeps at most `most_tokens` of them; past that, the oldest goes. A spawn's token lasts as long as its `Spawned`.
- **The host's randomness is a service `aethereal-actor` defines,** `Randomness`, which the headless and desktop hosts serve from the kernel's generator as they bootstrap `Engines`, and which its `Draw` job reads, 16 bytes a draw, answered `Drawn` (ADR-0034). `Sessions` draws its bearers with the same draw, as one step of the job that readies a container (ADR-0057). So `Engines` runs on native hosts only, as the store does.
- **A refusal names its reason:** `Down::Refused(Refusal::Revision { revision })` for a revision the hub does not speak, and `Down::Refused(Refusal::Token)` for a token it does not hold.
- So the hub knows what every connection is: the spawn it belongs to, or an engine started outside it. No link comes without proof.

### Every engine ends when its link ends

- **`LinkSettings` gains `token`,** read from `--link.hub-token`, required: an engine started without one fails as it begins, naming the setting.
- **A `Link` ends its program when its connection ends,** when its dial is refused, or when the hub refuses its `Hello` (`turn.quit`, ADR-0020). Its token is spent, and a hub that restarted has none of its own to take, so it could never link again. One rule holds for every engine, spawned or started outside the hub: no engine outlives its link, on every host, with no signal from a parent that may have died first.
- **`Link` dials once, as it begins** (ADR-0038): it has no `Sleep`, no waits between dials, and no `redial_millis`. Every engine's link, spawned or started by hand, brings a token from this section.
- `Up::Hello` is `{ revision, name, token }` (ADR-0038: `REVISION`).

### Processes

```
Processes        root, singleton, asked at path::<Processes>(()); native hosts only, in aethereal-process
 ├─ Process:m    one program running, keyed by the root's count
 ├─ Pipe:m.stdio the engine's ends of that program's stdin and stdout, when its start connected either
 └─ Pipe:m.stderr the engine's end of its stderr, read only, when its start connected it
```

```rust
impl Carries<Start> for Processes { type Answers = (Started,); }

pub struct Start {
    pub program: Str,                                              // a path on the host's machine
    pub args: Vec<Str>,
    pub working_dir: Option<Str>,                                  // `None`: the engine's own
    pub environment: Environment,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stderr,
    pub starter: ProtocolRef<Exits>,
}
pub enum Environment {
    Inherited,
    InheritedWith { set: Vec<Variable>, remove: Vec<Str> },        // the host's, less `remove`, with `set` over it
    Only(Vec<Variable>),                                           // exactly these, nothing of the host's
}
pub struct Variable { pub name: Str, pub value: Str }
pub enum Stdio { Closed, Connected }                               // `Closed`: an empty stdin, a discarded stdout
pub enum Stderr { Captured, Connected }                            // `Captured`: its head and tail, told in `Exited`
pub enum Started {
    Running { process: ActorRef<Process>, pipe: Piped, stderr: Piped },
    Refused(StartError),                                           // the host would not start it
}
pub enum StartError { NotFound, PermissionDenied, InvalidWorkingDir, Unsupported, Failed { detail: Str } }
pub enum Piped { Closed, Connected(ActorRef<Pipe>) }               // `Closed`: none of the pipe's streams connected

pub struct Exited { pub status: ExitStatus, pub stderr: Str }      // told to whoever started it, as the process ends
pub enum ExitStatus { Code(i32), Signal(i32) }
pub struct Stop;                                                   // asks a process to end
```

- **A process is an actor that owns nothing the engine keeps.** The host's service (`Launcher`, a service of this crate's) starts the program in a process group of its own, in the directory and with the environment its start states, and its stdin, its stdout, and its stderr as its start states them. A job, `Wait`, run by the `Process` as it begins and only by it, answers once the program has exited, with its status and its stderr as the launcher kept it. The `Process` then tells `Exited` to the starter, and ends. `Start` names the starter, usually its asker, by a reference of the protocol `Exits`, so an actor that cannot take `Exited` cannot start a program.
- **A start that fails says why:** `StartError::NotFound` when nothing runnable is at the program's path, `PermissionDenied` when the host may not run it, `InvalidWorkingDir` when the directory it was to run in is not one (checked before anything is started), `Unsupported` when the host starts no programs, as a browser, and `Failed` with the host's own words otherwise. An agent starting a command-line tool learns which of its inputs was wrong.
- **A program's stderr is captured, or connected.** `Stderr::Captured` keeps its head and its tail, each bounded, as below, and tells them in `Exited`: a program that runs and ends, as an engine or `git`, is judged by how it ended. `Stderr::Connected` gives it a pipe of its own instead, whose engine end is a read-only `Pipe`, keyed `m.stderr`, answered in `Started::Running { stderr }`, so a long-lived program, as an agent's protocol server, has its log read as it runs; its `Exited.stderr` is then empty. A captured stderr is read by a thread of the launcher's, since its pipe has no reader in the engine.
- **A captured stderr is kept as its head and its tail, each bounded.** Every line past 200 characters is cut and ends in `…`, then the first 1 KiB and the last 512 bytes of what remains are kept, the head ended and the tail begun at a line's end and never inside a character, with a line between them saying how many lines and bytes were left out (`… 412 lines, 41233 bytes, left out …`, counted after the line cuts); a stderr that fits is kept whole. A panic's first `panicked at` line is near the head, and how the program ended is in the tail, where a backtrace of nested generic type names would otherwise fill the whole of what is kept. The bounds are the launcher's constants, `HEAD_BYTES`, `TAIL_BYTES`, and `LONGEST_LINE_CHARACTERS`, not settings. Keeping only the last few kilobytes loses the panic's first line, and `list_engines` would answer tens of kilobytes of type names.
- **`Stop` is asked of the `Process`,** which signals its group to end (SIGTERM), runs a `Sleep` for the setting `kill_after_millis`, and kills the group (SIGKILL) if it is still running when the sleep is answered. Either way, `Exited` follows, from `Wait`. A signal asked while the launcher is still starting the program is kept, and sent as soon as it runs.
- **A `Process` whose starter ends stops its program.** It watches the starter, as `Tcp`'s root watches who asked it (ADR-0033), so a program never outlives the actor that wanted it.
- **A start states the program's environment.** `Inherited` passes the host's own on, as an engine the hub spawns needs; `InheritedWith` passes it on less the variables it removes and with those it sets, as a command-line tool needs the `PATH` and a key or two of its own; `Only` clears it and sets exactly the variables given, so a program run for an untrusted request, as `git http-backend` behind the hub's HTTP, sees only what its starter chose. None is a default: every start says which.
- **A start states whether the program's stdin and its stdout are connected.** `Closed` is an empty stdin, or a discarded stdout. Each stream connected is an OS pipe of its own, made as the program is started: the program reads its stdin and writes its stdout, and nothing else, as any program expects. The launcher's ends come out of the `Launch` job (ADR-0018: `Running::hand`) as resources of this crate's, `WriteEnd` and `ReadEnd`, which the root gives to a `Pipe` beneath it, keyed `m.stdio`, before it stands the process up. `Started::Running { pipe }` hands the starter the `Pipe` by its `ActorRef`.
- **A `Pipe` speaks what a connection speaks** (ADR-0033): the program's output is read through a `Reading` stream paced by its reader's credit, each part what one read brought, at most 64 KiB; its stdin is written with `Write`, at most 1 MiB held unsent before a write is answered `Full`; `Finish` closes the stdin once what was written is, so the program reads to its end while its output is read on; and `Shut` hangs the pipe up, closing both its ends. A holder that reads and writes a connection reads and writes a program the same way. A pipe whose start connected no stdin answers every write `Finished`, as nothing would read it, and a stream opened on a pipe with no output ends at once, `Peer`, while its stdin is written on.
- **A program's exit and its pipe's end are two events, each told by its own actor.** The `Process` tells `Exited` and ends; the `Pipe`, its sibling, reads on, so what the program wrote before it exited reaches a reader that comes later, and it ends once its reading reaches the output's end, once its reader stops, once it is shut, or once the starter ends, which it watches as the `Process` does; a pipe with no output ends once its stdin is closed. A program closes its output as it exits, so a pipe whose output has ended hangs up whole. The launcher's own copies of the program's ends close as soon as the program has started, so a pipe reaches its end when the program, and whatever it started, has closed them.
- **The launcher's ends never block and never raise `SIGPIPE`.** Each is set not to block, and a `Pipe` waits for one through a `Ready` job that asks the launcher, `Launcher::ready`, which on a native host waits in the host's poller (ADR-0033), as a socket does: no thread is spent on a pipe the engine reads or writes. A write to a stdin whose program has closed it fails, `EPIPE`, and the pipe's writing with it: on Apple's systems the end is set never to raise the signal (`F_SETNOSIGPIPE`), and on Linux, which has no such flag for a pipe, the signal is blocked on the writing thread for the write and taken if it raised one.
- **The launcher is the seam a host fills.** What a `Pipe` holds is an end the launcher made, named to the launcher by a token, read and written through it, and waited on through it; nothing in this crate names a descriptor, a socket, or a poller. A host whose pipes are handles and whose groups are job objects serves its own launcher, and no actor and no caller changes.
- **No program outlives the engine, and none is left a zombie.** A start or a wait the launcher answers is abandoned if it is dropped before it is done, as when its job is cancelled: the launcher kills the program's group, reaps it, and forgets it. The root abandons a program, through the launcher's `abandon`, when it cannot stand up its process or a pipe, or when its launch failed. Once a program's leader exits, and before it is reaped, so its id still names its group alone, the launcher kills what is left of the group, so nothing the program started in the background holds its pipes open or runs on. On Linux each program is asked to be killed should the thread that started it die (`PR_SET_PDEATHSIG`), which lives until the program is reaped, so a host that crashes or is killed leaves nothing running; the program checks, once it has asked, that its parent is still the engine, so a host that died in between is not missed. A launcher that drops kills every group still running and waits, for a few seconds at most, until each is reaped.
- **`Processes` starts any program it is asked to.** It is a capability a program lists, as `Tcp` is; what a hub lets an agent start is `Engines`' rule, below, not this crate's.

### Spawning from the store

```rust
impl Carries<Launch> for Store { type Answers = (Launched,); }

pub struct Launch { pub binary: Binary }
pub enum Binary { Named(StoreName), Hash(Digest) }
pub enum Launched {
    Ready { program: String, hash: Digest, code: String, launch: u64 },   // `code`: code/<n>, absolute; `launch`: <n>
    NotStored,
    Failed,                                                                  // the host could not copy it
}
```

- **The store copies the entry to a launch copy,** `running/<name>-<n>` beneath its root, marked executable, and answers its absolute path. `<name>` is the name the launch asked by; a launch by hash takes the first name pointing at it, in the order of their bytes, or the hash's first 12 hexadecimal digits when none does. `<n>` counts the store's launches since it began. The copy is named for the binary, so the process is shown by that name (a desktop's menu bar takes the file's), and the store's entries are never executable. Copying a binary of a few megabytes takes milliseconds.
- **`Launch` holds the build for its asker,** as `Hold` does (ADR-0039), and the store removes the launch copy when the asker ends, and clears `running/` as it begins. Each spawn has its own copy, so a rebuild checked in under the same name changes nothing that is running.
- **A name that spells a hash is refused at check-in,** 64 lowercase hexadecimal digits, so the agent's `binary`, which is one string, is a hash when it spells one, and a name otherwise.

### Placing guest modules in an engine's `Code`

A guest is built where its agent works, in a session's container (ADR-0057), and checked into the store as any file is (ADR-0039: `check_in`). An engine reads the modules it runs from `Code`, through `Files` (ADR-0054: `Namespace::Code`), on its own host, which for an engine the hub spawns is the hub's.

```rust
impl Carries<Place> for Store { type Answers = (Placed,); }

pub struct Place { pub launch: u64, pub modules: Vec<Binary> }   // `launch`: the `<n>` of the asker's launch
pub enum Placed {
    Ready { paths: Vec<FilePath> },         // each `<hash>.wasm` in `Code`, in input order
    NotStored { modules: Vec<Binary> },     // nothing copied
    NotLaunched,                            // the asker has no live launch of that number
    Failed,                                 // the host could not copy every one
}
```

- **A `Launch` also makes the engine's `Code`,** `code/<n>` beneath the store's root, empty, under the launch's number, and answers its absolute path and its number. The `Spawned` starts the engine with `--files.code` naming it, after the agent's arguments and the link's: the setting `code` of `Files` (ADR-0054). A flag given twice takes the last (ADR-0028), so every engine the hub spawns reads the `Code` the hub fills, whatever the agent's arguments say, and an engine binary the hub spawns lists `Files`, as it lists `Link`. The store removes the `Code` when the asker ends, as it removes the launch copy, and clears `code/` as it begins.
- **`Place` copies stored entries into a launch's `Code`,** each as `<hash>.wasm` directly beneath `code/<n>`, and answers those `FilePath`s in the order asked. Only the actor that asked for the launch places in its `Code`; any other, or a launch that has ended, is answered `NotLaunched`. It places all or none of what is stored: a module the store does not hold is answered `NotStored`, naming each, and nothing is copied. Queued entries are kept from pruning while their copy is in flight, and are not held once placed, so obsolete guest builds are pruned normally against the store's byte budget. The store copies a file, checking that its bytes still hash to its entry, as it does for a launch, and answers no bytes (ADR-0039). The copy is the engine's, so a later check-in under the same name changes nothing placed.
- **Every placed file is write-once.** Each copy is written beside its target and renamed into place once whole; a `<hash>.wasm` already in `code/<n>` holds the verified bytes of that hash and is left untouched. `Library` moves heads by the kinds each module declares in `aethereal.declared`, not by file path (ADR-0054), so publishing a rebuild's new `<hash>.wasm` moves its guests onto the rebuild without ever overwriting an older file.
- **`Engines` asks the engine's `Spawned`,** which asks the store under its own launch, and each passes the answer back to the request it holds. An engine started outside the hub, an id no engine is linked under, and a spawn whose engine has not linked or is stopping are answered `NotLaunched`.
- **The agent publishes what it placed with the engine's own tool,** `publish { paths }`, which `Library` serves (ADR-0054), and reads how its guests moved with `upgrades`. The hub places a file where the engine reads it, and the engine's library decides what runs.
- **An engine started outside the hub has no `Code` the hub knows,** so `place_modules` refuses it, as `terminate_engine` refuses an engine of no id.

### `Engines` spawns

```
Engines
 ├─ Engine:k     one engine linked (ADR-0038)
 └─ Spawned:n    one engine the hub started: holds its build, owns its process
```

```rust
impl Carries<SpawnFor> for Engines { type Answers = (Spawn,); }
pub struct SpawnFor { pub spawn: SpawnEngine, pub by: Caller }      // `by`: who called `spawn_engine` (ADR-0057)
pub struct SpawnEngine { pub binary: Binary, pub args: Vec<String> }
pub enum Spawn {
    Linked { engine: u32 },                              // started, and linked as engine `engine`
    NotStored,
    Refused,                                             // the host would not start it
    Exited { status: ExitStatus, stderr: String },       // it ended before it linked
    Unlinked,                                            // it ran, and did not link within `link_within_millis`
}

impl Carries<MintFor> for Engines { type Answers = (Minted,); }
pub struct MintFor { pub by: Caller }                               // `by`: who called `mint_token` (ADR-0057)
pub struct Minted { pub token: [u8; 16], pub args: Vec<String> }   // `args`: --link.hub, --link.port, --link.hub-token

impl Carries<TerminateEngine> for Engines { type Answers = (Terminated,); }
pub struct TerminateEngine { pub engine: u32 }
pub enum Terminated { Stopping, NotLinked }                      // `NotLinked`: no engine of that id is linked
```

- **`Engines` spawns a `Spawned` for each `SpawnFor`,** handing it a token it mints for it. `Engines` keeps the held request, as only the actor that holds a request can answer it, and answers it with the `Spawn` the `Spawned` tells it. The `Spawned` asks the store to `Launch`, so the build is held while it lives, then asks `Processes` to `Start` the copy with the agent's arguments and the link's own: `--link.hub`, `--link.port`, and `--link.hub-token`. These are the names the `link` section suggests (ADR-0028), so any engine listing `Link` reads them as they are, and no engine renames them: a program that gave one of them a bare name of its own would not read the hub's arguments.
- **The `Hello` that brings its token is its link:** `Engines` tells the `Spawned` its engine's id, and the `Spawned` answers `Linked`.
- **The agent is answered once the engine is usable:** `Linked` when it has said `Hello`, `Exited` with its status and the head and tail of its stderr if it ended first, `Unlinked` if it did not link within `link_within_millis` (the process is then stopped), and `NotStored` and `Refused` at once.
- **A `Spawned` lives as long as its process,** and ends when told `Exited`, so the store's hold and the launch copy go with it. `TerminateEngine` asks the engine's `Spawned` to `Stop` its process, and answers `Stopping`.
- **An engine started outside the hub** links with a token from `MintFor`, whose `args` are what to start it with: `--link.hub` names the setting `EnginesSettings.host`, where the hub listens. The hub holds no process of it, so `TerminateEngine` shuts its link and answers `Stopping`, and the engine then ends by the rule above.

### What the agent sees

`EngineTools` (ADR-0038) gains four tools, and `list_engines` says where each engine came from:

```
spawn_engine { binary: String, args: [String] }   -> { engine }        // refused with how it failed
mint_token {}                                     -> { token, args }   // to start an engine by hand
terminate_engine { engine }                       -> {}                // refused if no engine of that id is linked
place_modules { engine, modules: [Binary] }       -> { paths }         // refused for an engine the hub did not spawn, or a module not stored
list_engines {}                                   -> { engines: [{ engine, name, tools, origin }], exited: [{ binary, status, stderr }] }
                                                  // origin: { Spawned: { binary, hash } } | "External"
```

- `place_modules` answers the `<hash>.wasm` paths placed in `Code`, in input order, ready to pass straight to the engine's `publish { paths }` and carrying each build's hash directly. It reaches an engine as `describe_engine`, `call_tool`, and `terminate_engine` do: a session only the engines it started (ADR-0057).
- `exited` keeps the last few engines the hub spawned that have ended, with how, bounded by the setting `most_exited`, so an engine that crashed after linking is not just gone from the list. Each one's stderr is its head and its tail, bounded as above, so the list stays a few kilobytes per ended engine.

## Consequences

- **The arc is whole:** an agent checks a build in, spawns it, calls its tools, and terminates it, all through one hub, and the hub runs only what was checked in.
- **The hub knows every connection,** and every engine follows one rule: it links once, with a token, and ends when its link ends. An engine started by hand needs a token first, and is started again with a fresh one after its hub goes.
- **`Link` has no redial,** which a spent token could not use.
- **`Processes` can start any program a program asks it to.** A hub lists it, and only `Engines` asks it there; an engine has no reason to list it.
- **The store keeps builds,** so an engine checked in before a change can meet a hub built after it, and a change an older side would misread takes the next revision (ADR-0038).
- **No name spells 64 hexadecimal digits** (ADR-0039).
- **Each spawn copies its binary.** Copies go as each engine ends, and a crash leaves them in `running/`, which the store clears as it begins.
- **A guest an agent builds reaches a running engine through the hub:** checked in, placed in that engine's `Code`, and published there. Each engine the hub spawns has a `Code` of its own, which goes as the engine ends.

## Alternatives considered

- **Links with no token from engines started by hand.** A connection the hub cannot place, and two rules for engines: one ends with its hub, one redials. Minting a token for it on request gives every engine the same rule.
- **A plain spawn id, not a random token.** It pairs a connection with its spawn as well, but a local process could guess one and take a spawn's place in the list. Sixteen random bytes per engine close that.
- **Engines redial when the hub goes.** A restarted hub cannot take their spent tokens, so they would wait unlinked for good.
- **Run the store's entry in place.** No copy, but the entry must be executable, and the process is named by its hash wherever it is shown.
- **One socket pair for a program's stdin and stdout.** One actor and one descriptor would serve both, with what a connection already has. But a program sees a socket where it expects pipes, a stdout-only pipe would buffer writes no program reads, a stdin-only pipe could not tell its output from the program's exit, and stderr could never stream beside them. Pipes are what every program is written for, and their ends close apart without a half-shutdown.
- **A thread per pipe, reading and writing it blocking.** Simple, and the same on every host, but a long-lived program with all three streams connected would cost three threads for as long as it runs, where the host's poller already waits on every socket.
- **Spawning inside `Engines`, with no `Processes`.** Starting and watching a process is not the link's, and would be written again by the next thing that starts one.
- **Answer `spawn_engine` as soon as the process starts.** The agent would then poll `list_engines` to learn when it can call the engine's tools, or that it never could.
- **Paths named `<name>.wasm` or chosen by the caller.** `code/<n>` is an ephemeral, hub-owned staging directory and `Library` resolves kinds from `aethereal.declared`, not from file paths (ADR-0054). Naming by `<name>.wasm` overwrites files in place and needs a fallback rule when placing by hash; letting the caller choose paths adds an untrusted input to validate and allows duplicate paths in one call to clobber each other. Naming each file `<hash>.wasm` is immutable, collision-free, valid as a `FilePath` by construction, and plugs directly into `publish { paths }`.
- **Refusing a `spawn_engine` whose `args` name `--files.code`.** The engine would still read the hub's `Code` had the hub's flag come last, and `--set files.code=…` or a flag of another spelling would slip past a check of the text. The hub's `--files.code` comes last, and the last of a flag wins.
- **`place_modules` that also publishes,** the hub calling the engine's `publish` itself. The hub would make tool calls of its own over a link it otherwise only relays, and what a publish answers and refuses is the engine's library's to say.
- **The hub sending a module's bytes to the engine over its link.** The store answers no bytes (ADR-0039), how a blob crosses between engines is not decided (ADR-0014), and an engine reads `Code` through `Files`, natively and in a browser, so a file where `Files` reads is all it needs.
- **One `Code` shared by every engine the hub spawns.** A module placed for one engine would be published by any other that lists `Code`, as each does when it starts.
