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
`Desk` renders a symmetric three-pane shell over `StageBus` with a continuous `34px` top horizon across all three panes:
- **Top Titlebar (`38px`):** Blossom stamp (`✿`) + **`◧ Projects`** toggle (with attention dot when collapsed) on the left; centered breadcrumb/activity pill (`Project · Stage`); **`⚙`** Settings + **`◨ Panel`** toggle on the right.
- **Left Sidebar (Unified Tree):** `34px` **`Projects`** header with a quiet **`+`** icon button on the right (immediately creates a new project in the tree and focuses inline rename—no modal name form), scrollable unified tree, and quiet searchable **`Archive`** footer.
- **Center Stage Area:** `34px` **`LensStrip`** stage tab bar + active `Stage` viewport (or calm Empty Workspace card when 0 tabs are open).
- **Right Panel:** `34px` **`Chat | Inbox | Files`** tab bar + active pane.

### 2.2 Unified Single Tree (User Projects, No Built-in `General` or Phantom `Main`)
- **Clean launch & pure organization:** Fresh launch starts with an empty Projects tree (showing a calm empty-tree call to action to create a Project or Agent) and no forced built-in `General`/`Void` project row or phantom default `Main` agent. User-created Projects hold their own **Stages** and **root Agents** (with spawned child agents nested beneath their parent via quiet vertical tree guides), while ungrouped top-level agents sit cleanly outside any project folder. Projects are strictly UI organization—an agent's system prompt comes solely from its own `#[agent(prompt = "...")]` / archetype card and never changes with the selected project or stage.
- **Per-project `+` creation:** Hovering any Project row reveals a subtle **`+`** button on the right that opens a roomy **`Agent | Stage`** popover (`~352px`) scoped to that Project (archetype filter + creation-time provider picker on `Agent`; deployed stage filter on `Stage`). Clicking tabs or provider chips inside the popover keeps it open; creating an agent immediately selects it and switches Chat to it; dismissing clears stale filter text.
- **Minimal iconography (no folder icons):**
  - Project rows carry only a disclosure chevron (`▾`/`▸`) and label.
  - Stages use a clean rounded square (`▢`).
  - Persistent Agents use a circle-core mark (`⊙`); Ephemeral Agents use a lighter open ring (`○`).
- **Strict Drag & Drop & ownership invariants:** Stages stay strictly inside their creating Project until explicitly moved by the user; Stages and root Agents drag strictly **between Project groups** (moving a root Agent carries its entire spawned subtree). Dropping onto another Agent or Stage is disallowed, and child agents cannot be dragged out of their parent—nesting strictly reflects runtime supervision hierarchy, never manual folder sorting.
- **Context menus & inline rename:** Right-clicking Projects (`New Agent...`, `New Stage...`, `Rename`, `Delete Project` cleanly unparenting root agents to top level and closing the project's stage tabs), Stages (`Rename`, `Close Stage`), Agents (`Open Code`, `Rename`, `Keep`, `Stop Turn`, `Pause`/`Resume`, `Archive`), Archived agents (`Restore`), and empty tree space (`New Agent...`, `New Stage...`, `New Project`). Pressing `Escape` during the initial inline rename of a freshly created project cancels and removes the unconfirmed placeholder project.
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

### 2.4 Center Stage Bar (`LensStrip`), Opt-In Playback Controls & Code Stages
- **Per-project closable instanced tabs:** Every center tab (`App`, `File`, `Code`, `Patch`, `Inbox`) is closable (`104px`–`180px`, horizontal scroll, top accent bar, `×`) and strictly scoped to its owning Project. Stages are created from each project's `+` popover in the left sidebar (no redundant trailing `Stages ▾` dropdown in `LensStrip`). Collapsing both sidebars leaves `LensStrip` and stage controls intact; only explicit `Play` / `F1` enters full-bleed Play Mode (resuming playback automatically with an `Esc` / `F1` exit affordance).
- **Calm Empty Workspace:** Closing all tabs in a project shows a restrained Empty Workspace card (no forced `Blank stage` canvas).
- **Opt-in Stage Playback Controls:** The `Pause | Rec | +1 | +5 | +30` playback bar appears **strictly** on stages that handle `StagePlayback` as declared in `aethereal.declared` (Bloomery ADR-0003); static stages, File stages, Code stages, `Patch` stages, and `Inbox` stages omit it cleanly.
- **Code Stage:** Clicking **`Code`** in an agent's header (or `Open Code` in the tree) opens a Code Stage tab in the active project (or focuses it if open). Editing lazily opens a local `codeBranch` override on persistent agents and exposes **`Promote to <ancestor | main>`**, **`Reset`**, **`Hot-Swap`**, and stub scaffolding (`DefaultAgent` -> custom `#[agent]` `.rs` file).

### 2.5 Right Panel: Agent Chat, Navigation Trail, Direct Tool Calls & Composer
- **Header, empty-chat state & searchable switcher:** When no agent is selected, Chat shows a calm empty state (`Select or create an agent`). Clicking the active agent title (`● Watchdog ▾`) opens a searchable full-colony agent tree popover matching the Left tree 1-to-1 so users can jump between agents without opening the Left sidebar, paired with `Code` and contextual `Keep` / `Restore` hairline buttons.
- **Collapsible file-path hierarchy trail:** Agents with parents or children display a single-line path strip: `Root › … › Parent › Current` + `[ N children ▾ ]`. Clicking any `›` opens sibling switches, clicking `…` opens collapsed middle ancestors, and clicking `[ N children ▾ ]` navigates downward cleanly even in deep subtrees.
- **Always-visible Code Source strip:** Directly beneath the trail, a compact line shows the active source file and inheritance state (`watchdog.rs · Local override [Promote -> main]`, `Following Watchdog`, or `Following main`).
- **`<- Back to Inbox` return bar:** Jumping into `Chat` from an `Inbox` alert displays a single quiet `<- Back to Inbox` strip until dismissed or tab-switched.
- **Transcript & direct `/` tool invocation:** Messages distinguish `You`, peer agents (`from Overseer`), and subscribed triggers (`on BuildFailed`), and render clickable typed data links (`skin_falloff.patch`). In the composer, typing **`/`** invokes any `#[tool]` exported by the selected agent directly at `0` tokens.
- **Bloomery Composer (preserved):** Markup attachment chips, `Paint` drawer (`Pen`, `Arrow`, `Box` + 4 ink swatches), `Pin`, live `UI X-Ray` inspector (`Exit X-Ray (Esc)`), `Undo`, `Clear`, `MD` preview, fixed-provider **`Model · Effort`** popover (`High | Med | Low`), `Stop`, and `Send`—strictly backed by per-chat buffers (Bloomery ADR-0004).
- **Settings modal:** Houses Ephemeral auto-archive timer, per-`(provider, model)` compaction & idle-cache TTL, colony guardrails (`max_depth`, autonomous turn cap), File Viewer defaults, Storage stats, and Git remotes.

## 3. Consequences

- One unified, calm tree eliminates mode switching between separate Projects, Agents, Swarms, and Queues.
- Both sidebars collapse independently without dead-ending Stage launching or Agent switching.
- Restrained `1px` neutral hairline controls, fixed control slots, and strict color separation keep dark-theme visual hierarchy legible even across dense multi-agent colonies.
