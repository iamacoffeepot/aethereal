//! Publish-barrier hook registration and reply coordination for [`Library`].

use super::{Defaulting, Library, PendingSync, Stage, SyncContext};
use crate::{BytesPublished, Defaulted, ModulesPublished, PublishSynced, RegisterPublishHook, SyncPublish};
use aethereal_actor::{Answered, Ended, Fault, Level, Turn};
use aethereal_data::KindName;
use std::mem;

impl Library {
    /// Registers (or replaces) the publish barrier hook, watching it so its ending clears the hook automatically.
    ///
    /// If code has already been published, immediately sends a catch-up [`SyncPublish`] carrying the latest publish
    /// number and every currently published kind.
    pub(super) fn handle_register_publish_hook(
        &mut self,
        RegisterPublishHook { hook }: RegisterPublishHook,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let already_registered = self.hook.is_some_and(|existing| existing.id() == hook.id());
        if already_registered {
            return Ok(());
        }
        self.hook = Some(hook);
        turn.watch(hook);

        if self.last_publish > 0 {
            let kinds: Vec<KindName> = self.heads.keys().cloned().collect();
            self.sync_with_hook(self.last_publish, kinds, PendingSync::CatchUp, turn)?;
        }

        Ok(())
    }

    /// Clears the registered publish hook if it ended.
    pub(super) fn handle_ended(&mut self, ended: &Ended) {
        if self.hook.is_some_and(|hook| hook.id() == ended.actor().id()) {
            self.hook = None;
        }
    }

    /// Sends [`SyncPublish`] to the registered publish hook and stores `pending` until [`PublishSynced`] returns.
    pub(super) fn sync_with_hook(
        &mut self,
        number: u64,
        kinds: Vec<KindName>,
        pending: PendingSync,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(hook) = self.hook else {
            return self.finish_pending_sync(pending, Answered::Yes(PublishSynced::Ready), turn);
        };
        let serial = self.next_number();
        self.syncing.insert(serial, pending);
        turn.to(hook).ask(&SyncPublish { number, kinds }, &SyncContext { serial })?;

        Ok(())
    }

    /// Resolves a held publish or boot phase once the registered [`PublishHook`](crate::PublishHook) answers
    /// [`SyncPublish`].
    pub(super) fn handle_publish_synced(
        &mut self,
        serial: u64,
        answered: Answered<PublishSynced>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.syncing.remove(&serial) else {
            return Ok(());
        };

        self.finish_pending_sync(pending, answered, turn)
    }

    /// Completes `pending` according to `answered`, logging failures and never answering `Published` or `Taken` when
    /// the hook failed or did not answer.
    fn finish_pending_sync(
        &mut self,
        pending: PendingSync,
        answered: Answered<PublishSynced>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match pending {
            PendingSync::Start => {
                let Stage::Syncing { deferred } = mem::replace(&mut self.stage, Stage::Open) else {
                    return Ok(());
                };
                match answered {
                    Answered::Yes(PublishSynced::Ready) => self.enqueue_defaults(deferred, turn),
                    Answered::Yes(PublishSynced::Failed { kind, why }) => {
                        self.stop(turn, &format!("`Code` publish hook failed for `{kind}`: {why}"), deferred)
                    }
                    Answered::No(why) => {
                        self.stop(turn, &format!("`Code` publish hook did not answer: {why:?}"), deferred)
                    }
                }
            }
            PendingSync::Defaults { held, published, kept } => {
                let queued = match mem::replace(&mut self.defaulting, Defaulting::Idle) {
                    Defaulting::Syncing { queued } => queued,
                    other => {
                        self.defaulting = other;
                        Vec::new()
                    }
                };
                match answered {
                    Answered::Yes(PublishSynced::Ready) => {
                        turn.answer(held, &Defaulted::Taken { published, kept })?;
                    }
                    Answered::Yes(PublishSynced::Failed { kind, why }) => {
                        turn.log(Level::Error, format_args!("defaults publish hook failed for `{kind}`: {why}"));
                        turn.answer(held, &Defaulted::Refused)?;
                    }
                    Answered::No(why) => {
                        turn.log(Level::Error, format_args!("defaults publish hook did not answer: {why:?}"));
                        turn.answer(held, &Defaulted::Refused)?;
                    }
                }
                self.enqueue_defaults(queued, turn)
            }
            PendingSync::Modules { held, publish, modules, made } => match answered {
                Answered::Yes(PublishSynced::Ready) => {
                    turn.answer(held, &ModulesPublished::Published { publish, modules, made })?;
                    Ok(())
                }
                Answered::Yes(PublishSynced::Failed { kind, why }) => {
                    turn.log(Level::Error, format_args!("publish hook failed for `{kind}`: {why}"));
                    turn.answer(held, &ModulesPublished::Refused)?;
                    Ok(())
                }
                Answered::No(why) => {
                    turn.log(Level::Error, format_args!("publish hook did not answer: {why:?}"));
                    turn.answer(held, &ModulesPublished::Refused)?;
                    Ok(())
                }
            },
            PendingSync::Bytes { held, publish, made } => match answered {
                Answered::Yes(PublishSynced::Ready) => {
                    turn.answer(held, &BytesPublished::Published { publish, made })?;
                    Ok(())
                }
                Answered::Yes(PublishSynced::Failed { kind, why }) => {
                    turn.log(Level::Error, format_args!("publish hook failed for `{kind}`: {why}"));
                    turn.answer(held, &BytesPublished::Refused)?;
                    Ok(())
                }
                Answered::No(why) => {
                    turn.log(Level::Error, format_args!("publish hook did not answer: {why:?}"));
                    turn.answer(held, &BytesPublished::Refused)?;
                    Ok(())
                }
            },
            PendingSync::CatchUp => {
                match answered {
                    Answered::Yes(PublishSynced::Ready) => {}
                    Answered::Yes(PublishSynced::Failed { kind, why }) => {
                        turn.log(Level::Error, format_args!("catch-up publish hook failed for `{kind}`: {why}"));
                    }
                    Answered::No(why) => {
                        turn.log(Level::Error, format_args!("catch-up publish hook did not answer: {why:?}"));
                    }
                }
                Ok(())
            }
        }
    }
}
