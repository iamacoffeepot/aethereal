//! Inbound stage protocol ([`StageActor`]), the [`Stage`] lifecycle trait, and the `with(aethereal_bloomery_stage::stage)`
//! library handler module.
//!
//! Together with [`StageGuest`], this forms the bidirectional stage contract:
//! - Outbound (`stage -> StageBus`): `path::<StageBus>(()).protocol::<StageGuest>()`
//! - Inbound (`StageBus`/`CorkBoard` -> `stage`): [`StageActor`] (`StageControl`, `Unpin`)
//!
//! Stage guests implement [`Stage`], invoke [`stage!`](crate::stage!), declare
//! `#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]`, and call
//! [`begin`] from `fn begin`. Guests never see, store, or supply a [`ProjectId`](crate::ProjectId).

pub use crate::stage_depends as depends;
pub use crate::stage_handles as handles;

use crate::{PublishStageState, StageAction, StageBus, StageControl, StageGuest, SubscribeStage};
use aethereal_actor::{Actor, Conforms, DependsOnProtocol, Fault, Mailing, SyncTurn, Turn, path, protocol};
use aethereal_data::Str;
use aethereal_ui::Unpin;

/// Frozen host-to-stage inbound protocol pairing with [`StageGuest`].
///
/// Every stage subscribing to [`StageBus`] must conform to `StageActor`: handling targeted and broadcast
/// [`StageControl`] commands from [`StageBus`] and [`Unpin`] teardown from `CorkBoard`. [`StageBus`]'s [`SubscribeStage`] handler
/// enforces this contract via `Speaks<StageActor>`, and [`crate::stage!`] checks conformance at compile time.
///
/// A stage that handles [`StageControl`] but omits [`Unpin`] fails to compile when subscribing to [`StageBus`]:
///
/// ```compile_fail,E0277
/// use aethereal_actor::{Beginning, Fault, actor, path};
/// use aethereal_bloomery_stage::{StageBus, StageControl, StageGuest, SubscribeStage};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "bloomery.doc.incomplete_stage")]
/// struct IncompleteStage;
///
/// #[actor(depends(StageBus: StageGuest))]
/// impl IncompleteStage {
///     fn begin(stage: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
///         turn.to(path::<StageBus>(()).protocol::<StageGuest>()).send(&SubscribeStage)?;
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

/// Lifecycle and state-reporting contract implemented by every Bloomery stage actor.
///
/// Implement this trait alongside [`crate::stage!`] and
/// `#[actor(..., with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]` (or
/// `#[actor(..., with(aethereal_bloomery_stage::stage))]` for headless stages) so [`StageControl`] dispatch,
/// [`Unpin`] teardown, and the narrow `StageBus: StageGuest` dependency are wired automatically.
///
/// Minimal stages only need to implement [`title`](Self::title); every state accessor and lifecycle hook has a
/// sensible default. Stages never receive, store, or pass a [`ProjectId`](crate::ProjectId).
pub trait Stage: Actor<Mode = SyncTurn> {
    /// Whether this stage publishes [`PublishStageState`] updates to [`StageBus`] (defaults to `true`).
    ///
    /// Non-project studio lenses (such as Scratchpad) override this to `false` so they still receive
    /// [`StageControl`] and [`Unpin`] without publishing project cards.
    const PUBLISHES_STATE: bool = true;

    /// Display title shown in Bloomery's Projects sidebar and stage header.
    fn title(&self) -> Str;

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

    /// Called when [`StageBus`] marks this stage foreground (`true`) or background (`false`).
    fn on_active(&mut self, _active: bool) {}

    /// Called when the studio theme switches between Sumi Dark (`true`) and Washi Light (`false`).
    fn on_theme(&mut self, _dark: bool) {}

    /// Called when the host pauses (`true`) or resumes (`false`) this stage.
    fn on_paused(&mut self, _paused: bool) {}

    /// Called when the host steps this stage forward by `frames` deterministic 1/60s frames.
    fn on_step(&mut self, _frames: u32) {}

    /// Called when the host triggers one of this stage's declared [`StageAction`]s by its `id`.
    fn on_action(&mut self, _action: &str, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Called right before the stage closes in response to [`Unpin`].
    ///
    /// The generated [`Unpin`] handler closes the actor (`turn.close()`) automatically after this hook returns `Ok(())`.
    fn on_unpin(&mut self, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }
}

/// Subscribes `stage` to [`StageBus`] over [`StageGuest`] and, when [`Stage::PUBLISHES_STATE`] is `true`, publishes
/// its initial [`PublishStageState`].
pub fn begin<'a, A, M, I>(stage: &A, turn: &mut M) -> Result<(), Fault>
where
    A: Stage + Conforms<StageActor> + DependsOnProtocol<StageBus, StageGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path::<StageBus>(()).protocol::<StageGuest>();
    let mut target = turn.toward(bus);
    target.send(&SubscribeStage)?;
    if A::PUBLISHES_STATE {
        target.send(&stage.stage_state())?;
    }
    Ok(())
}

/// Publishes `stage`'s current [`Stage::stage_state`] to [`StageBus`] over [`StageGuest`].
pub fn publish<'a, A, M, I>(stage: &A, turn: &mut M) -> Result<(), Fault>
where
    A: Stage + Conforms<StageActor> + DependsOnProtocol<StageBus, StageGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path::<StageBus>(()).protocol::<StageGuest>();
    turn.toward(bus).send(&stage.stage_state())?;
    Ok(())
}

/// Dispatches one inbound [`StageControl`] command to `stage`'s [`Stage`] hooks and re-publishes state when
/// [`Stage::PUBLISHES_STATE`] is `true`. Invoked by [`crate::stage!`].
#[doc(hidden)]
pub fn __handle_control<A, I>(stage: &mut A, control: StageControl, turn: &mut Turn<'_, A>) -> Result<(), Fault>
where
    A: Stage + Conforms<StageActor> + DependsOnProtocol<StageBus, StageGuest, I>,
{
    match control {
        StageControl::SetActive(active) => {
            let was_active = stage.active();
            stage.on_active(active);
            if A::PUBLISHES_STATE && stage.active() != was_active {
                publish(stage, turn)?;
            }
        }
        StageControl::SetPaused(paused) => {
            stage.on_paused(paused);
            if A::PUBLISHES_STATE {
                publish(stage, turn)?;
            }
        }
        StageControl::StepFrames(frames) => {
            stage.on_step(frames);
            if A::PUBLISHES_STATE {
                publish(stage, turn)?;
            }
        }
        StageControl::TriggerAction(action) => {
            stage.on_action(action.as_str(), turn)?;
            if A::PUBLISHES_STATE {
                publish(stage, turn)?;
            }
        }
        StageControl::SetThemeDark(dark) => {
            stage.on_theme(dark);
        }
    }
    Ok(())
}

/// Dispatches [`Unpin`] to [`Stage::on_unpin`] and closes the stage actor. Invoked by [`crate::stage!`].
#[doc(hidden)]
pub fn __handle_unpin<A>(stage: &mut A, turn: &mut Turn<'_, A>) -> Result<(), Fault>
where
    A: Stage,
{
    stage.on_unpin(turn)?;
    turn.close();
    Ok(())
}
