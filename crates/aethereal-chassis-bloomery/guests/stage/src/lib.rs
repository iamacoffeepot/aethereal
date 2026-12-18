//! Generalized multi-stage coordination and worker/patch queue hub for Bloomery.
//!
//! Unlike a hardcoded FSM, every stage advertises its own optional list of [`StageAction`]s (or none at all), while
//! Bloomery provides universal foreground switching, `Area::inherit` viewport framing, transport (`Pause`/`Run`/`+1`),
//! and worker/patch queue visibility routed through the Main orchestrator.

use aethereal_actor::{Beginning, Ended, Fault, Speaks, Subscribers, Turn, actor};
use aethereal_data::{Bound, Plain, Str, text};

/// Logical-pixel bounding rect assigned to the active board stage in Docked mode.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.stage.rect")]
pub struct StageRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One optional project-declared stage control (for example, a screen jump in Pong or a burst trigger in Sandbox).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.action")]
pub struct StageAction {
    pub id: Str,
    pub label: Str,
    pub active: bool,
}

/// Live state reported by one hosted game or interactive stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.state")]
pub struct StageState {
    pub id: Str,
    pub title: Str,
    pub summary: Str,
    pub actions: Vec<StageAction>,
    pub paused: bool,
    pub active: bool,
    pub tick: u64,
    pub is_blank: bool,
}

/// Lifecycle phase of one background worker job dispatched by Main.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.worker_phase")]
pub enum WorkerPhase {
    #[default]
    Editing,
    Compiling,
    Verifying,
    Done,
    Failed,
}

/// One in-flight background worker monitored in the Queue Drawer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.worker_job")]
pub struct WorkerJob {
    pub id: u64,
    pub stage: Str,
    pub intent: Str,
    pub phase: WorkerPhase,
    pub detail: Str,
    pub recent_steps: Vec<Str>,
    pub stream_preview: Str,
    pub elapsed_seconds: u32,
}

/// Merge compatibility indicator for a ready patch in the Patch Queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.merge_status")]
pub enum MergeStatus {
    #[default]
    Clean,
    Overlaps,
}

/// One completed worker patch waiting in the Patch Queue for Main to review, merge, and apply.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.queued_patch")]
pub struct QueuedPatch {
    pub id: u64,
    pub stage: Str,
    pub title: Str,
    pub summary: Str,
    pub branch: Str,
    pub files_touched: Str,
    pub merge_status: MergeStatus,
    pub previewing: bool,
    pub diff_lines: Vec<Str>,
    pub sabi_cost: Str,
    pub sabi_attention: Str,
}

/// Aggregated multi-stage and worker/patch queue snapshot pushed from [`StageBus`] to `Desk`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.hub_snapshot")]
pub struct StageHubSnapshot {
    pub active_stage: Option<Str>,
    pub stages: Vec<StageState>,
    pub workers: Vec<WorkerJob>,
    pub patches: Vec<QueuedPatch>,
}

/// Control messages forwarded from [`StageBus`] to subscribed stages.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.control")]
pub enum StageControl {
    /// Selects which stage id is foreground (`None` means the calm Void canvas).
    SetActiveStage(Option<Str>),
    /// Pauses or resumes simulation and game hotkeys on `stage`.
    SetPaused { stage: Str, paused: bool },
    /// Advances `stage` by `count` deterministic 1/60s frames.
    StepFrames { stage: Str, count: u32 },
    /// Fires one project-declared [`StageAction`] on `stage`.
    TriggerAction { stage: Str, action: Str },
    /// Switches themed void/stage surfaces between Sumi Dark (`true`) and Washi Light (`false`).
    SetThemeDark(bool),
}

/// Commands sent from `Desk` to [`StageBus`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.bus_command")]
pub enum StageBusCommand {
    SelectStage(Option<Str>),
    CreateBlankStage { title: Str },
    RenameStage { id: Str, title: Str },
    SetStageRect(Option<StageRect>),
    SetPaused(bool),
    StepFrames(u32),
    TriggerAction { stage: Str, action: Str },
    SeedDemoQueue,
    CancelWorker(u64),
    TogglePreviewPatch(u64),
    DiscardPatch(u64),
    CompletePatch(u64),
    SetThemeDark(bool),
}

/// Native host layout commands forwarded from [`StageBus`] to `StageFrameBridge` / `CorkBoard`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.frame_update")]
pub enum StageFrameUpdate {
    SetRect(Option<StageRect>),
    SetActivePin(Option<Str>),
}

/// Sent by a stage guest on startup so it receives [`StageControl`] commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_stage")]
pub struct SubscribeStage;

/// Sent by `Desk` on startup so it receives [`StageHubSnapshot`] updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_observer")]
pub struct SubscribeObserver;

/// Sent by `StageFrameBridge` on startup so it forwards layout updates to `CorkBoard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_frame_bridge")]
pub struct SubscribeFrameBridge;

/// Configuration for [`StageBus`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.bus_config")]
pub struct StageBusConfig;

type StageHearing = (StageControl,);
type ObserverHearing = (StageHubSnapshot,);
type FrameBridgeHearing = (StageFrameUpdate,);

/// Root pub-sub coordinator connecting `Desk`, hosted stages, and `CorkBoard` framing.
#[derive(Bound)]
#[kind(name = "bloomery.stage.bus")]
pub struct StageBus {
    stages: Subscribers<StageHearing>,
    observers: Subscribers<ObserverHearing>,
    frame_bridges: Subscribers<FrameBridgeHearing>,
    active_stage: Option<Str>,
    stage_rect: Option<StageRect>,
    stage_states: Vec<StageState>,
    workers: Vec<WorkerJob>,
    patches: Vec<QueuedPatch>,
    title_overrides: Vec<(Str, Str)>,
    next_job_id: u64,
    next_blank_stage: u32,
    theme_dark: bool,
}

impl StageBus {
    fn active_board_pin(&self) -> Option<Str> {
        let active = self.active_stage.as_ref()?;
        let is_blank = self.stage_states.iter().any(|item| &item.id == active && item.is_blank);
        if is_blank {
            None
        } else {
            Some(active.clone())
        }
    }

    fn snapshot(&self) -> StageHubSnapshot {
        StageHubSnapshot {
            active_stage: self.active_stage.clone(),
            stages: self.stage_states.clone(),
            workers: self.workers.clone(),
            patches: self.patches.clone(),
        }
    }

    fn broadcast_snapshot(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(&self.observers).send(&self.snapshot())?;
        Ok(())
    }

    fn create_blank_stage(&mut self, title: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.next_blank_stage;
        self.next_blank_stage = self.next_blank_stage.saturating_add(1);
        let id = text!("stage-{number}");
        let trimmed = title.as_str().trim();
        let resolved_title = if trimmed.is_empty() {
            text!("Stage {number}")
        } else {
            Str::copy_str(trimmed)
        };
        for state in &mut self.stage_states {
            state.active = false;
        }
        self.stage_states.push(StageState {
            id: id.clone(),
            title: resolved_title,
            summary: Str::from_static("Blank stage · Ready to build"),
            actions: Vec::new(),
            paused: false,
            active: true,
            tick: 0,
            is_blank: true,
        });
        self.active_stage = Some(id.clone());
        turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(None))?;
        turn.to(&self.stages).send(&StageControl::SetActiveStage(Some(id)))?;
        self.broadcast_snapshot(turn)
    }

    fn rename_stage(&mut self, id: &Str, title: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let trimmed = title.as_str().trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let renamed = Str::copy_str(trimmed);
        if let Some((_, existing_override)) = self.title_overrides.iter_mut().find(|(k, _)| k == id) {
            *existing_override = renamed.clone();
        } else {
            self.title_overrides.push((id.clone(), renamed.clone()));
        }
        if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == *id) {
            state.title = renamed;
        }
        self.broadcast_snapshot(turn)
    }

    fn seed_demo_queue(&mut self) {
        if !self.workers.is_empty() || !self.patches.is_empty() {
            return;
        }
        let w1 = self.next_job_id;
        self.next_job_id += 1;
        let w2 = self.next_job_id;
        self.next_job_id += 1;
        let p1 = self.next_job_id;
        self.next_job_id += 1;
        let p2 = self.next_job_id;
        self.next_job_id += 1;

        self.workers.push(WorkerJob {
            id: w1,
            stage: Str::from_static("pong"),
            intent: Str::from_static("Add multiball powerup & speed trail"),
            phase: WorkerPhase::Compiling,
            detail: Str::from_static("Sabi emit.wasm 1/1 · guests/pong/src/lib.rs"),
            recent_steps: vec![
                Str::from_static("Read guests/pong/src/lib.rs"),
                Str::from_static("Edit guests/pong/src/lib.rs (+24 -6)"),
                Str::from_static("Sabi emit.wasm 1/1"),
            ],
            stream_preview: Str::from_static("Compiling aethereal-bloomery-pong v0.1.0 (wasm32)..."),
            elapsed_seconds: 19,
        });
        self.workers.push(WorkerJob {
            id: w2,
            stage: Str::from_static("sandbox"),
            intent: Str::from_static("Add magnetic attractor cursor mode"),
            phase: WorkerPhase::Editing,
            detail: Str::from_static("edit guests/sandbox/src/lib.rs (+42 -6)"),
            recent_steps: vec![
                Str::from_static("Read guests/sandbox/src/lib.rs"),
                Str::from_static("Edit guests/sandbox/src/lib.rs (+42 -6)"),
            ],
            stream_preview: Str::from_static("Wiring pointer attractor force vector into step()..."),
            elapsed_seconds: 7,
        });
        self.patches.push(QueuedPatch {
            id: p1,
            stage: Str::from_static("pong"),
            title: Str::from_static("Neon gold ball & hit flash"),
            summary: Str::from_static(
                "Adds warm gold ball tint and subtle paddle impact flash; verified via offscreen Frame::Texture capture.",
            ),
            branch: Str::from_static("branch/worker-pong-gold-ball"),
            files_touched: Str::from_static("guests/pong/src/lib.rs (+28 -5)"),
            merge_status: MergeStatus::Clean,
            previewing: false,
            sabi_cost: Str::from_static("3 steps · +1.4 KiB wasm · 1 crate"),
            sabi_attention: Str::from_static("0 defects · 1 hotspot (salience 34) · 2 discharged by Sabi Cost"),
            diff_lines: demo_gold_ball_diff(),
        });
        self.patches.push(QueuedPatch {
            id: p2,
            stage: Str::from_static("pong"),
            title: Str::from_static("Adaptive AI difficulty curve"),
            summary: Str::from_static(
                "Scales AI tracking speed smoothly with rally count; overlaps paddle physics in guests/pong/src/lib.rs.",
            ),
            branch: Str::from_static("branch/worker-pong-ai-curve"),
            files_touched: Str::from_static("2 files (+18 -5)"),
            merge_status: MergeStatus::Overlaps,
            previewing: false,
            sabi_cost: Str::from_static("1 regression O(1)->O(n) · 0 allocs · StaticMir"),
            sabi_attention: Str::from_static("1 defect (salience 84) · 1 hotspot (salience 62) · 4 callers"),
            diff_lines: demo_ai_curve_diff(),
        });
    }
}

fn demo_gold_ball_diff() -> Vec<Str> {
    [
        "--- a/guests/pong/src/lib.rs",
        "+++ b/guests/pong/src/lib.rs",
        "@@ -44,6 +44,9 @@ const COURT_HEIGHT: f32 = 420.0;",
        " const PADDLE_SPEED: f32 = 340.0;",
        " const BALL_RADIUS: f32 = 7.0;",
        "-const BALL_COLOUR: Colour = Colour::opaque(0.92, 0.94, 0.98);",
        "+const BALL_GOLD: Colour = Colour::opaque(0.95, 0.72, 0.22);",
        "+const HIT_FLASH_COLOUR: Colour = Colour::opaque(1.00, 0.94, 0.78);",
        "+const HIT_FLASH_TICKS: u8 = 6;",
        " ",
        "@@ -188,6 +191,7 @@ pub struct Pong {",
        "     ball_vx: f32,",
        "     ball_vy: f32,",
        "+    hit_flash_ticks: u8,",
        "     rally: u32,",
        " }",
        " ",
        "@@ -312,9 +316,13 @@ impl Pong {",
        "         if hit_left || hit_right {",
        "             self.ball_vx = -self.ball_vx * 1.04;",
        "             self.rally = self.rally.saturating_add(1);",
        "+            self.hit_flash_ticks = HIT_FLASH_TICKS;",
        "         }",
        "-        let ball_colour = BALL_COLOUR;",
        "+        let ball_colour = if self.hit_flash_ticks > 0 {",
        "+            self.hit_flash_ticks -= 1;",
        "+            HIT_FLASH_COLOUR",
        "+        } else {",
        "+            BALL_GOLD",
        "+        };",
        "--- a/guests/pong/src/render.rs",
        "+++ b/guests/pong/src/render.rs",
        "@@ -78,5 +78,9 @@ pub fn draw_ball(ball: &BallState, draws: &mut Draws) {",
        "     let radius = BALL_RADIUS;",
        "-    draws.circle(ball.pos, radius, ball.colour);",
        "+    if ball.hit_flash_ticks > 0 {",
        "+        draws.circle(ball.pos, radius + 3.0, Colour { alpha: 0.28, ..HIT_FLASH_COLOUR });",
        "+    }",
        "+    draws.circle(ball.pos, radius, ball.colour);",
        " }",
    ]
    .into_iter()
    .map(Str::from_static)
    .collect()
}

fn demo_ai_curve_diff() -> Vec<Str> {
    [
        "--- a/guests/pong/src/lib.rs",
        "+++ b/guests/pong/src/lib.rs",
        "@@ -292,11 +292,16 @@ impl Pong {",
        "     fn step_ai(&mut self, delta_seconds: f32) {",
        "-        let ai_speed = PADDLE_SPEED * 0.78;",
        "+        let rally_boost = (self.rally.min(12) as f32) * 0.025;",
        "+        let ai_speed = PADDLE_SPEED * (0.72 + rally_boost);",
        "+        let deadzone = (10.0 - rally_boost * 18.0).max(3.5);",
        "         let target_y = self.ball_y;",
        "-        if (target_y - self.right_paddle_y).abs() > 8.0 {",
        "+        if (target_y - self.right_paddle_y).abs() > deadzone {",
        "             let dir = (target_y - self.right_paddle_y).signum();",
        "             self.right_paddle_y += dir * ai_speed * delta_seconds;",
        "         }",
        "     }",
        "--- a/guests/pong/src/ai_tuning.rs",
        "+++ b/guests/pong/src/ai_tuning.rs",
        "@@ -12,4 +12,11 @@ pub fn rally_profile(rally: u32) -> f32 {",
        "-    0.78",
        "+    let mut weight = 0.72_f32;",
        "+    for step in 0..rally.min(12) {",
        "+        weight += 0.025 / (1.0 + (step as f32) * 0.08);",
        "+    }",
        "+    weight",
        " }",
    ]
    .into_iter()
    .map(Str::from_static)
    .collect()
}

#[actor]
impl StageBus {
    #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
    fn begin(_: StageBusConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            stages: Subscribers::new(),
            observers: Subscribers::new(),
            frame_bridges: Subscribers::new(),
            active_stage: Some(Str::from_static("pong")),
            stage_rect: None,
            stage_states: Vec::new(),
            workers: Vec::new(),
            patches: Vec::new(),
            title_overrides: Vec::new(),
            next_job_id: 1,
            next_blank_stage: 1,
            theme_dark: true,
        })
    }

    #[tell]
    fn subscribe_stage(
        &mut self,
        _: SubscribeStage,
        turn: &mut Turn<'_, Self, Speaks<StageHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.stages.subscribe(turn, who) {
            turn.to(who).send(&StageControl::SetActiveStage(self.active_stage.clone()))?;
            turn.to(who).send(&StageControl::SetThemeDark(self.theme_dark))?;
        }
        Ok(())
    }

    #[tell]
    fn subscribe_observer(
        &mut self,
        _: SubscribeObserver,
        turn: &mut Turn<'_, Self, Speaks<ObserverHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.observers.subscribe(turn, who) {
            turn.to(who).send(&self.snapshot())?;
        }
        Ok(())
    }

    #[tell]
    fn subscribe_frame_bridge(
        &mut self,
        _: SubscribeFrameBridge,
        turn: &mut Turn<'_, Self, Speaks<FrameBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.frame_bridges.subscribe(turn, who) {
            turn.to(who).send(&StageFrameUpdate::SetActivePin(self.active_board_pin()))?;
            turn.to(who).send(&StageFrameUpdate::SetRect(self.stage_rect))?;
        }
        Ok(())
    }

    #[tell]
    fn report_state(&mut self, mut state: StageState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some((_, custom_title)) = self.title_overrides.iter().find(|(id, _)| *id == state.id) {
            state.title = custom_title.clone();
        }
        if let Some(existing) = self.stage_states.iter_mut().find(|item| item.id == state.id) {
            *existing = state;
        } else {
            self.stage_states.push(state);
            self.stage_states.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        }
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn command(&mut self, command: StageBusCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match command {
            StageBusCommand::SelectStage(target) => {
                self.active_stage.clone_from(&target);
                for state in &mut self.stage_states {
                    state.active = target.as_ref().is_some_and(|id| id == &state.id);
                }
                let board_pin = self.active_board_pin();
                turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(board_pin))?;
                turn.to(&self.stages).send(&StageControl::SetActiveStage(target))?;
                self.broadcast_snapshot(turn)?;
            }
            StageBusCommand::CreateBlankStage { title } => {
                self.create_blank_stage(&title, turn)?;
            }
            StageBusCommand::RenameStage { id, title } => {
                self.rename_stage(&id, &title, turn)?;
            }
            StageBusCommand::SetStageRect(rect) => {
                self.stage_rect = rect;
                turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetRect(rect))?;
            }
            StageBusCommand::SetPaused(paused) => {
                if let Some(stage) = self.active_stage.clone() {
                    if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == stage) {
                        state.paused = paused;
                    }
                    turn.to(&self.stages).send(&StageControl::SetPaused { stage, paused })?;
                    self.broadcast_snapshot(turn)?;
                }
            }
            StageBusCommand::StepFrames(count) => {
                let steps = count.clamp(1, 300);
                if let Some(stage) = self.active_stage.clone() {
                    if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == stage) {
                        state.tick = state.tick.saturating_add(u64::from(steps));
                    }
                    turn.to(&self.stages).send(&StageControl::StepFrames { stage, count: steps })?;
                    self.broadcast_snapshot(turn)?;
                }
            }
            StageBusCommand::TriggerAction { stage, action } => {
                turn.to(&self.stages).send(&StageControl::TriggerAction { stage, action })?;
            }
            StageBusCommand::SeedDemoQueue => {
                self.seed_demo_queue();
                self.broadcast_snapshot(turn)?;
            }
            StageBusCommand::CancelWorker(id) => {
                self.workers.retain(|job| job.id != id);
                self.broadcast_snapshot(turn)?;
            }
            StageBusCommand::TogglePreviewPatch(id) => {
                for patch in &mut self.patches {
                    if patch.id == id {
                        patch.previewing = !patch.previewing;
                    } else {
                        patch.previewing = false;
                    }
                }
                self.broadcast_snapshot(turn)?;
            }
            StageBusCommand::DiscardPatch(id) | StageBusCommand::CompletePatch(id) => {
                self.patches.retain(|patch| patch.id != id);
                self.broadcast_snapshot(turn)?;
            }
            StageBusCommand::SetThemeDark(dark) => {
                self.theme_dark = dark;
                turn.to(&self.stages).send(&StageControl::SetThemeDark(dark))?;
            }
        }
        Ok(())
    }

    #[ended]
    #[allow(clippy::unnecessary_wraps, reason = "actor ended returns Result")]
    fn ended(&mut self, ended: Ended, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stages.ended(&ended);
        self.observers.ended(&ended);
        self.frame_bridges.ended(&ended);
        Ok(())
    }
}

#[cfg(feature = "host")]
impl<H: aethereal_substrate::Host> aethereal_substrate::Bootstrap<H> for StageBus {
    const SECTION: &'static str = "stage";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut aethereal_substrate::Bootstrapping<'_, H, Self>,
    ) -> Result<(), aethereal_substrate::Unbuilt> {
        cx.begin(&(), StageBusConfig)?;
        Ok(())
    }
}
