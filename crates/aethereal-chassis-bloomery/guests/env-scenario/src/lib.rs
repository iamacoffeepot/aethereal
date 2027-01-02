//! Real WASM guest scenarios verifying Bloomery's ADR-0077 CPU capability providers (`BloomeryTreeOverlay` +
//! `BloomeryJournalOverlay` over `OverlayVault`).

use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Portability, Turn, Upgrade, Upgrades, actor, path, path_as,
};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, Journal, ReadEntries, Seq,
};
use aethereal_data::{Bound, Budget, Digest, FilePath, Kind, Plain, Str, from_bytes, text, to_bytes};
use aethereal_environments::{
    AdvanceFrames, FrameCapture, FramesAdvanced, NoConfig, ReadFrame, ReportFail, ReportPass, StartScenario,
    TestControl,
};
use aethereal_files::{FileRead, FileWritten, Files, Mount, ReadFile, WriteFile, Writes};
use aethereal_render::pass::Interface;
use aethereal_ui::prelude::*;
use aethereal_ui::{
    BoardControl, BoardDriveReply, BoardInspectReply, BoardReply, Controls, DriveBoardScreen, InspectBoardScreen,
    PinConfig, PinLayer, PinName, PinScreen, SandboxAction, Screen, Screens, Target, Unpin,
};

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

/// Real compiled WASM UI widget screen pinned inside an isolated child `Engine` for Phase B verification (ADR-0077).
#[derive(Bound, Portability)]
#[kind(name = "bloomery.env.test.counter_screen")]
pub struct CounterTestScreen {
    count: u32,
    ui: Screen,
}

aethereal_ui::style! {
    counter_root { padding: 16, gap: 12, background: rgb(24, 32, 48) }
    counter_btn { padding: 12, background: rgb(46, 134, 222) }
    counter_label { font_size: 16, colour: "#f0f4ff" }
}

aethereal_ui::view! { CounterTestScreen, ui,
    Column { style: counter_root,
        Text { style: counter_label, "count: {self.count}" }
        Button { style: counter_btn, click => self.increment(),
            Text { style: counter_label, "Increment" }
        }
    }
}

impl Controls for CounterTestScreen {}

#[aethereal_ui::events]
impl CounterTestScreen {
    fn increment(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.count = self.count.saturating_add(1);

        Ok(())
    }
}

#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]
impl CounterTestScreen {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;

        Ok(Self { count: 0, ui })
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

impl Upgrades for CounterTestScreen {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Ask context tracking the end-to-end UI verification flow inside [`UiVerificationScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.ui_verify_ctx")]
pub enum UiVerifyCtx {
    Pin,
    WarmupFrames,
    InspectBefore,
    CaptureBefore,
    DriveClick,
    RedrawFrames,
    InspectAfter,
    CaptureAfter,
}

/// Captured baseline digest state inside [`UiVerificationScenario`] (Rule 7: explicit enum, no `Option`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.baseline_digest")]
pub enum BaselineDigest {
    #[default]
    Pending,
    Captured(Digest),
}

/// Stored increment button path state inside [`UiVerificationScenario`] (Rule 7: explicit enum, no `Option`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.target_button")]
pub enum TargetButton {
    #[default]
    Pending,
    Found(Str),
}

/// End-to-end WASM UI verification scenario: pins [`CounterTestScreen`] on `Screens`, settles layout frames, inspects
/// the widget tree, captures a baseline PNG via `ReadFrame`, clicks `"Increment"` via `DriveBoardScreen`, inspects the
/// updated count, captures a second PNG via `ReadFrame`, and verifies the rendered RGBA digest changed (ADR-0077 Phase B).
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.ui_verification")]
pub struct UiVerificationScenario {
    button: TargetButton,
    before_digest: BaselineDigest,
}

#[actor(parent = TestControl, depends(Screens as BoardControl))]
impl UiVerificationScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path_as::<Screens, BoardControl>(())).ask(
            &PinScreen {
                name: PinName::new("counter"),
                kind: CounterTestScreen::NAME,
                layer: Some(PinLayer::Board),
                at: None,
            },
            &UiVerifyCtx::Pin,
        )?;

        Ok(())
    }

    #[answer]
    fn on_pinned(
        &mut self,
        (answered, ctx): (Answered<BoardReply>, UiVerifyCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != UiVerifyCtx::Pin {
            return Ok(());
        }
        let Answered::Yes(BoardReply::Pinned(_)) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("PinScreen refused: {answered:?}") })?;
            return Ok(());
        };
        turn.to(turn.parent()).ask(&AdvanceFrames { count: 3 }, &UiVerifyCtx::WarmupFrames)?;

        Ok(())
    }

    #[answer]
    fn on_advanced(
        &mut self,
        (answered, ctx): (Answered<FramesAdvanced>, UiVerifyCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(FramesAdvanced::Advanced { .. }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("AdvanceFrames failed: {answered:?}") })?;
            return Ok(());
        };
        let inspect =
            InspectBoardScreen { name: PinName::new("counter"), focus_path: None, include_non_interactive: Some(true) };
        match ctx {
            UiVerifyCtx::WarmupFrames => {
                turn.to(path_as::<Screens, BoardControl>(())).ask(&inspect, &UiVerifyCtx::InspectBefore)?;
            }
            UiVerifyCtx::RedrawFrames => {
                turn.to(path_as::<Screens, BoardControl>(())).ask(&inspect, &UiVerifyCtx::InspectAfter)?;
            }
            _ => {}
        }

        Ok(())
    }

    #[answer]
    fn on_inspected(
        &mut self,
        (answered, ctx): (Answered<BoardInspectReply>, UiVerifyCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(BoardInspectReply::Inspected(snapshot)) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("InspectBoardScreen failed: {answered:?}") })?;
            return Ok(());
        };
        match ctx {
            UiVerifyCtx::InspectBefore => {
                if !snapshot.nodes.iter().any(|node| node.text.as_str() == "count: 0") {
                    turn.to(turn.parent()).send(&ReportFail { reason: text!("expected `count: 0` before click") })?;
                    return Ok(());
                }
                let Some(btn) =
                    snapshot.nodes.iter().find(|node| node.interactive && node.text.as_str() == "Increment")
                else {
                    turn.to(turn.parent())
                        .send(&ReportFail { reason: text!("could not find interactive Increment button") })?;
                    return Ok(());
                };
                self.button = TargetButton::Found(btn.path.clone());
                turn.to(turn.parent()).ask(&ReadFrame::labeled(text!("before-click")), &UiVerifyCtx::CaptureBefore)?;
            }
            UiVerifyCtx::InspectAfter => {
                if !snapshot.nodes.iter().any(|node| node.text.as_str() == "count: 1") {
                    turn.to(turn.parent()).send(&ReportFail { reason: text!("expected `count: 1` after click") })?;
                    return Ok(());
                }
                turn.to(turn.parent()).ask(&ReadFrame::labeled(text!("after-click")), &UiVerifyCtx::CaptureAfter)?;
            }
            _ => {}
        }

        Ok(())
    }

    #[answer]
    fn on_captured(
        &mut self,
        (answered, ctx): (Answered<FrameCapture>, UiVerifyCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(FrameCapture::Captured { png, rgba_digest, .. }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("ReadFrame failed: {answered:?}") })?;
            return Ok(());
        };
        if !turn.read(&png).starts_with(b"\x89PNG\r\n\x1a\n") {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("captured bytes missing PNG header") })?;
            return Ok(());
        }
        match ctx {
            UiVerifyCtx::CaptureBefore => {
                self.before_digest = BaselineDigest::Captured(rgba_digest);
                let TargetButton::Found(path) = self.button.clone() else {
                    turn.to(turn.parent()).send(&ReportFail { reason: text!("missing Increment button path") })?;
                    return Ok(());
                };
                turn.to(path_as::<Screens, BoardControl>(())).ask(
                    &DriveBoardScreen { name: PinName::new("counter"), action: SandboxAction::ClickPath { path } },
                    &UiVerifyCtx::DriveClick,
                )?;
            }
            UiVerifyCtx::CaptureAfter => {
                let BaselineDigest::Captured(before) = self.before_digest else {
                    turn.to(turn.parent()).send(&ReportFail { reason: text!("missing baseline digest") })?;
                    return Ok(());
                };
                if before == rgba_digest {
                    turn.to(turn.parent()).send(&ReportFail {
                        reason: text!("rendered pixels did not change after clicking Increment"),
                    })?;
                    return Ok(());
                }
                turn.to(turn.parent())
                    .send(&ReportPass { summary: text!("ui screen pinned, driven, inspected, and captured") })?;
            }
            _ => {}
        }

        Ok(())
    }

    #[answer]
    fn on_driven(
        &mut self,
        (answered, ctx): (Answered<BoardDriveReply>, UiVerifyCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != UiVerifyCtx::DriveClick {
            return Ok(());
        }
        let Answered::Yes(BoardDriveReply::Applied(applied)) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("DriveBoardScreen failed: {answered:?}") })?;
            return Ok(());
        };
        if !applied.applied || applied.raised_events < 1 {
            turn.to(turn.parent())
                .send(&ReportFail { reason: text!("Increment click did not raise an event: {applied:?}") })?;
            return Ok(());
        }
        turn.to(turn.parent()).ask(&AdvanceFrames { count: 2 }, &UiVerifyCtx::RedrawFrames)?;

        Ok(())
    }
}

impl Upgrades for UiVerificationScenario {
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
    CounterTestScreen,
    UiVerificationScenario,
    InteractiveCounterSessionScenario,
);

/// Ask context for [`InteractiveCounterSessionScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.interactive_counter_ctx")]
pub enum InteractiveCounterCtx {
    PinCounter,
    WriteOverlay,
}

/// Interactive Bloomery session scenario that pins [`CounterTestScreen`] onto `Screens`, writes a file into the
/// isolated RAM overlay (`fixture/entry.rs`), and stays alive for host pointer clicks, captures, resets, and diff
/// extraction (ADR-0077 Phase C1).
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "bloomery.env.test.interactive_counter_session")]
pub struct InteractiveCounterSessionScenario;

#[actor(parent = TestControl, depends(Files, Screens as BoardControl))]
impl InteractiveCounterSessionScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path_as::<Screens, BoardControl>(())).ask(
            &PinScreen {
                name: PinName::new("counter"),
                kind: CounterTestScreen::NAME,
                layer: Some(PinLayer::Board),
                at: None,
            },
            &InteractiveCounterCtx::PinCounter,
        )?;
        if let (Ok(file_path), Ok(bytes)) = (
            FilePath::parse("fixture/entry.rs"),
            turn.put(
                b"fn interactive() {}
"
                .to_vec(),
            ),
        ) {
            turn.to(path::<Files>(())).ask(
                &WriteFile { mount: Mount::save(), path: file_path, bytes, how: Writes::Whole },
                &InteractiveCounterCtx::WriteOverlay,
            )?;
        }

        Ok(())
    }

    #[answer]
    fn on_pinned(
        &mut self,
        (_answered, _ctx): (Answered<BoardReply>, InteractiveCounterCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    fn on_written(
        &mut self,
        (_answered, _ctx): (Answered<FileWritten>, InteractiveCounterCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }
}

impl Upgrades for InteractiveCounterSessionScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
