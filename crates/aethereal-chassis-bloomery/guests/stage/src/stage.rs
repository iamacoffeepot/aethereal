//! Inbound stage protocol ([`StageActor`]), the [`Stage`] lifecycle trait, and the `with(aethereal_bloomery_stage::stage)`
//! library handler module.
//!
//! Together with [`StageGuest`], this forms the bidirectional stage contract:
//! - Outbound (`stage -> StageBus`): `path_as::<StageBus, StageGuest>(())`
//! - Inbound (`StageBus`/`Screens` -> `stage`): [`StageActor`] (`StageControl`, `Unpin`)
//!
//! Stage guests implement [`Stage`], invoke [`stages!`](crate::stages!), declare
//! `#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]`, and call
//! [`begin`] from `fn begin`. Guests never see, store, or supply a [`ProjectId`](crate::ProjectId).

pub use crate::stage_depends as depends;
pub use crate::stage_handles as handles;

use crate::{
    OpenTarget, ProbePin, ProbePinReply, PublishStageState, SaveViewerState, SetViewerActive, SetViewerRect,
    StageAction, StageBus, StageControl, StageGuest, StageInputForm, StagePlayback, StageRect, SubscribeStage,
    SubscribeViewer, ViewerActor, ViewerGuest, Viewers,
};
use aethereal_actor::{
    Actor, Bytes, Conforms, DependsOnProtocol, Fault, Mailing, Reply, SyncTurn, Turn, path_as, protocol,
};
use aethereal_data::{FilePath, IntoKinds, Str};
use aethereal_ui::PinName;
use aethereal_ui::Unpin;

/// Frozen host-to-stage inbound protocol pairing with [`StageGuest`].
///
/// Every stage subscribing to [`StageBus`] must conform to `StageActor`: handling targeted and broadcast
/// [`StageControl`] commands from [`StageBus`] and [`Unpin`] teardown from `Screens`. [`StageBus`]'s [`SubscribeStage`] handler
/// enforces this contract via `Speaks<StageActor>`, and [`crate::stages!`] checks conformance at compile time.
///
/// A stage that handles [`StageControl`] but omits [`Unpin`] fails to compile when subscribing to [`StageBus`]:
///
/// ```compile_fail,E0277
/// use aethereal_actor::{Beginning, Fault, actor, path_as};
/// use aethereal_bloomery_stage::{StageBus, StageControl, StageGuest, SubscribeStage};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "bloomery.doc.incomplete_stage")]
/// struct IncompleteStage;
///
/// #[actor(depends(StageBus as StageGuest))]
/// impl IncompleteStage {
///     fn begin(stage: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
///         turn.to(path_as::<StageBus, StageGuest>(())).send(&SubscribeStage)?;
///         Ok(stage)
///     }
///
///     #[tell]
///     fn on_control(&mut self, _: StageControl) -> Result<(), Fault> {
///         Ok(())
///     }
/// }
/// ```
#[protocol(StageControl, Unpin)]
pub struct StageActor;

/// Frozen opt-in host-to-stage playback protocol (Bloomery ADR-0003 §2.2, ADR-0007 §2.4).
///
/// Stages that declare a `#[tell]` handler for [`StagePlayback`] conform to `PlaybackStage` automatically,
/// advertising playback support in `aethereal.declared` with zero manual boolean flags.
#[protocol(StagePlayback)]
pub struct PlaybackStage;

/// Lifecycle and state-reporting contract implemented by every Bloomery stage actor.
///
/// Implement this trait alongside [`crate::stages!`] and
/// `#[actor(..., with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]` (or
/// `#[actor(..., with(aethereal_bloomery_stage::stage))]` for headless stages) so [`StageControl`] dispatch,
/// [`Unpin`] teardown, and the narrow `StageBus: StageGuest` dependency are wired automatically.
///
/// Minimal stages only need to implement [`title`](Self::title); every state accessor and lifecycle hook has a
/// sensible default. Stages never receive, store, or pass a [`ProjectId`](crate::ProjectId).
pub trait Stage: Actor<Mode = SyncTurn> {
    /// Typed input that determines how Bloomery launches this stage (`()` for standalone stages, any [`Kind`](aethereal_data::Kind)
    /// directly for ADR-0063 framed / `Envelope` blobs, or [`Extension<T>`](crate::Extension)
    /// for unframed bundles and files; ADR-0009).
    type Input: IntoKinds<Kinds: StageInputForm>;

    /// Static display label embedded into `bloomery.stages` and shown in launchers and viewer pickers.
    const LABEL: &'static str;

    /// Whether this stage answers semantic [`ProbePin`] requests on `:pin_N:` drops (defaults to `false`).
    const SUPPORTS_PROBE_PIN: bool = false;

    /// Dynamic display title shown in Bloomery's stage header (defaults to [`Self::LABEL`]).
    fn title(&self) -> Str {
        Str::from_static(Self::LABEL)
    }

    /// Short status summary shown beside the title (for example, score or entity count).
    fn summary(&self) -> Str {
        Str::empty()
    }

    /// Optional project-declared actions exposed in Bloomery's transport strip.
    fn actions(&self) -> Vec<StageAction> {
        Vec::new()
    }

    /// Whether simulation and game hotkeys on this stage are currently paused.
    fn paused(&self) -> bool {
        false
    }

    /// Whether this stage is currently foreground/active.
    fn active(&self) -> bool {
        false
    }

    /// Current deterministic simulation tick counter (defaults to `0`).
    fn tick(&self) -> u64 {
        0
    }

    /// Whether this stage is still an unpopulated blank placeholder (defaults to `false`).
    fn is_blank(&self) -> bool {
        false
    }

    /// Builds the [`PublishStageState`] payload sent to [`StageBus`].
    ///
    /// The default implementation populates every field from [`title`](Self::title), [`summary`](Self::summary),
    /// [`actions`](Self::actions), [`paused`](Self::paused), [`active`](Self::active), [`tick`](Self::tick), and
    /// [`is_blank`](Self::is_blank).
    fn stage_state(&self) -> PublishStageState {
        PublishStageState {
            title: self.title(),
            summary: self.summary(),
            actions: self.actions(),
            paused: self.paused(),
            active: self.active(),
            tick: self.tick(),
            is_blank: self.is_blank(),
        }
    }

    /// Called when this stage is marked foreground (`true`) or background (`false`), unless it overrides
    /// [`Self::on_viewer_active`], which is handed a turn.
    fn on_active(&mut self, _active: bool) {}

    /// Called when the studio theme switches between Sumi Dark (`true`) and Washi Light (`false`).
    fn on_theme(&mut self, _dark: bool) {}

    /// Called when the host triggers one of this stage's declared [`StageAction`]s by its `id`.
    fn on_action(&mut self, _action: &str, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Called when Bloomery opens or hot-reloads a file or bundle target into a file-backed stage (ADR-0009).
    ///
    /// Standalone stages (`type Input = ()`) inherit this default no-op.
    fn on_open(&mut self, _open: OpenTarget, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Called when [`StageBus`] marks this stage foreground (`true`) or background (`false`), or host `Viewers`
    /// marks its file-backed tab so.
    ///
    /// Defaults to forwarding to [`Self::on_active`]. A stage that does something with `turn` as it is shown or hidden
    /// overrides this hook: one that moves by itself subscribes to `Tick` only while it is shown, as each `Tick` it
    /// handles has its view built again, and one that spawned GPU actors suspends and resumes them.
    fn on_viewer_active(&mut self, active: bool, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_active(active);
        Ok(())
    }

    /// Called when host `Viewers` updates a file-backed stage tab's logical center-pane bounding rectangle.
    fn on_rect(&mut self, _rect: Option<StageRect>) {}

    /// Called when the user drops a `:pin_N:` over a stage with [`Self::SUPPORTS_PROBE_PIN`] enabled.
    fn on_probe_pin(&mut self, _probe: ProbePin, _turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        Ok(Reply::Now(ProbePinReply::empty()))
    }

    /// Called right before the stage closes in response to [`Unpin`].
    ///
    /// The generated [`Unpin`] handler closes the actor (`turn.close()`) automatically after this hook returns `Ok(())`.
    fn on_unpin(&mut self, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }
}

/// Subscribes `stage` to [`StageBus`] over [`StageGuest`] and [`Viewers`] over [`ViewerGuest`], publishing its initial
/// [`PublishStageState`] to both.
pub fn begin<'a, A, M, I1, I2>(stage: &A, turn: &mut M) -> Result<(), Fault>
where
    A: Stage
        + Conforms<StageActor>
        + DependsOnProtocol<StageBus, StageGuest, I1>
        + DependsOnProtocol<Viewers, ViewerGuest, I2>,
    M: Mailing<'a, A>,
{
    let report = stage.stage_state();
    let bus = path_as::<StageBus, StageGuest>(());
    let mut target = turn.toward(bus);
    target.send(&SubscribeStage)?;
    target.send(&report)?;

    let viewers = path_as::<Viewers, ViewerGuest>(());
    let mut viewer_target = turn.toward(viewers);
    viewer_target.send(&SubscribeStage)?;
    viewer_target.send(&report)?;

    Ok(())
}

/// Subscribes a file-backed stage actor directly to [`Viewers`] over [`ViewerGuest`] using its `Screens` `pin_name`.
pub fn begin_viewer<'a, A, M, I>(pin_name: PinName, turn: &mut M) -> Result<(), Fault>
where
    A: Stage + Conforms<ViewerActor> + DependsOnProtocol<Viewers, ViewerGuest, I>,
    M: Mailing<'a, A>,
{
    let viewers = path_as::<Viewers, ViewerGuest>(());
    turn.toward(viewers).send(&SubscribeViewer { pin_name })?;

    Ok(())
}

/// Persists transient studio-local viewer state (`path`, `state`) directly to [`Viewers`] over [`ViewerGuest`].
pub fn save_viewer_state<'a, A, M, I>(path_entry: FilePath, state: Bytes, turn: &mut M) -> Result<(), Fault>
where
    A: Stage + Conforms<ViewerActor> + DependsOnProtocol<Viewers, ViewerGuest, I>,
    M: Mailing<'a, A>,
{
    let viewers = path_as::<Viewers, ViewerGuest>(());
    turn.toward(viewers).send(&SaveViewerState { path: path_entry, state })?;

    Ok(())
}

/// Publishes `stage`'s current [`Stage::stage_state`] to [`StageBus`] over [`StageGuest`] and [`Viewers`] over
/// [`ViewerGuest`].
pub fn publish<'a, A, M, I1, I2>(stage: &A, turn: &mut M) -> Result<(), Fault>
where
    A: Stage
        + Conforms<StageActor>
        + DependsOnProtocol<StageBus, StageGuest, I1>
        + DependsOnProtocol<Viewers, ViewerGuest, I2>,
    M: Mailing<'a, A>,
{
    let report = stage.stage_state();
    let bus = path_as::<StageBus, StageGuest>(());
    turn.toward(bus).send(&report)?;

    let viewers = path_as::<Viewers, ViewerGuest>(());
    turn.toward(viewers).send(&report)?;

    Ok(())
}

/// Dispatches one inbound [`StageControl`] command to `stage`'s [`Stage`] hooks and re-publishes state.
/// Invoked by [`crate::stages!`].
#[doc(hidden)]
pub fn __handle_control<A, I1, I2>(stage: &mut A, control: StageControl, turn: &mut Turn<'_, A>) -> Result<(), Fault>
where
    A: Stage
        + Conforms<StageActor>
        + DependsOnProtocol<StageBus, StageGuest, I1>
        + DependsOnProtocol<Viewers, ViewerGuest, I2>,
{
    match control {
        StageControl::SetActive(active) => {
            let was_active = stage.active();
            stage.on_viewer_active(active, turn)?;
            if stage.active() != was_active {
                publish(stage, turn)?;
            }
        }
        StageControl::TriggerAction(action) => {
            stage.on_action(action.as_str(), turn)?;
            publish(stage, turn)?;
        }
        StageControl::SetThemeDark(dark) => {
            stage.on_theme(dark);
        }
    }
    Ok(())
}

/// Dispatches [`Unpin`] to [`Stage::on_unpin`] and closes the stage actor. Invoked by [`crate::stages!`].
#[doc(hidden)]
pub fn __handle_unpin<A>(stage: &mut A, turn: &mut Turn<'_, A>) -> Result<(), Fault>
where
    A: Stage,
{
    stage.on_unpin(turn)?;
    turn.close();
    Ok(())
}

/// Dispatches [`OpenTarget`] to [`Stage::on_open`]. Invoked by [`crate::stages!`].
#[doc(hidden)]
pub fn __handle_open<A>(stage: &mut A, open: OpenTarget, turn: &mut Turn<'_, A>) -> Result<(), Fault>
where
    A: Stage,
{
    stage.on_open(open, turn)
}

/// Dispatches [`SetViewerActive`] to [`Stage::on_viewer_active`]. Invoked by [`crate::stages!`].
#[doc(hidden)]
pub fn __handle_viewer_active<A>(stage: &mut A, active: SetViewerActive, turn: &mut Turn<'_, A>) -> Result<(), Fault>
where
    A: Stage,
{
    stage.on_viewer_active(active.active, turn)
}

/// Dispatches [`SetViewerRect`] to [`Stage::on_rect`]. Invoked by [`crate::stages!`].
#[doc(hidden)]
pub fn __handle_viewer_rect<A>(stage: &mut A, rect: SetViewerRect) -> Result<(), Fault>
where
    A: Stage,
{
    stage.on_rect(rect.rect);
    Ok(())
}

/// Dispatches [`ProbePin`] to [`Stage::on_probe_pin`]. Invoked by [`crate::stages!`].
#[doc(hidden)]
pub fn __handle_probe_pin<A>(
    stage: &mut A,
    probe: ProbePin,
    turn: &mut Turn<'_, A>,
) -> Result<Reply<ProbePinReply>, Fault>
where
    A: Stage,
{
    stage.on_probe_pin(probe, turn)
}
