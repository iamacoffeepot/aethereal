//! Host runtime handlers and `Bootstrap` for [`StudioDaemons`].

use super::{
    DaemonAction, DaemonControlPhase, DaemonsControlBinding, DaemonsFeedState, DaemonsProjection, DaemonsSnapshot,
    ListSyncNeeded, ListSyncPhase, ReadingDaemonsList, RestartingDaemon, StoppingDaemon, StudioDaemons,
    StudioDaemonsConfig,
};
use aethereal_actor::{Answered, Beginning, Ended, Fault, ProtocolRef, Speaks, Subscribers, Turn, path_as};
use aethereal_daemons::{
    DaemonEvent, DaemonList, Daemons, DaemonsControl, DaemonsQuery, ListDaemons, RestartDaemon, RestartResult,
    StopDaemon, StopResult, SubscribeDaemons, UnsubscribeDaemons,
};
use aethereal_data::{Str, text};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

impl StudioDaemons {
    pub fn handle_begin(config: StudioDaemonsConfig, _turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            control: config.control,
            subscribers: Subscribers::new(),
            feed: DaemonsFeedState::Unsubscribed,
            list_sync: ListSyncPhase::Idle,
            projection: DaemonsProjection::default(),
        })
    }

    pub fn handle_subscribe(&mut self, turn: &mut Turn<'_, Self, Speaks<(DaemonsSnapshot,)>>) -> Result<(), Fault> {
        let who = *turn.from();
        let added = self.subscribers.subscribe(turn, who);
        if self.feed == DaemonsFeedState::Unsubscribed {
            self.feed = DaemonsFeedState::Subscribed;
            self.projection.mark_pending();
            turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&SubscribeDaemons)?;
            return Ok(());
        }

        if added {
            let snapshot = self.projection.snapshot();
            turn.to(who).send(&snapshot)?;
        }

        Ok(())
    }

    pub fn handle_unsubscribe(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.unsubscribe(*turn.from());
        self.detach_if_unused(turn)
    }

    pub fn handle_subscriber_ended(&mut self, ended: &Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(ended);
        self.detach_if_unused(turn)
    }

    pub fn handle_daemon_event(&mut self, event: DaemonEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.feed == DaemonsFeedState::Unsubscribed || self.subscribers.references().is_empty() {
            return Ok(());
        }

        let sync_needed = self.projection.apply_event(event);
        self.publish_snapshot(turn)?;
        if sync_needed == ListSyncNeeded::Refresh {
            self.request_list_sync(turn)?;
        }

        Ok(())
    }

    pub fn handle_list_daemons(
        &mut self,
        (answered, ReadingDaemonsList): (Answered<DaemonList>, ReadingDaemonsList),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let dirty = self.list_sync == ListSyncPhase::InFlightAndDirty;
        self.list_sync = ListSyncPhase::Idle;

        if self.feed == DaemonsFeedState::Unsubscribed || self.subscribers.references().is_empty() {
            return Ok(());
        }

        if let Answered::Yes(DaemonList { daemons }) = answered {
            self.projection.apply_full_list(daemons);
            self.publish_snapshot(turn)?;
        }
        if dirty {
            self.request_list_sync(turn)?;
        }

        Ok(())
    }

    pub fn handle_action(&mut self, action: DaemonAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            DaemonAction::Refresh => {
                if self.projection.clear_notices_for_refresh() {
                    self.publish_snapshot(turn)?;
                }
                self.request_list_sync(turn)
            }
            DaemonAction::Restart { id, mode } => {
                let DaemonsControlBinding::Control(control) = self.control else {
                    self.projection
                        .refuse_immediately(&id, Str::from_static("Daemon control is unavailable in read-only mode."));
                    return self.publish_snapshot(turn);
                };
                if !self.projection.begin_control(&id, DaemonControlPhase::Restarting) {
                    return Ok(());
                }
                self.publish_snapshot(turn)?;
                turn.to(control).ask(
                    &RestartDaemon { kind: id.kind.clone(), key: id.key.clone(), mode },
                    &RestartingDaemon { id },
                )?;

                Ok(())
            }
            DaemonAction::Stop { id, mode } => {
                let DaemonsControlBinding::Control(control) = self.control else {
                    self.projection
                        .refuse_immediately(&id, Str::from_static("Daemon control is unavailable in read-only mode."));
                    return self.publish_snapshot(turn);
                };
                if !self.projection.begin_control(&id, DaemonControlPhase::Stopping) {
                    return Ok(());
                }
                self.publish_snapshot(turn)?;
                turn.to(control)
                    .ask(&StopDaemon { kind: id.kind.clone(), key: id.key.clone(), mode }, &StoppingDaemon { id })?;

                Ok(())
            }
            DaemonAction::DismissNotice { id } => {
                if self.projection.dismiss_notice(&id) {
                    self.publish_snapshot(turn)?;
                }
                Ok(())
            }
            DaemonAction::DismissGlobalNotice => {
                if self.projection.dismiss_global_notice() {
                    self.publish_snapshot(turn)?;
                }
                Ok(())
            }
        }
    }

    pub fn handle_restart_result(
        &mut self,
        (answered, RestartingDaemon { id }): (Answered<RestartResult>, RestartingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(result) => Ok(result),
            Answered::No(unanswered) => Err(text!("Restart request did not complete ({unanswered:?}).")),
        };
        self.projection.finish_restart(&id, outcome);

        if self.subscribers.references().is_empty() {
            return Ok(());
        }
        self.publish_snapshot(turn)?;
        self.request_list_sync(turn)
    }

    pub fn handle_stop_result(
        &mut self,
        (answered, StoppingDaemon { id }): (Answered<StopResult>, StoppingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(result) => Ok(result),
            Answered::No(unanswered) => Err(text!("Stop request did not complete ({unanswered:?}).")),
        };
        self.projection.finish_stop(&id, outcome);

        if self.subscribers.references().is_empty() {
            return Ok(());
        }
        self.publish_snapshot(turn)?;
        self.request_list_sync(turn)
    }

    fn detach_if_unused(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.subscribers.references().is_empty() && self.feed == DaemonsFeedState::Subscribed {
            self.feed = DaemonsFeedState::Unsubscribed;
            self.list_sync = ListSyncPhase::Idle;
            self.projection.mark_pending();
            turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&UnsubscribeDaemons)?;
        }

        Ok(())
    }

    fn publish_snapshot(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.subscribers.references().is_empty() {
            return Ok(());
        }

        let snapshot = self.projection.snapshot();
        turn.to(&self.subscribers).send(&snapshot)?;

        Ok(())
    }

    fn request_list_sync(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.list_sync {
            ListSyncPhase::Idle => {
                self.list_sync = ListSyncPhase::InFlight;
                turn.to(path_as::<Daemons, DaemonsQuery>(())).ask(&ListDaemons, &ReadingDaemonsList)?;
            }
            ListSyncPhase::InFlight => {
                self.list_sync = ListSyncPhase::InFlightAndDirty;
            }
            ListSyncPhase::InFlightAndDirty => {}
        }

        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for StudioDaemons {
    const SECTION: &'static str = "studio_daemons";
    type Settings = ();
    type Needs = (ProtocolRef<DaemonsControl>,);
    type Provides = ();

    async fn bootstrap((): (), (control,): Self::Needs, cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), StudioDaemonsConfig::with_control(control))?;

        Ok(())
    }
}
