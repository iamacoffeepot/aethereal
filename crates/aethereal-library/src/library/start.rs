//! The library as the program starts: `Code` listed, each module read and compiled apart from the steps, and every kind
//! each makes published once all have compiled, or the program stopped naming the modules that kept it from starting
//! (ADR-0054).

use super::{
    CodeCompiled, CompilingModule, CompilingStart, Deferred, Library, Listing, Module, PendingSync, Reading,
    ReadingModule, Stage,
};
use crate::Defaulted;
use aethereal_actor::{Answered, Bytes, CompiledCode, Fault, Handle, Level, Turn, path};
use aethereal_data::{FilePath, KindName};
use aethereal_files::{FileRead, Files, FilesListed, Mount, ReadFile};
use std::collections::{BTreeMap, BTreeSet};
use std::mem;

impl Library {
    /// `Code` listed: each module read, or `Code` published at once when it holds none.
    pub(super) fn handle_files_listed(
        &mut self,
        (answered, Listing): (Answered<FilesListed>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Listing(deferred) = mem::replace(&mut self.stage, Stage::Stopped) else {
            return Ok(());
        };
        let paths = match answered {
            Answered::Yes(FilesListed::Listed { paths }) => paths,
            // A program with no `Code`, or a host with nowhere to keep one, runs no module of its own.
            Answered::Yes(FilesListed::Missing | FilesListed::Unavailable) => Vec::new(),
            Answered::Yes(FilesListed::NotListed | FilesListed::Failed) => {
                return self.stop(turn, "`Code` could not be listed", deferred);
            }
            Answered::No(why) => return self.stop(turn, &format!("`Files` did not list `Code`: {why:?}"), deferred),
        };
        if paths.is_empty() {
            return self.open_empty(deferred, turn);
        }
        let left = u32::try_from(paths.len()).unwrap_or(u32::MAX);
        for module in paths {
            let read = ReadFile { mount: Mount::code(), path: module.clone() };
            turn.to(path::<Files>(())).ask(&read, &ReadingModule::Starting { path: module })?;
        }
        self.stage = Stage::Reading(Reading { read: Vec::new(), left, deferred });

        Ok(())
    }
}

impl Library {
    /// The module of `Code` at `path`, read as the program starts, as `answered` says: once the last is read, every
    /// module is compiled apart from the steps before any is committed.
    pub(super) fn read_as_starting(
        &mut self,
        path: FilePath,
        answered: Answered<FileRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Reading(reading) = &mut self.stage else {
            return Ok(());
        };
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            let deferred = mem::take(&mut reading.deferred);
            return self.stop(turn, &format!("`{path}` in `Code` could not be read"), deferred);
        };
        reading.read.push(Module { path, blob: bytes });
        reading.left = reading.left.saturating_sub(1);
        let is_read = reading.left == 0;
        if !is_read {
            return Ok(());
        }
        let (mut modules, deferred) = (mem::take(&mut reading.read), mem::take(&mut reading.deferred));
        modules.sort_by(|a, b| a.path.cmp(&b.path));
        let blobs = modules.iter().map(|module| &module.blob);
        let compilers = match self.compile_all(blobs, |place| CompilingModule::Starting { place }, turn)? {
            Ok(compilers) => compilers,
            Err((place, refused)) => {
                let why = format!("could not be compiled: {refused:?}");
                return self.stop(turn, &Self::in_code(&modules, place, &why), deferred);
            }
        };
        self.stage = Stage::Compiling(CompilingStart { modules, compilers, compiled: BTreeMap::new(), deferred });

        Ok(())
    }

    /// The module at `place` in `Code`, compiled as the program starts: once every module has compiled, all are
    /// committed and published as one group. One that fails cancels the rest, discards what compiled, and stops the
    /// program without committing any module.
    pub(super) fn compiled_as_starting(
        &mut self,
        place: u32,
        answered: Answered<CodeCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Compiling(compiling) = &mut self.stage else {
            return Ok(());
        };
        compiling.compilers.remove(&place);
        let why = match answered {
            Answered::Yes(CodeCompiled::Compiled { compiled }) => {
                let handle = turn.take(compiled)?;
                compiling.compiled.insert(place, handle);
                let is_compiled = compiling.compiled.len() == compiling.modules.len();
                if !is_compiled {
                    return Ok(());
                }
                let Stage::Compiling(CompilingStart { modules, compiled, deferred, .. }) =
                    mem::replace(&mut self.stage, Stage::Stopped)
                else {
                    return Ok(());
                };

                return self.open(&modules, compiled, deferred, turn);
            }
            Answered::Yes(CodeCompiled::Unfit { why }) => format!("is no module this engine runs: {why}"),
            Answered::No(why) => format!("could not be compiled: {why:?}"),
        };
        let Stage::Compiling(CompilingStart { modules, compilers, compiled, deferred }) =
            mem::replace(&mut self.stage, Stage::Stopped)
        else {
            return Ok(());
        };
        Self::cancel_and_discard(compilers, compiled, turn)?;

        self.stop(turn, &Self::in_code(&modules, place, &why), deferred)
    }

    /// What the log says of the module at `place` in `modules`, of `Code`, that `why`.
    fn in_code(modules: &[Module], place: u32, why: &str) -> String {
        usize::try_from(place)
            .ok()
            .and_then(|at| modules.get(at))
            .map_or_else(|| format!("a module in `Code` {why}"), |module| format!("`{}` in `Code` {why}", module.path))
    }

    /// Opens when `Code` held no modules, taking any defaults held meanwhile in arrival order.
    fn open_empty(&mut self, deferred: Vec<Deferred>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stage = Stage::Open;
        self.enqueue_defaults(deferred, turn)
    }

    /// Commits every compiled module of `modules`, publishes every kind they make as one group, and opens: the defaults
    /// `deferred` held meanwhile are taken in the order asked. Two modules that make one kind, or one the guests' host
    /// refuses, stop the program instead, as does a refused publish. A module that makes no actor type is in no group.
    fn open(
        &mut self,
        modules: &[Module],
        mut compiled: BTreeMap<u32, Handle<CompiledCode>>,
        deferred: Vec<Deferred>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let mut made: BTreeMap<KindName, usize> = BTreeMap::new();
        for (at, module) in modules.iter().enumerate() {
            let place = u32::try_from(at).unwrap_or(u32::MAX);
            let Some(handle) = compiled.remove(&place) else {
                Self::discard_all(compiled, turn)?;
                let why = format!("`{}` in `Code` had no compiled code", module.path);
                return self.stop(turn, &why, deferred);
            };
            let kinds = match turn.commit_code(&module.blob, handle)? {
                Ok(kinds) => kinds,
                Err(unfit) => {
                    Self::discard_all(compiled, turn)?;
                    let why = format!("`{}` in `Code` is no module this engine runs: {unfit}", module.path);
                    return self.stop(turn, &why, deferred);
                }
            };
            for kind in kinds {
                if let Some(&first) = made.get(&kind) {
                    Self::discard_all(compiled, turn)?;
                    let first = &modules[first].path;
                    let why = format!("`{first}` and `{}` in `Code` both make `{kind}`", module.path);
                    return self.stop(turn, &why, deferred);
                }
                made.insert(kind, at);
            }
        }
        let making: BTreeSet<usize> = made.values().copied().collect();
        let group: Vec<Bytes> = making.into_iter().map(|at| modules[at].blob.clone()).collect();
        if !group.is_empty() {
            let kind_blobs = made.into_iter().map(|(kind, at)| (kind, modules[at].blob.clone()));
            let (number, kinds) = match self.publish(&group, kind_blobs, turn) {
                Ok(published) => published,
                Err(refused) => return self.stop(turn, &format!("`Code` was not published: {refused:?}"), deferred),
            };
            if self.hook.is_some() {
                self.stage = Stage::Syncing { deferred };
                return self.sync_with_hook(number, kinds, PendingSync::Start, turn);
            }
        }
        self.stage = Stage::Open;
        self.enqueue_defaults(deferred, turn)
    }

    /// Stops the program as it starts, for `why`, logged as the library's own: the defaults `deferred` held meanwhile
    /// are answered that it stopped.
    pub(super) fn stop(&mut self, turn: &mut Turn<'_, Self>, why: &str, deferred: Vec<Deferred>) -> Result<(), Fault> {
        turn.log(Level::Error, format_args!("{why}, so the program stops"));
        turn.quit();
        self.stage = Stage::Stopped;
        for Deferred { held, .. } in deferred {
            turn.answer(held, &Defaulted::Stopped)?;
        }

        Ok(())
    }
}
