# Engine Tools and Sibling Roots

An engine offers tools to its holder (`Tools`, which `Link` forwards to the hub, or `Mcp` inside a hub) through one
`Toolbox<L, Holder>` root (ADR-0053). Each entry in `L` is a concrete `Tool` actor written in the crate that owns the
work it fronts.

Because `Toolbox` checks `Actor::Depends` across every listed tool at compile time (ADR-0059), **forgetting a sibling
root is a compile error, not a runtime failure**. `ToolList` is implemented for tuples up to 8 elements; nest tuples
when listing more than 8 (`Toolbox<((A, B, C, D, E, F, G, H), (I, J)), Tools>`).

## Tools an engine can list (`Toolbox<…, Tools>`)

| Tool actor | Crate (feature) | Tool names offered | Sibling roots required |
| --- | --- | --- | --- |
| `LogsTool` | `aethereal-tools` | `actor_logs`, `read_recent` | *(none)* |
| `EngineStatsTool` | `aethereal-tools` | `engine_stats` | *(none)* |
| `TuningTool<L>` | `aethereal-tools` | `list_tuning`, `tune` | Every root in `L` (each implementing `Tunable`) |
| `ListMountsTool` | `aethereal-files` (`tools`) | `list_mounts` | `Files` |
| `ReadTool` | `aethereal-files` (`tools`) | `read_file` | `Files` |
| `WriteTool` | `aethereal-files` (`tools`) | `write_file` | `Files` |
| `LibraryTool` | `aethereal-library` (`tools`) | `publish`, `upgrades` | `Library` |
| `PaceTool` | `aethereal-pace` | `set_pace`, `advance` | `Pacer` |
| `WindowTool` | `aethereal-window` | `list_windows`, `resize_window`, `move_window`, `set_window_mode` | `Windows` |
| `InputTool` | `aethereal-window` | `send_input` | `Windows` (which spawns `Window` children) |
| `StatsTool` | `aethereal-render` | `render_stats` | `Renderer` |
| `TargetTool` | `aethereal-render` | `read_target` | `Renderer` |
| `CaptureTool` | `aethereal-render` | `capture_frame` | `Pacer`, `Renderer` |
| `RecordTool` | `aethereal-render` | `record_clip` | `Pacer`, `Renderer`, `Files` |
| `DaemonsTools` | `aethereal-daemons` (`host`) | `list_daemons`, `start_daemon`, `stop_daemon`, `restart_daemon` | `Daemons` (provides `ProtocolRef<DaemonsControl>`) |
| `ScreensTools` | `aethereal-ui` (`board`) | `pin_screen`, `unpin_screen`, `reorder_screen`, `list_screens`, `inspect_screen`, `drive_screen` | `Screens<D>` (provides `ProtocolRef<BoardControl>`) |

Remember to also list `Tools` itself (the holder) before `Toolbox<…, Tools>`, and `Tcp` + `Link` if the engine links to
a hub.

## Tools a hub lists (`Toolbox<…, Mcp>`)

| Tool actor | Crate (feature) | Tool names offered | Sibling roots required |
| --- | --- | --- | --- |
| `EngineTools` | `aethereal-link` (`tools`) | `list_engines`, `describe_engine`, `call_tool`, `mint_token`, `spawn_engine`, `place_modules`, `terminate_engine`, `grant_engine`, `revoke_engine` | `Engines` (plus `Store` and `Processes` for spawning) |
| `StoreTools` | `aethereal-store` (`tools`) | `check_in`, `list_stored`, `pin`, `unpin` | `Store` |
| `SessionsTools` | `aethereal-sessions` (`tools`) | `new_session`, `message_session`, `read_session`, `list_sessions`, `interrupt_session`, `hibernate_session`, `wake_session`, `archive_session` | `Sessions` (plus `Docker`, `Files`, and `Git`) |
| `DescribeHubTool` | `aethereal-hub` | `describe_hub` | *(none)* |

## Watch `EngineSettings::read_limit`

`EngineSettings::default().read_limit` is `ARENA_BYTES`, 64 KiB: what one arena holds. An `Offer` carrying a tool's
`ToolSheet` (schemas, flag help, and descriptions) fits within it, but a program that lowers `read_limit` must keep it
above its largest offer, or a `Tools` or `Mcp` root cannot read the toolbox's offers. When linked to a hub, set it to
`link.most_bytes`.

## Example: listing tools and querying `Tools`

Here a headless program sets `read_limit`, lists `Tools`, `Files`, and a `Toolbox` with `ReadTool`, `LogsTool`, and
`EngineStatsTool`, then settles and asks `Tools` for `ListTools`:

```rust
use aethereal_actor::Answered;
use aethereal_chassis_headless::Headless;
use aethereal_files::{Files, ReadTool};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tools::{EngineStatsTool, ListTools, LogsTool, Toolbox, Tools};

fn main() -> Result<(), Unheard> {
    let engine = EngineSettings { read_limit: 1 << 16, ..EngineSettings::default() };
    let program = Headless::program()
        .with_engine(engine)
        .root::<Tools>()
        .root::<Files>()
        .root::<Toolbox<(ReadTool, LogsTool, EngineStatsTool), Tools>>();

    let mut harness = Harness::of(program)?;
    harness.settle();

    let tools = harness.root::<Tools>();
    let asked = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(asked)? else {
        panic!("Tools answered ListTools");
    };

    let names: Vec<&str> = sheets.tools.iter().map(|sheet| sheet.name.as_str()).collect();
    assert_eq!(names, ["actor_logs", "engine_stats", "read_file", "read_recent"]);
    Ok(())
}
```
