# Bloomery ADR-0007: Unified Colony Workbench & Studio Desk UX

- **Status:** Accepted
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-stage`, `aethereal-bloomery-desk`, `aethereal-bloomery-desk-ui`, `aethereal-chassis-bloomery`)
- **Depends on:** ADR-0056, ADR-0060, ADR-0062, Bloomery ADR-0001, Bloomery ADR-0002, Bloomery ADR-0003, Bloomery ADR-0004, Bloomery ADR-0005, Bloomery ADR-0006

## 1. Context

Bloomery hosts both the studio workbench (`Desk`) and live interactive guest `Stage`s inside one window. Earlier iterations split projects, stages, swarms, and agents across separate views, forced a permanent `Stage / Canvas` tab with global transport buttons, and coupled workspace chrome to a special `Void` project.

With programmable `#[agent]` colonies (Bloomery ADR-0005), typed `Stage`s (Bloomery ADR-0003), and the `Human` actor `Inbox` (Bloomery ADR-0006), `Desk` needs a single restrained, high-density workbench specification where Projects are pure organizational groupings over Stages and Agents, visual chrome stays whisper-quiet, and both sidebars collapse independently without blocking any workflow.

## 2. Decision

### 2.1 Three-Pane Workbench & Aligned `34px` Horizon
`Desk` renders a symmetric three-pane shell over Views, direct capabilities (`ProtocolRef<ColonyControl>` granted via `GrantColony`, `GitBridge`), and `StageBus` with a continuous `34px` top horizon across all three panes:
- **Top Titlebar (`36px`):** Icon-only **`◧`** Projects sidebar toggle (with tooltip and collapsed attention dot) on the left; host-owned centered **`Production ▾`** Environment Switcher (Section 2.6) alongside the breadcrumb/activity pill (`Project · Stage`); **`⚙`** Settings + icon-only **`◨`** Right Panel toggle (with tooltip and queue dot/count badge) on the right—no top-bar brand stamp.
- **Left Sidebar (Unified Tree):** `34px` **`Projects`** header with a borderless icon-only **`+`** button on the right (immediately creates a new project with its default generated name without auto-entering inline rename; renaming stays available via context menu or double-click), scrollable unified tree, and quiet searchable **`Archive`** footer.
- **Center Stage Area:** `34px` **`LensStrip`** stage tab bar + active `Stage` viewport (rendering the live transparent `bloomery.void_backdrop` directly whenever 0 stage tabs are open).
- **Right Panel:** `34px` **`Chat | Inbox | Files`** tab bar + active pane.

### 2.2 Unified Single Tree (Always-Visible `General`, User Projects, No Phantom `Main`)
- **Clean launch & pure organization:** Fresh launch starts with a single non-deletable **`General`** group expanded at the top of the Projects tree (providing an always-available **`+`** trigger to create standalone Stages or Agents outside any project folder) and zero phantom user projects, stages, or default `Main` agents. User-created Projects appear beneath `General` and hold their own **Stages** and **root Agents** (with spawned child agents nested beneath their parent via continuous `26px` vertical tree guides). Projects are strictly UI organization—an agent's system prompt combines Bloomery's canonical self-editing & colony base instructions with its own `#[agent(prompt = "...")]` / archetype card and never changes with the selected project or stage.
- **Per-project `+` creation:** Each Project row carries a borderless **`+`** button on the right that opens a comfortable **`Agent | Stage`** popover (`320px`) scoped to that Project (borderless `input_bg` tab track, single bordered search input, borderless provider chips, and archetype/stage lists). Clicking tabs or provider chips inside the popover keeps it open; creating an agent immediately selects it and switches Chat to it; dismissing clears stale filter text.
- **Minimal iconography (no folder icons) & 3-step row highlighting:**
  - Project rows (`28px`, radius `6`) carry only a disclosure chevron (`▾`/`▸`), label, `+`, and delete icon. Active projects use `ink_primary` text with no background fill unless collapsed while hiding an active child (in which case the collapsed project row takes `row_selected` / `row_selected_hover`).
  - Stages (`26px`, radius `5`) use a clean rounded square (`▢`), tinted `dot_active` when selected.
  - Persistent Agents use a circle-core mark (`⊙`); Ephemeral Agents use a lighter open ring (`○`).
  - Tree rows use three distinct opaque steps (`clear` -> `row_hover` -> `row_selected` -> `row_selected_hover`), with `ink_primary` text on selected rows across every theme including Washi, and borderless nested icons (`ink_muted` -> `ink_primary` on hover with no hover fill or border).
- **Strict ownership & multi-destination move invariants:** Stages stay strictly inside their creating Project until explicitly moved by the user; Stages and root Agents move strictly **between Project groups** (including `General`; moving a root Agent carries its entire spawned subtree). Dropping onto another Agent or Stage is disallowed, and child agents cannot be detached from their parent—nesting strictly reflects runtime supervision hierarchy, never manual folder sorting. Right-click context menus on both root Agents and open Stages provide a multi-destination **`Move to`** list targeting `General` and every active user project.
- **Instant empty-project deletion & two-choice confirmation:** User projects are folders and are deleted rather than archived (`General` is non-deletable and non-renameable). Clicking a project's delete icon or choosing `Delete Project…` in its context menu deletes an empty project folder immediately without confirmation; if the project holds any open stages, legacy stage, live agents, or draft agents, it opens a crisp 2-choice confirmation modal: **`Delete folder only`** (default/primary action: removes the folder and moves its open stage tabs and root agents into `General`) or **`Delete with contents`** (destructive, `dot_danger`: closes its stage tabs, archives its agents, and deletes the folder). Right-click menus separate destructive actions with a `1px` `header_rim` divider and `dot_danger` ink.
- **Quiet `Archive` footer:** Collapsible, searchable archive drawer filtering both archived agents and archived projects for read-only transcript inspection, one-click `Restore`, and two-step confirmed removal.

### 2.3 Zero-Color-Collision Lifecycle Specification & Attention Bubbling
Selection and runtime status never share a visual channel:
- **Selection** owns row background highlight and bright label text exclusively.
- **Icon color & stroke** owns agent lifecycle state exclusively:
  - `Resting`: muted neutral gray (`0` tokens).
  - `Reflex`: teal pulse (`0`-token Rust handler active).
  - `Thinking`: amber spinning arc (LLM cortex turn active).
  - `Needs You`: rose bold core (waiting on `Human`).
  - `Done`: muted green check (ephemeral finished; shows remaining auto-archive countdown, reset & held while selected).
  - `Paused`: dim dashed hollow ring.
  - `Error`: red `!` (compile or runtime fault).
- **Collapsed attention bubbling:** Collapsed parent agents, collapsed Project groups, and the collapsed `◧ Projects` titlebar button bubble up a single quiet status dot at highest priority (`Error > Needs You > Thinking`) so escalations are never hidden by collapsed trees.

### 2.4 Center Stage Bar (`LensStrip`), Opt-In Playback Controls & Agent Code
- **Per-project closable instanced tabs:** Every center tab (`App`, `File`, `Patch`, `Inbox`) is closable (`104px`–`180px`, horizontal scroll, top accent bar, `×`) and strictly scoped to its owning Project. Stages are created from each project's `+` popover in the left sidebar (no redundant trailing `Stages ▾` dropdown in `LensStrip`). Collapsing both sidebars leaves `LensStrip` and stage controls intact; only explicit `Play` / `F1` enters full-bleed Play Mode (resuming playback automatically with an `Esc` / `F1` exit affordance).
- **Live Void Backdrop on Empty Center:** Closing all stage tabs in a project (or selecting a blank project with 0 open tabs) renders the transparent center cutout showing `bloomery.void_backdrop` directly—no opaque Empty Workspace card blocks the backdrop.
- **The Void stands still while nobody is at it.** Its ocean moves thirty times a second, each a frame drawn, only while it is uncovered and its window has the keyboard. Covered by a tab it is not drawn at all. As the window loses the keyboard it stays as it is, and goes on from there as the person comes back, as its time is its own and not the program's. It hears both from the window itself (`window::Subscribe`), whose first events say how it stands.
- **Opt-in Stage Playback Controls:** The `Pause | Rec | +1 | +5 | +30` playback bar appears **strictly** on stages that handle `StagePlayback` as declared in `aethereal.declared` (Bloomery ADR-0003); static stages, File stages, `Patch` stages, and `Inbox` stages omit it cleanly.
- **An agent's code is a file:** Clicking **`Code`** in an agent's header (or `Open Code` in the tree) opens the Rust file its manifest names in an ordinary read-only `File` tab of the active project (or focuses it if open), as the branch the agent runs from has it: its own `codeBranch`, else the ancestor's it follows, else `engine/main`. The path comes from the host, so an agent whose manifest the host has not read offers neither button, and the desk never guesses one. Agents own their own `#[agent]` self-edits, hot-swaps, and `codeBranch` promotions through colony tools and patches; humans inspect source read-only without manual Customize/Promote/Reset/Hot-Swap buttons.

### 2.5 Right Panel: Unified New Agent Screen, Navigation Trail, Direct Tool Calls, Composer & Files
- **Unified `New agent` / empty chat screen with always-visible composer:** When no agent is active (`None`) or a local `Draft` is open, Chat renders one unified bottom-anchored borderless screen directly above the always-visible composer (`"What should this agent do?"`): a `26px` Hanko stamp + `"New agent"` heading (`"in {project} · works on its own branch"` or `"works on its own branch"`), a `"Start as"` list of the first 5 archetypes (`DefaultAgent` shown as `"General"` and preselected; clicking selects on draft state and focuses the composer without spawning), and a `"Continue"` list of up to 3 recent agents (hidden when empty). Submitting the first message from `None` creates the agent attached to the active project using the selected archetype and immediately submits the prompt. Existing live agents with 0 messages show only their title and branch line.
- **Searchable switcher:** Clicking the active agent title (`● Watchdog ▾`) opens a searchable full-colony agent tree popover matching the Left tree 1-to-1 so users can jump between agents without opening the Left sidebar, paired with `Code` and contextual `Keep` / `Restore` hairline buttons.
- **Collapsible file-path hierarchy trail:** Agents with parents or children display a single-line path strip: `Root › … › Parent › Current` + `[ N children ▾ ]`. Clicking any `›` opens sibling switches, clicking `…` opens collapsed middle ancestors, and clicking `[ N children ▾ ]` navigates downward cleanly even in deep subtrees.
- **Read-only Code Source strip:** Directly beneath the trail, a compact read-only line, there whenever the host has named the agent's file, shows the source file link (opening the file) and inheritance state (`watchdog.rs · Local override`, `Following Watchdog`, or `Following main`).
- **All branches accessible in `Files`:** The `Files` branch picker exposes `engine/main`, `engine/deployed`, `engine/upstream`, and all `branch/*` and `project/*` heads from every project without per-project branch hiding.
- **`<- Back to Inbox` return bar:** Jumping into `Chat` from an `Inbox` alert displays a single quiet `<- Back to Inbox` strip until dismissed or tab-switched.
- **Transcript & direct `/` tool invocation:** Messages distinguish `You`, peer agents (`from Overseer`), and subscribed triggers (`on BuildFailed`), and render clickable typed data links (`skin_falloff.patch`). In the composer, typing **`/`** invokes any `#[tool]` exported by the selected agent directly at `0` tokens.
- **Bloomery Composer (preserved):** Markup attachment chips, `Paint` drawer (`Pen`, `Arrow`, `Box` + 4 ink swatches), `Pin`, live `UI X-Ray` inspector (`Exit X-Ray (Esc)`), `Undo`, `Clear`, `MD` preview, fixed-provider **`Model · Effort`** popover (`High | Med | Low`), `Stop`, and `Send`—strictly backed by per-chat buffers (Bloomery ADR-0004).
- **Settings modal:** Houses Ephemeral auto-archive timer, per-`(provider, model)` compaction & idle-cache TTL, colony guardrails (`max_depth`, autonomous turn cap), File Viewer defaults, Storage stats, and Git remotes.

### 2.6 Host-Owned Environment Switcher (`Production ▾`)
Rendered directly by the native host `ViewportShell` (Bloomery ADR-0002) above replaceable guest WASM so broken candidate `Desk` edits can never trap or obscure navigation:
- **Top titlebar center:** Displays a quiet `1px` neutral hairline **`Production ▾`** pill listing `Production` and every live Branch Environment (`EnvId::Branch`), plus a subtle active-Environment indicator when viewing a Branch Environment (paired with a direct **`← Back to Production`** button).
- **`Observe` vs `Interact` mode with ghost agent cursor:** While viewing a Branch Environment full-window, a compact **`Observe | Interact`** toggle switches between read-only observation (showing a live ghost agent-cursor ring as the agent drives synthetic pointer/key input) and direct human pointer/keyboard interaction.
- **Unconditional `Cmd+0` escape hatch:** Pressing **`Cmd+0`** always snaps the viewport immediately back to `Production` (`Cmd+Shift+[` / `]` cycles Environments), handled in native host code regardless of guest responsiveness.
- **Side-by-side `"Open as Stage"`:** Any Branch Environment entry in the switcher offers **`Open as Stage`**, mounting its exact same offscreen `TextureId` in a closable `EnvPreview` Stage tab inside `Production` so users can inspect Stage or Backdrop changes beside Production `Chat` and `Files`.

## 3. Consequences

- One unified, calm tree eliminates mode switching between separate Projects, Agents, Swarms, and Queues.
- Both sidebars collapse independently without dead-ending Stage launching or Agent switching.
- Restrained `1px` neutral hairline controls, fixed control slots, and strict color separation keep dark-theme visual hierarchy legible even across dense multi-agent colonies.
