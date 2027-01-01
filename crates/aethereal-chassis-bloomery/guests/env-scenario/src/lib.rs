//! Real WASM guest scenarios verifying Bloomery's ADR-0077 CPU capability providers (`BloomeryTreeOverlay` +
//! `BloomeryJournalOverlay` over `OverlayVault`).

use aethereal_actor::{Answered, Fault, Portability, Turn, Upgrade, Upgrades, actor, path};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, Journal, ReadEntries, Seq,
};
use aethereal_data::{Budget, FilePath, Plain, Str, from_bytes, text, to_bytes};
use aethereal_environments::{NoConfig, ReportFail, ReportPass, StartScenario, TestControl};
use aethereal_files::{FileRead, FileWritten, Files, Mount, ReadFile, WriteFile, Writes};

/// Test event appended into the child `Journal` (`OverlayVault`) by [`BloomeryTreeAndJournalScenario`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.child_note")]
pub struct ChildNote {
    pub label: Str,
}

/// Ask context tracking the multi-step sequence inside [`BloomeryTreeAndJournalScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.flow_ctx")]
pub enum FlowCtx {
    ReadTreeFile,
    WriteOverlayFile,
    GetJournalHead,
    ReadParentEntries,
    AppendChildEvent,
}

/// Scenario that reads a file seeded from a `Ref<Tree>` mount, mutates a file in RAM overlay, reads the parent
/// `Journal` snapshot watermark, and appends a child event into `OverlayVault` without touching the parent `Vault`.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.tree_and_journal")]
pub struct BloomeryTreeAndJournalScenario {
    observed_head: u64,
}

#[actor(parent = TestControl, depends(Files, Journal))]
impl BloomeryTreeAndJournalScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(src_path) = FilePath::parse("fixture/entry.rs") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(&ReadFile { mount: Mount::save(), path: src_path }, &FlowCtx::ReadTreeFile)?;

        Ok(())
    }

    #[answer]
    fn on_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, FlowCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FlowCtx::ReadTreeFile {
            return Ok(());
        }
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            turn.to(turn.parent())
                .send(&ReportFail { reason: text!("failed to read fixture/entry.rs from TreeOverlay") })?;
            return Ok(());
        };
        if turn.read(&bytes) != b"fn main() {}\n" {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("unexpected fixture/entry.rs contents") })?;
            return Ok(());
        }

        let Ok(mutated) = turn.put(b"fn main() { println!(\"sandbox\"); }\n".to_vec()) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("blob allocation failed") })?;
            return Ok(());
        };
        let Ok(target) = FilePath::parse("fixture/entry.rs") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(
            &WriteFile { mount: Mount::save(), path: target, bytes: mutated, how: Writes::Whole },
            &FlowCtx::WriteOverlayFile,
        )?;

        Ok(())
    }

    #[answer]
    fn on_written(
        &mut self,
        (answered, ctx): (Answered<FileWritten>, FlowCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FlowCtx::WriteOverlayFile {
            return Ok(());
        }
        if answered != Answered::Yes(FileWritten::Written) {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("overlay write refused: {answered:?}") })?;
            return Ok(());
        }

        turn.to(path::<Journal>(())).ask(&GetHead, &FlowCtx::GetJournalHead)?;

        Ok(())
    }

    #[answer]
    fn on_head(
        &mut self,
        (answered, ctx): (Answered<HeadIs>, FlowCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FlowCtx::GetJournalHead {
            return Ok(());
        }
        let Answered::Yes(HeadIs { head }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("Journal GetHead failed: {answered:?}") })?;
            return Ok(());
        };
        self.observed_head = head.value();
        turn.to(path::<Journal>(())).ask(&ReadEntries { since: Seq::ZERO, limit: 32 }, &FlowCtx::ReadParentEntries)?;

        Ok(())
    }

    #[answer]
    fn on_entries(
        &mut self,
        (answered, ctx): (Answered<EntriesRead>, FlowCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FlowCtx::ReadParentEntries {
            return Ok(());
        }
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("Journal ReadEntries failed") })?;
            return Ok(());
        };
        let Ok(decoded_entries) = from_bytes::<Vec<Entry>>(turn.read(&entries), &mut Budget::new(1 << 20)) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("failed to decode EntriesRead blob") })?;
            return Ok(());
        };
        if head.value() != self.observed_head || decoded_entries.len() as u64 != self.observed_head {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("parent snapshot watermark count mismatch") })?;
            return Ok(());
        }

        let mut batch = Batch::new();
        if batch.stage(&Blob(b"child-only-blob".to_vec())).is_err() {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("stage child blob failed") })?;
            return Ok(());
        }
        let cause = if self.observed_head > 0 {
            Cause::Entry(Seq::new(self.observed_head))
        } else {
            Cause::Seed
        };
        if batch.event(&ChildNote { label: text!("from-child") }, cause).is_err() {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("encode child event failed") })?;
            return Ok(());
        }
        let Ok(encoded) = to_bytes(&batch) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("serialize batch failed") })?;
            return Ok(());
        };
        let Ok(blob) = turn.put(encoded) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("put batch blob failed") })?;
            return Ok(());
        };
        turn.to(path::<Journal>(()))
            .ask(&Append { expect_head: Seq::new(self.observed_head), batch: blob }, &FlowCtx::AppendChildEvent)?;

        Ok(())
    }

    #[answer]
    fn on_appended(
        &mut self,
        (answered, ctx): (Answered<Appended>, FlowCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FlowCtx::AppendChildEvent {
            return Ok(());
        }
        match answered {
            Answered::Yes(Appended::Committed { first, head }) => {
                let expected = self.observed_head.saturating_add(1);
                if first.value() == expected && head.value() == expected {
                    turn.to(turn.parent()).send(&ReportPass { summary: text!("tree+journal ok at seq {expected}") })?;
                } else {
                    turn.to(turn.parent()).send(&ReportFail {
                        reason: text!("unexpected child seq: first={} head={}", first.value(), head.value()),
                    })?;
                }
            }
            other => {
                turn.to(turn.parent())
                    .send(&ReportFail { reason: text!("child Journal append refused: {other:?}") })?;
            }
        }

        Ok(())
    }
}

impl Upgrades for BloomeryTreeAndJournalScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Ask context for [`ReadOnlyTreeScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.ro_tree_ctx")]
pub struct ReadOnlyTreeCtx;

/// Scenario asserting that writes against a `ReadOnly` `BloomeryTreeOverlay` fail with `FileWritten::ReadOnly`.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.read_only_tree")]
pub struct ReadOnlyTreeScenario;

#[actor(parent = TestControl, depends(Files))]
impl ReadOnlyTreeScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(blob) = turn.put(b"blocked".to_vec()) else {
            return Ok(());
        };
        let Ok(path_file) = FilePath::parse("fixture/entry.rs") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(
            &WriteFile { mount: Mount::save(), path: path_file, bytes: blob, how: Writes::Whole },
            &ReadOnlyTreeCtx,
        )?;

        Ok(())
    }

    #[answer]
    fn on_write(
        &mut self,
        (answered, ReadOnlyTreeCtx): (Answered<FileWritten>, ReadOnlyTreeCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered == Answered::Yes(FileWritten::ReadOnly) {
            turn.to(turn.parent()).send(&ReportPass { summary: text!("tree read-only enforced") })?;
        } else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("expected ReadOnly, got {answered:?}") })?;
        }

        Ok(())
    }
}

impl Upgrades for ReadOnlyTreeScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Simple pass scenario for fair-scheduling and gate tests inside Bloomery.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.quick_pass")]
pub struct QuickPassScenario;

#[actor(parent = TestControl)]
impl QuickPassScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.parent()).send(&ReportPass { summary: text!("quick pass") })?;

        Ok(())
    }
}

impl Upgrades for QuickPassScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Explicit failure scenario inside Bloomery.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.quick_fail")]
pub struct QuickFailScenario;

#[actor(parent = TestControl)]
impl QuickFailScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.parent()).send(&ReportFail { reason: text!("bloomery failure") })?;

        Ok(())
    }
}

impl Upgrades for QuickFailScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Self-bouncing scenario for step-budget tests inside Bloomery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.spin_msg")]
pub struct SpinMsg;

#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.spin")]
pub struct SpinScenario;

#[actor(parent = TestControl)]
impl SpinScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.me()).send(&SpinMsg)?;

        Ok(())
    }

    #[tell]
    fn spin(&mut self, _: SpinMsg, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.me()).send(&SpinMsg)?;

        Ok(())
    }
}

impl Upgrades for SpinScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Idle scenario for stall-detection tests inside Bloomery.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.idle")]
pub struct IdleScenario;

#[actor(parent = TestControl)]
impl IdleScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }
}

impl Upgrades for IdleScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

aethereal_actor::guest!(
    BloomeryTreeAndJournalScenario,
    ReadOnlyTreeScenario,
    QuickPassScenario,
    QuickFailScenario,
    SpinScenario,
    IdleScenario,
);
