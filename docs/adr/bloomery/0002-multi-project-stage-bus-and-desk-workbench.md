# Bloomery ADR-0002: Multi-Project `StageBus` & Studio Desk Workbench

- **Status:** Accepted (amended by [Bloomery ADR-0008](0008-unified-project-workspace-and-runnable-file-tabs.md): permanent `Stage` tab replaced by closable instanced tabs + contextual runnable-app header controls)
- **Scope:** Bloomery (`aethereal-bloomery-stage`, `aethereal-bloomery-desk`, `aethereal-bloomery-desk-ui`, `aethereal-chassis-bloomery`)

## Context

Bloomery hosts both the studio shell itself and interactive guest applications (such as games, shaders, and imported `.bloom` projects) inside one window. Early prototypes treated the primary chat session as a single global "main" thread separate from "workers," mixed shell controls with stage chrome, and made switching projects or running concurrent peer agents feel bolted on.

We need a single coherent workspace model where:
- Every project—including `Void` (the studio/application project itself)—shares the exact same workbench layout and patch-queue discipline.
- Each project owns its own peer agents (with no rigid "main vs worker" class divide) and lazy draft tabs so nothing allocates a branch or session until a prompt is actually sent.
- Top-level chrome stays symmetric, predictable, and decoupled from whichever guest screen is currently running in the center stage.

## Decision

1. **Multi-project coordination over `StageBus` (`aethereal-bloomery-stage`):**
   - `StageBus` is the shared coordination actor between the live host, `CorkBoard` (`aethereal-ui`), `QueueBridge`, and `Desk`.
   - Stages are registered and switched via typed `StageBusCommand` messages (`SelectStage`, `RegisterImportedStage`, `CreateBlankStage`, `RenameStage`, `ArchiveStage`, `RestoreStage`, `DeleteStage`, etc.), keeping `Desk` completely decoupled from how individual stage screens are pinned or compiled.
   - **Bidirectional stage protocol, `trait Stage`, and host-assigned durable project identity:** Every project's `ProjectId` is assigned once by the host (on blank-stage creation, `.bloom` import, or first pin) and persisted durably in the journal (`StagePinned`) so it remains identical across restarts, Sabi auto-rebuilds, and hot-swaps. The host binds each pinned project screen's `ActorPath` to its `ProjectId` via `BindStageActor` (outside `StageGuest`). Guest stages never hardcode or see `ProjectId` or `STAGE_ID`: the contract is strictly bidirectional through `StageGuest` (outbound `stage -> StageBus`: `SubscribeStage`, `PublishStageState`, `OfferStageTools`, `WithdrawStageTools`) and `StageActor` (inbound `StageBus`/`CorkBoard -> stage`: `StageControl`, `Unpin`, enforced by `StageBus::subscribe_stage`'s `Speaks<StageActor>` guard). Stages implement `aethereal_bloomery_stage::Stage`, invoke `aethereal_bloomery_stage::stage!(MyStage);`, declare `#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]`, and call `stage::begin` / `stage::publish` so lifecycle wiring and conformance are compile-time verified and multiple instances of the same stage guest run side-by-side with zero ID collision.
   - **`Void` is a first-class project** (`StageId::Void`) representing Bloomery's own studio/application workspace rather than a special-case screen. It uses the exact same workbench layout, agent roster, and patch queue as user projects while rendering the void backdrop unless customized.
   - Imported `.bloom` projects (`StageBusCommand::RegisterImportedStage`, Bloomery ADR-0001) and user-created blank projects appear as ordinary entries in the Projects sidebar with their primary `Stage` lens (or `Canvas` on `Void`) plus instanced Swarm, Review, Agent, History, and File tabs.

2. **Flat per-project peer agents with lazy draft tabs:**
   - Agents are scoped per project (`StageAgentScope`) and presented as peer tabs inside the active project's Chat view rather than a separate global "Main" vs "Workers" hierarchy.
   - Clicking `+` creates a local draft tab (`DraftAgentTab`) and focuses it immediately without spawning an ACP/LLM session or journal branch until the user submits the first prompt.
   - Model selection lives at the bottom of the composer as `<Provider> <Model> <Effort>` (with effort options popping out cleanly and defaulting to `LastUsedAgentConfig`), so switching provider/model/effort before the first turn requires zero upfront dialogs.
   - Each live agent runs on its own isolated journal branch (`branch/desk-<id>`), streams durable transcripts (`read_agent_transcript`), supports live interruption/stop, compaction (`/compact`), hibernation, archiving, and restoration.

3. **Symmetric three-column Studio Desk workbench (`aethereal-bloomery-desk`):**
   - **Titlebar & borderless chrome:** `WindowSettings { decorations: false }` with custom drag strip, perimeter `WindowResizeEdge` handles, independent `Projects` (left) and `Panel` (right) toggle buttons, and Settings popover. Toggling the left Projects sidebar and the right Project Panel are strictly independent.
   - **Continuous 32px header horizon:** Left Projects sidebar (`+ New Project` popout offering `New blank project` and `Import .bloom...`), center Stage tabs (`Stage` / `Canvas` plus instanced tabs), and right Project Panel tabs (`Chat | Swarm | Queue | Files | Export`) align on one continuous 32px top bar.
   - **Right Project Panel (`DrawerTab`):** Consolidates per-project workflows—`Chat` (peer agent tabs, markdown/tool timeline, composer, stage transport deck), `Queue` (patch review queue), `Files` (workspace tree & code viewer), and `Export` (`.bloom Bundle` live export alongside upcoming `Desktop App`, `Web App`, and `Project Source Files` targets)—leaving the center viewport exclusively for the live stage or an active instanced lens (Swarm, Review, Agent, History, or File).
   - **Fearless UI defaults:** Large timelines and lists rely on `aethereal-ui` viewport residency and lazy flex layout; persistent counters (such as `Archived (0)`) stay in fixed positions rather than hiding and shifting layout; secondary controls use restrained dark-theme chrome that fills on hover.

## Consequences

- Adding new project types (blank projects, standalone `.bloom` bundles, or future sample templates) requires no special-case Desk layouts—registering a stage on `StageBus` automatically gives it sidebar presence, its `Stage` lens and instanced center tabs, peer chats, patch queue filtering, and `Export` support.
- Bloomery boots cleanly on `Void` with only `CorkBoard<(VoidBackdrop, Desk)>` mounted; sample projects (`Pong`, `Particle Sandbox`) are packaged as standalone `.bloom` bundles (`bloomery pack-samples`) and opened dynamically on demand without changing `StageBus` or `Desk` layout contracts.
- All user-initiated and agent-initiated mutations remain isolated to per-agent branches until reviewed and merged through the Patch Queue (Bloomery ADR-0003).

## Alternatives considered

- **Global singleton Main orchestrator with separate Worker list:** Rejected because it created awkward dual UI surfaces and broke per-project mental models when switching between Void and user projects.
- **Separate popout side drawer beside Chat for Queue/Files:** Rejected in favor of unified `Chat | Queue | Files | Export` tabs inside the single right Project Panel to preserve center stage real estate and eliminate competing slide-out chrome.
- **Dedicated top-bar buttons for Import/Export:** Rejected because adding extra rows to the left sidebar broke the 32px header horizon; moving Import into the `+ New Project` popout and Export into the right panel's 4th tab keeps symmetry intact and scales naturally to multiple export targets.
