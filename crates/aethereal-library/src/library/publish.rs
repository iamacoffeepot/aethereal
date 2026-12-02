//! Modules of `Code` published again while the program runs, as one group: each read, compiled off the step thread,
//! committed once every module has compiled, and the group published as the head of every kind its modules make
//! (ADR-0054).

use super::{CompilingModule, FetchPhase, Fetching, Library, ReadingModule, Stage};
use crate::{Holder, Made, ModulesPublished, PublishModules, Unloaded};
use aethereal_actor::{
    Answered, Bytes, CodeCompiled, CompileCode, CompiledCode, Dependent, Fault, Handle, Level, Refused, Reply, Turn,
    path,
};
use aethereal_data::{FilePath, to_bytes};
use aethereal_files::{FileRead, Files, Namespace, ReadFile};
use std::collections::BTreeMap;
use std::mem;

impl Library {
    /// Reads the modules, once `Code` is published: answered once each is read, compiled, and published, or one is not.
    pub(super) fn handle_publish_modules(
        &mut self,
        PublishModules { paths }: PublishModules,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ModulesPublished>, Fault> {
        let is_open = matches!(self.stage, Stage::Open);
        if !is_open {
            return Ok(Reply::Now(ModulesPublished::Unopened));
        }
        if paths.is_empty() {
            return Ok(Reply::Now(ModulesPublished::Nothing));
        }
        let (held, later) = turn.hold();
        let number = self.next_number();
        for (place, module) in (0..).zip(&paths) {
            let read = ReadFile { namespace: Namespace::Code, path: module.clone() };
            turn.to(path::<Files>(())).ask(&read, &ReadingModule::Publishing { number, place })?;
        }
        self.fetching.insert(number, Fetching { held, paths, phase: FetchPhase::Reading(BTreeMap::new()) });

        Ok(Reply::Later(later))
    }
}

impl Library {
    /// The module at `place` in the paths of the publish asked under `number`, read as `answered` says: once the last
    /// is read, every module is compiled off the step thread before any is committed. One that is not read refuses the
    /// group at once, and the reads still to come are let go without compiling anything.
    pub(super) fn read_to_publish(
        &mut self,
        number: u64,
        place: u32,
        answered: Answered<FileRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(fetching) = self.fetching.get_mut(&number) else {
            return Ok(());
        };
        let FetchPhase::Reading(read) = &mut fetching.phase else {
            return Ok(());
        };
        let why = match answered {
            Answered::Yes(FileRead::Read { bytes }) => {
                read.insert(place, bytes);
                let is_read = read.len() == fetching.paths.len();
                if !is_read {
                    return Ok(());
                }
                let modules: Vec<Bytes> = mem::take(read).into_values().collect();
                let mut jobs = BTreeMap::new();
                for (place, module) in (0..).zip(&modules) {
                    let job = turn
                        .run(&CompileCode { code: module.clone() }, &CompilingModule::Publishing { number, place })?;
                    jobs.insert(place, job);
                }
                fetching.phase = FetchPhase::Compiling { modules, jobs, compiled: BTreeMap::new() };
                return Ok(());
            }
            Answered::Yes(FileRead::Missing) => Unloaded::Missing,
            Answered::Yes(FileRead::Unavailable) => Unloaded::Unavailable,
            Answered::Yes(FileRead::Failed) | Answered::No(_) => Unloaded::Unread,
        };
        let Some(Fetching { held, paths, .. }) = self.fetching.remove(&number) else {
            return Ok(());
        };
        let Some(path) = usize::try_from(place).ok().and_then(|at| paths.get(at)) else {
            return Ok(());
        };
        turn.answer(held, &ModulesPublished::Unloaded { path: path.clone(), why })?;

        Ok(())
    }

    /// The module at `place` in the publish asked under `number`, compiled off the step thread: once every module has
    /// compiled, all are committed and published as one group. One that fails cancels the rest, discards what compiled,
    /// and refuses the group without committing any module.
    pub(super) fn compiled_to_publish(
        &mut self,
        number: u64,
        place: u32,
        answered: Answered<CodeCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(fetching) = self.fetching.get_mut(&number) else {
            return Ok(());
        };
        let FetchPhase::Compiling { modules, jobs, compiled } = &mut fetching.phase else {
            return Ok(());
        };
        jobs.remove(&place);
        let why = match answered {
            Answered::Yes(CodeCompiled::Compiled { compiled: given }) => {
                let handle = turn.take(given)?;
                compiled.insert(place, handle);
                let is_compiled = compiled.len() == modules.len();
                if !is_compiled {
                    return Ok(());
                }
                let Some(Fetching { held, paths, phase: FetchPhase::Compiling { modules, compiled, .. } }) =
                    self.fetching.remove(&number)
                else {
                    return Ok(());
                };
                let published = self.publish_group(&paths, modules, compiled, turn)?;
                turn.answer(held, &published)?;
                return Ok(());
            }
            Answered::Yes(CodeCompiled::Unfit { why }) => format!("is no module this engine runs: {why:?}"),
            Answered::No(why) => format!("could not be compiled: {why:?}"),
        };
        let Some(Fetching { held, paths, phase: FetchPhase::Compiling { jobs, compiled, .. } }) =
            self.fetching.remove(&number)
        else {
            return Ok(());
        };
        Self::cancel_and_discard(jobs, compiled, turn)?;
        let Some(path) = usize::try_from(place).ok().and_then(|at| paths.get(at)) else {
            return Ok(());
        };
        turn.log(Level::Error, format_args!("`{path}` in `Code` {why}"));
        turn.answer(held, &ModulesPublished::Unloaded { path: path.clone(), why: Unloaded::Unfit })?;

        Ok(())
    }

    /// Commits every compiled module of `modules`, the modules of `Code` at `paths`, and publishes them as one group,
    /// the head of every kind each makes. Why the guests' host refused one, or the engine the publish, is logged as the
    /// library's.
    ///
    /// # Errors
    ///
    /// Why what the modules make, or the holders that refused them, did not encode, or a compiled handle was missing.
    fn publish_group(
        &mut self,
        paths: &[FilePath],
        modules: Vec<Bytes>,
        mut compiled: BTreeMap<u32, Handle<CompiledCode>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<ModulesPublished, Fault> {
        let mut made = Vec::with_capacity(modules.len());
        for (place, (path, module)) in (0..).zip(paths.iter().zip(&modules)) {
            let Some(handle) = compiled.remove(&place) else {
                Self::discard_all(compiled, turn)?;
                return Ok(ModulesPublished::Unloaded { path: path.clone(), why: Unloaded::Unfit });
            };
            let kinds = match turn.commit_code(module, handle)? {
                Ok(kinds) => kinds,
                Err(unfit) => {
                    Self::discard_all(compiled, turn)?;
                    turn.log(Level::Error, format_args!("`{path}` in `Code` is no module this engine runs: {unfit:?}"));
                    return Ok(ModulesPublished::Unloaded { path: path.clone(), why: Unloaded::Unfit });
                }
            };
            if kinds.is_empty() {
                Self::discard_all(compiled, turn)?;
                return Ok(ModulesPublished::Unloaded { path: path.clone(), why: Unloaded::MakesNothing });
            }
            made.push(Made { path: path.clone(), kinds });
        }

        // Put before the publish, so a group published is never answered as though it were not.
        let Ok(made_bytes) = turn.put(to_bytes(&made)?) else {
            turn.log(Level::Error, format_args!("the kinds {paths:?} make did not fit in the engine's blobs"));
            return Ok(ModulesPublished::Refused);
        };
        let kinds = made.into_iter().flat_map(|made| made.kinds);
        let refused = match self.publish(&modules, kinds, turn) {
            Ok(publish) => return Ok(ModulesPublished::Published { publish, modules, made: made_bytes }),
            Err(refused) => refused,
        };
        turn.log(Level::Error, format_args!("{paths:?} were not published: {refused:?}"));
        let published = match refused {
            Refused::Twice(kind) => ModulesPublished::Twice { kind },
            Refused::Dependents(dependents) => Self::dependents(dependents, turn)?,
            _ => ModulesPublished::Refused,
        };

        Ok(published)
    }

    /// The answer to a group refused as `dependents` rely on guests it moves for kinds it drops: each named.
    ///
    /// # Errors
    ///
    /// Why the holders did not encode.
    fn dependents(dependents: Vec<Dependent>, turn: &mut Turn<'_, Self>) -> Result<ModulesPublished, Fault> {
        let holders: Vec<Holder> = dependents.into_iter().map(Holder::of).collect();
        let Ok(holders) = turn.put(to_bytes(&holders)?) else {
            turn.log(
                Level::Error,
                format_args!("the holders that refused the group did not fit in the engine's blobs"),
            );
            return Ok(ModulesPublished::Refused);
        };

        Ok(ModulesPublished::Dependents { holders })
    }
}

impl Holder {
    /// `dependent` as the library answers it.
    fn of(Dependent { holder, kinds }: Dependent) -> Self {
        Self { path: holder, kinds }
    }
}
