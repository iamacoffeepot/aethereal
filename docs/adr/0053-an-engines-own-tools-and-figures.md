# ADR-0053: An engine's own tools and figures

- **Status:** Accepted
- **Date:** 2026-11-09

## Context

An agent has to be able to ask a running engine how it is doing: how long its frames take, what the GPU spends them on, how close it is to a limit, what its actors logged. What is already decided:

- **Tools.** A tool is a worker that takes bytes of its input schema and answers bytes of its output schema (ADR-0037: `Tooling`, `Call`, `Called`), offered with a `ToolSheet` whose `input` is a `SchemaNodes`. If `Link` held an engine's tools, an engine with no hub, which runs no `Link`, would hold none.
- **Flags.** A settings kind suggests a flag for each field it marks `#[flag]` (ADR-0028: `Flags`, `FlagTable`), and a flag's text is read into the field's JSON value by a `Form` picked from the field's schema.
- **Time.** Every `Tick` carries `delta_nanos`, the time since the last cycle (ADR-0020: `Tick`). The renderer times a frame's passes on the GPU when asked, a frame or more later (ADR-0023: `TimeFrame`, `Timed::Took`), and in pass order, without their names.
- **Logs.** Each actor keeps its most recent entries, and the `actor_logs` tool reads one actor's (ADR-0044: `Log`, `LogsTool`).

## Decision

**Every engine holds its own tools in a root, `Tools`, linked to a hub or not. Each tool's sheet carries the flags its input marks. The engine gains a read of its most recent log entries across actors, a stream of each frame's statistics, and engine-wide memory figures, each answered by a tool.**

```
Link, or any actor ── ListTools, CallTool ──> Tools ──> the worker that offered the tool
read_recent ──> the log's rings    render_stats ──> FrameStats, GpuTimes    engine_stats ──> EngineStats
```

### Tools held in every engine

**Holding tools moves out of `Link` into a root of its own, `Tools`, that every engine lists.** `Tools` is the engine's `Holder`: it takes each `Offer` and atomic `ReplaceOffer`, keeps the sheets, and asks each call of the worker that offered it. It answers `ListTools` with every sheet, and `CallTool { tool, revision, input }` with what the worker answered: `revision` is that of the `Sheets` the caller read the tool's input schema from, and `Tools` refuses a call of a revision it has changed since in the turn it looks the tool up, so a tool withdrawn and offered again under its name is never called with bytes written for its old schema. `Link`, where it runs, asks `Tools` for its sheets and hears each change, writes them to the hub as `Up::Sheets` as now, and asks `Tools` for each call the hub sends. An engine with no hub holds tools all the same, and any actor may call them.

### A tool's flags

- **A tool declares its command line on its input kind,** with the `#[flag]` attribute settings use. Settings and tools share the attribute and `Form`, which gain two things, for both:
  - **`#[flag(position)]`:** a field filled by the next bare word, in declared order;
  - **a comma list** for a sequence, so a variant of one sequence reads `sheets:capture_frame,record_clip`.

  ```rust
  #[derive(Plain)]
  #[kind(name = "aether.link.describe_tools")]
  pub struct DescribeTools {
      /// The engine to describe.
      #[flag(position)]
      pub engine: u32,
      /// `names`, or `sheets:capture_frame,record_clip`.
      #[flag(short = 's')]
      pub show: ToolsShown,
  }
  ```

  typed `describe_engine 0 -s sheets:capture_frame,record_clip`.
- **The flags travel in the tool's sheet,** `ToolSheet`'s `flags`, written by the derive. An `Offer` whose flags name a field the input lacks, or that could not be typed, is refused (`ToolSheet::check_flags`), so a tool's command line never drifts from its input.
- **A field that is not an `Option` must be given.** There are no defaults beyond `Option`: a default kept only by what reads the flags would make its tool differ from the agent's.

### The most recent log entries

- **No reader names the actors.** Today a log is read by one actor's path (ADR-0044: `Turn::logged`), and the `Log` view keeps entries by actor, in parts of seats folded apart (ADR-0011: `BySeat`), with no list across actors. Walking every seat to find what was logged is the pass ADR-0044 avoided.
- **So each part of the view also keeps a ring of its most recent entries,** filled by the same fold that keeps each actor's: each entry with its actor's path and the step it was folded in. The parts stay folded apart, as no part writes to another's ring. The rings keep 2,000 entries between them, a setting beside `most_logged`. An ended actor's entries, and the fault that ended it, are in the ring with the rest.
- **A turn reads the rings since a step,** merged by step, oldest first: within one step, turns ran at once, so the step is the only order between two actors' entries, and none is made up. The read answers the step to read on from, and how many entries had left the rings before it.
- **The logs tool gains this read,** `read_recent`, which needs no actor: an agent reads it to see what the whole engine said without knowing which actor to ask.

### Keys held down

**A key that is down keeps who heard its press,** and its repeats and its release go to them, so a character walking as a screen takes the keys stops. The window losing the keyboard forgets the keys down, as their releases never come. Who hears a press is the declared draw order's to say (ADR-0055: `Keys`).

### Frame statistics

- **The renderer sends each frame's statistics to its subscribers,** only while it has one:
  - `FrameStats`, after each `Render`: the cycle's `elapsed_nanos`, so it lines up with `Tick`; the budget; draws, triangles, and bytes uploaded; GPU memory by what it holds, meshes, textures, targets, and the glyph atlas, as the renderer counts what it made, with what the driver reserved where wgpu reports it; how many meshes, textures, programs, placements, and texts are alive; and how full the glyph atlas is.
  - `GpuTimes`, as a frame's timestamps are mapped back: the same `elapsed_nanos`, and each pass's nanoseconds with its pass's name: the type id placements join it by, and its label, the name of its type's kind (`aether.render.main`), which a frame's passes may not repeat and which `render_stats` shows. Not sent on a device without timestamps.
- **The budget is the frame time the program aims at:** for `capped:N`, a second over N; for `fifo`, the refresh of the monitor the window is on, as winit reports it, read again as each frame is acquired, since Wayland names a window's monitor only once its first frame is shown, with no event as it does or as the window moves to another, and 60 Hz stands in until it is known; for `uncapped`, the monitor's refresh too, drawn as a reference rather than a limit. In the browser, the refresh is measured from the frames' own intervals.
- **The adapter, its backend, and its driver** are answered once to `DescribeGpu`, which `render_stats` asks as it begins and answers with each frame's statistics: its `adapter`, `name`, `backend`, `driver`, and `driver_info`.
- **`render_stats` is a tool** that answers the latest `FrameStats` and `GpuTimes`, so an agent reads how a program draws without a screenshot.

### Memory

**`EngineStats`, which the substrate answers, has a figure for each limit the engine can hit:**

- **process:** the resident memory the operating system reports for the program; in the browser, the script heap it exposes; or unknown;
- **blobs:** the bytes the blob store holds, with its limit;
- **backlog:** the most bytes any one actor has waiting unsent, with that actor's limit;
- **guests:** the memory of every guest, added up.

**Only the engine sees every actor, so it finds the largest itself.** `EngineStats` also answers the eight guests with the most memory and the eight actors with the most bytes unsent, each by path. The substrate keeps them as it folds, as it keeps the totals, so no turn walks the seats and no answer grows with the number of actors.

**How each figure is read:**

- **Process:** each chassis hands the engine its own way of asking, read when a turn reads the figures: `/proc/self/status` on Linux, `proc_pidinfo` on macOS, and in the browser `performance.memory.usedJSHeapSize` where it exists. Elsewhere the figure is a named unknown.
- **Backlog:** what an actor holds unsent is its own state, which the engine cannot see, so the actor tells it with `Turn::holds_unsent(bytes, most)`. That is an effect, folded into a view of its own keyed by the actor's seat, and each part ranks its own actors as it folds. What an actor said last stands until it says again or ends. A TCP connection tells it whenever what its socket has not taken changes, against its `most_unsent_bytes`, and a TLS connection does the same of what its holder wrote and its TCP connection has not yet written.
- **Guests:** a guest's memory is that of an instance of a blob's code in one part, which every actor of the blob seated there shares. The instance is named by the first of those actors. Each part's instances are measured as the part is put back after it runs.
- **The read:** a turn reads the figures with `Turn::engine_stats`, and a guest reads nothing, as it reads no log. The `engine_stats` tool answers them.

### Where it lives

**`Tools` lives in `aethereal-tools`, the key cascade in `aethereal-window`, frame statistics in `aethereal-render`, and `EngineStats` in `aethereal-substrate`.**

## Consequences

- **An engine with no hub holds tools,** so tools can be tested and called in a program that never links.
- **The renderer counts what it makes and draws each frame,** and spends nothing on it while no one subscribes.
- **Changes to decided work:** ADR-0028 gains positional flags and comma lists; ADR-0037's `ToolSheet` gains `flags`; ADR-0038's `Link` holds no tools and forwards `Tools`'s; ADR-0044's `Log` view gains a ring in each part, and its logs tool `read_recent`.
- **Follow-on work this leaves open:** a program that calls a tool from a typed line, by the flags its sheet carries; and pipeline statistics (vertex and fragment invocations), on GPUs that have them.

## Alternatives considered

- **Generic dot paths for every field (`--show.Sheets capture_frame`).** Every tool works with nothing declared, but the paths are long, and a variant with fields is awkward to pick.
- **RON-like nesting (`Sheets([a, b])`).** One rule for any shape, but brackets and quotes to type for every list.
- **A tree of words each tool writes beside its sheet, as Minecraft's Brigadier.** The most freedom, but a second description of each input to keep in step with it, where attributes on the fields cannot drift.
- **A flag for the budget.** It would be wrong the moment the present mode or the monitor changed.
- **A read of every actor's log, by a pass over the seats.** It needs nothing new, but costs a pass over every seat on each read, which ADR-0044 measured at 100 µs for 100,000 seats.
- **One ring for the whole engine.** One order for every entry, but every part's fold would write to it, and the parts are folded apart.
