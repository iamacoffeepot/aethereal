//! Sample WASM guest scenario actors for `aethereal-environments` integration tests (ADR-0077).

use aethereal_actor::{
    Answered, Fault, Portability, Sleep, Slept, Time, Turn, Upgrade, Upgrades, actor, path, path_as,
};
use aethereal_daemons::{DaemonList, Daemons, DaemonsQuery, ListDaemons};
use aethereal_data::{FilePath, Plain, text};
use aethereal_environments::{NoConfig, RecordEvidence, ReportFail, ReportPass, StartScenario, TestControl};
use aethereal_files::{FileRead, FileRemoved, FileWritten, Files, Mount, ReadFile, RemoveFile, WriteFile, Writes};

/// Basic passing scenario that emits evidence and reports [`ReportPass`].
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.pass")]
pub struct PassScenario;

#[actor(parent = TestControl)]
impl PassScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Ok(bytes) = turn.put(b"ok".to_vec()) {
            turn.to(turn.parent()).send(&RecordEvidence { label: text!("probe"), bytes })?;
        }
        turn.to(turn.parent()).send(&ReportPass { summary: text!("sample passed") })?;

        Ok(())
    }
}

/// Scenario that explicitly reports [`ReportFail`].
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.fail")]
pub struct FailScenario;

#[actor(parent = TestControl)]
impl FailScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.parent()).send(&ReportFail { reason: text!("intentional failure") })?;

        Ok(())
    }
}

/// Scenario that traps in WebAssembly without reporting a verdict.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.trap")]
pub struct TrapScenario;

#[actor(parent = TestControl)]
impl TrapScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        panic!("intentional wasm trap");
    }
}

/// Self-sent message used by [`PingPongScenario`] to loop indefinitely across steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.bounce")]
pub struct Bounce;

/// Scenario that bounces mail to itself forever to test [`StepBudget`](aethereal_environments::StepBudget).
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.ping_pong")]
pub struct PingPongScenario;

#[actor(parent = TestControl)]
impl PingPongScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.me()).send(&Bounce)?;

        Ok(())
    }

    #[tell]
    fn bounce(&mut self, _: Bounce, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.me()).send(&Bounce)?;

        Ok(())
    }
}

/// Scenario that becomes quiescent immediately without reporting a verdict to test stall detection.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.stall")]
pub struct StallScenario;

#[actor(parent = TestControl)]
impl StallScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }
}

/// Context for [`SleepScenario`]'s timer wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.sleep_ctx")]
pub struct SleepCtx;

/// Scenario that sleeps for 5 virtual seconds and passes once woken, proving deterministic fast-forward stepping.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.sleep")]
pub struct SleepScenario;

#[actor(parent = TestControl)]
impl SleepScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let until = Time::from_nanos(turn.now().nanos().saturating_add(5_000_000_000));
        turn.run(&Sleep { until }, &SleepCtx)?;

        Ok(())
    }

    #[answer]
    fn woke(
        &mut self,
        (answered, SleepCtx): (Answered<Slept>, SleepCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Slept) => {
                let millis = turn.now().nanos() / 1_000_000;
                turn.to(turn.parent()).send(&ReportPass { summary: text!("slept to {millis} millis") })?;
            }
            Answered::No(why) => {
                turn.to(turn.parent()).send(&ReportFail { reason: text!("sleep failed: {why:?}") })?;
            }
        }

        Ok(())
    }
}

/// Ask contexts for [`FilesOverlayScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.files_ctx")]
pub enum FilesCtx {
    ReadSeed,
    WriteNew,
    RemoveOld,
}

/// Scenario that reads a seeded file, writes an overlay file, removes another base file, and passes.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.files_overlay")]
pub struct FilesOverlayScenario;

#[actor(parent = TestControl, depends(Files))]
impl FilesOverlayScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(path_seed) = FilePath::parse("hello.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(&ReadFile { mount: Mount::save(), path: path_seed }, &FilesCtx::ReadSeed)?;

        Ok(())
    }

    #[answer]
    fn on_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, FilesCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FilesCtx::ReadSeed {
            return Ok(());
        }
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("could not read seeded hello.txt") })?;
            return Ok(());
        };
        if turn.read(&bytes) != b"world" {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("unexpected seeded content") })?;
            return Ok(());
        }
        let Ok(created) = turn.put(b"overlay-data".to_vec()) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("could not allocate blob") })?;
            return Ok(());
        };
        let Ok(new_path) = FilePath::parse("notes/out.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(
            &WriteFile { mount: Mount::save(), path: new_path, bytes: created, how: Writes::Whole },
            &FilesCtx::WriteNew,
        )?;

        Ok(())
    }

    #[answer]
    fn on_written(
        &mut self,
        (answered, ctx): (Answered<FileWritten>, FilesCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FilesCtx::WriteNew {
            return Ok(());
        }
        if answered != Answered::Yes(FileWritten::Written) {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("overlay write failed: {answered:?}") })?;
            return Ok(());
        }
        let Ok(obsolete) = FilePath::parse("remove_me.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(&RemoveFile { mount: Mount::save(), path: obsolete }, &FilesCtx::RemoveOld)?;

        Ok(())
    }

    #[answer]
    fn on_removed(
        &mut self,
        (answered, ctx): (Answered<FileRemoved>, FilesCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FilesCtx::RemoveOld {
            return Ok(());
        }
        if answered == Answered::Yes(FileRemoved::Removed) {
            turn.to(turn.parent()).send(&ReportPass { summary: text!("files overlay verified") })?;
        } else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("overlay remove failed: {answered:?}") })?;
        }

        Ok(())
    }
}

/// Ask context for [`ReadOnlyFilesScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.ro_ctx")]
pub struct ReadOnlyCtx;

/// Scenario asserting that writes to a `FilesAccess::ReadOnly` mount are refused with `FileWritten::ReadOnly`.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.read_only_files")]
pub struct ReadOnlyFilesScenario;

#[actor(parent = TestControl, depends(Files))]
impl ReadOnlyFilesScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(blob) = turn.put(b"blocked".to_vec()) else {
            return Ok(());
        };
        let Ok(target) = FilePath::parse("blocked.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(()))
            .ask(&WriteFile { mount: Mount::save(), path: target, bytes: blob, how: Writes::Whole }, &ReadOnlyCtx)?;

        Ok(())
    }

    #[answer]
    fn on_write(
        &mut self,
        (answered, ReadOnlyCtx): (Answered<FileWritten>, ReadOnlyCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered == Answered::Yes(FileWritten::ReadOnly) {
            turn.to(turn.parent()).send(&ReportPass { summary: text!("read-only mount enforced") })?;
        } else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("expected ReadOnly, got {answered:?}") })?;
        }

        Ok(())
    }
}

/// Ask context for [`DaemonsScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.daemons_ctx")]
pub struct DaemonsCtx;

/// Scenario verifying that `Library` + `Daemons` roots are live and reachable inside a child environment.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.daemons")]
pub struct DaemonsScenario;

#[actor(parent = TestControl, depends(Daemons as DaemonsQuery))]
impl DaemonsScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path_as::<Daemons, DaemonsQuery>(())).ask(&ListDaemons, &DaemonsCtx)?;

        Ok(())
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, DaemonsCtx): (Answered<DaemonList>, DaemonsCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(list) => {
                let count = list.daemons.len();
                turn.to(turn.parent()).send(&ReportPass { summary: text!("daemons listed: {count}") })?;
            }
            Answered::No(why) => {
                turn.to(turn.parent()).send(&ReportFail { reason: text!("ListDaemons failed: {why:?}") })?;
            }
        }

        Ok(())
    }
}

aethereal_actor::guest!(
    PassScenario,
    FailScenario,
    TrapScenario,
    PingPongScenario,
    StallScenario,
    SleepScenario,
    FilesOverlayScenario,
    ReadOnlyFilesScenario,
    DaemonsScenario,
);

impl Upgrades for PassScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for FailScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for TrapScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for PingPongScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for StallScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for SleepScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for FilesOverlayScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for ReadOnlyFilesScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for DaemonsScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
