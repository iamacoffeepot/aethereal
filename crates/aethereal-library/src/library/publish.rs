//! Modules published while the program runs, as one group: modules of `Code` each read, or modules sent as blobs, then
//! every one compiled apart from the steps, committed once all have compiled, and the group published as the head of
//! every kind its modules make (ADR-0054). Both asks share every step after the read, and differ only in how a module
//! is named and how what became of the group is answered.

use super::{
    Answering, CodeCompiled, CompilingModule, Library, PendingSync, PublishPhase, Publishing, ReadingModule, Stage,
};
use crate::{BytesPublished, Holder, Made, MadeModule, ModulesPublished, PublishBytes, PublishModules, Unloaded};
use aethereal_actor::{Answered, Bytes, CompiledCode, Dependent, Fault, Handle, Level, Refused, Reply, Turn, path};
use aethereal_data::{EncodeError, KindName, to_bytes};
use aethereal_files::{FileRead, Files, Mount, ReadFile};
use std::collections::BTreeMap;
use std::mem;

/// What became of a group the library compiled, before it is answered as it was asked.
enum Grouped {
    /// Published under `publish`: `made` is what each module makes, written as the ask answers it, in a blob.
    Published { publish: u64, modules: Vec<Bytes>, made: Bytes, kinds: Vec<KindName> },
    /// The module at `place` is no module this engine runs.
    Unfit { place: u32 },
    /// The module at `place` makes no actor type.
    MakesNothing { place: u32 },
    /// Two of the modules make the kind of this name.
    Twice { kind: KindName },
    /// Live actors outside the group rely on guests it moves for kinds it drops: a `Vec<Holder>`, in a blob.
    Dependents { holders: Bytes },
    /// The engine refused the publish, or a blob of the answer.
    Refused,
}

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
            let read = ReadFile { mount: Mount::code(), path: module.clone() };
            turn.to(path::<Files>(())).ask(&read, &ReadingModule::Publishing { number, place })?;
        }
        let publishing =
            Publishing { answering: Answering::Paths { held, paths }, phase: PublishPhase::Reading(BTreeMap::new()) };
        self.publishing.insert(number, publishing);

        Ok(Reply::Later(later))
    }

    /// Compiles the modules sent, once `Code` is published: answered once each is compiled and published, or one is
    /// not. Nothing is read, so they go straight to the compiles a [`PublishModules`] runs once its reads are in.
    pub(super) fn handle_publish_bytes(
        &mut self,
        PublishBytes { modules }: PublishBytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<BytesPublished>, Fault> {
        let is_open = matches!(self.stage, Stage::Open);
        if !is_open {
            return Ok(Reply::Now(BytesPublished::Unopened));
        }
        if modules.is_empty() {
            return Ok(Reply::Now(BytesPublished::Nothing));
        }
        let (held, later) = turn.hold();
        let number = self.next_number();
        self.compile_group(number, Answering::Bytes { held }, modules, turn)?;

        Ok(Reply::Later(later))
    }

    /// Stands up a compiler for every module of `modules`, for the publish asked under `number` and answered as
    /// `answering` says: it then stands compiling, or, when a compiler is refused its seat, is answered that its module
    /// is unfit.
    fn compile_group(
        &mut self,
        number: u64,
        answering: Answering,
        modules: Vec<Bytes>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let compiling = |place| CompilingModule::Publishing { number, place };
        match self.compile_all(&modules, compiling, turn)? {
            Ok(compilers) => {
                let phase = PublishPhase::Compiling { modules, compilers, compiled: BTreeMap::new() };
                self.publishing.insert(number, Publishing { answering, phase });

                Ok(())
            }
            Err((place, refused)) => {
                turn.log(Level::Error, format_args!("{} could not be compiled: {refused:?}", answering.module(place)));

                Self::answer_group(answering, Grouped::Unfit { place }, turn)
            }
        }
    }
}

impl Library {
    /// The module at `place` in the paths of the publish asked under `number`, read as `answered` says: once the last
    /// is read, every module is compiled apart from the steps before any is committed. One that is not read refuses the
    /// group at once, and the reads still to come are let go without compiling anything.
    pub(super) fn read_to_publish(
        &mut self,
        number: u64,
        place: u32,
        answered: Answered<FileRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(publishing) = self.publishing.get_mut(&number) else {
            return Ok(());
        };
        let (Answering::Paths { paths, .. }, PublishPhase::Reading(read)) =
            (&publishing.answering, &mut publishing.phase)
        else {
            return Ok(());
        };
        let why = match answered {
            Answered::Yes(FileRead::Read { bytes }) => {
                read.insert(place, bytes);
                let is_read = read.len() == paths.len();
                if !is_read {
                    return Ok(());
                }
                let modules: Vec<Bytes> = mem::take(read).into_values().collect();
                let Some(Publishing { answering, .. }) = self.publishing.remove(&number) else {
                    return Ok(());
                };
                return self.compile_group(number, answering, modules, turn);
            }
            Answered::Yes(FileRead::Missing) => Unloaded::Missing,
            Answered::Yes(FileRead::Unavailable) => Unloaded::Unavailable,
            Answered::Yes(FileRead::Failed) | Answered::No(_) => Unloaded::Unread,
        };
        let Some(Publishing { answering: Answering::Paths { held, paths }, .. }) = self.publishing.remove(&number)
        else {
            return Ok(());
        };
        let Some(path) = usize::try_from(place).ok().and_then(|at| paths.get(at)) else {
            return Ok(());
        };
        turn.answer(held, &ModulesPublished::Unloaded { path: path.clone(), why })?;

        Ok(())
    }

    /// The module at `place` in the publish asked under `number`, compiled apart from the steps: once every module has
    /// compiled, all are committed and published as one group. One that fails cancels the rest, discards what compiled,
    /// and refuses the group without committing any module.
    pub(super) fn compiled_to_publish(
        &mut self,
        number: u64,
        place: u32,
        answered: Answered<CodeCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(publishing) = self.publishing.get_mut(&number) else {
            return Ok(());
        };
        let PublishPhase::Compiling { modules, compilers, compiled } = &mut publishing.phase else {
            return Ok(());
        };
        compilers.remove(&place);
        let why = match answered {
            Answered::Yes(CodeCompiled::Compiled { compiled: given }) => {
                let handle = turn.take(given)?;
                compiled.insert(place, handle);
                let is_compiled = compiled.len() == modules.len();
                if !is_compiled {
                    return Ok(());
                }
                let Some(Publishing { answering, phase: PublishPhase::Compiling { modules, compiled, .. } }) =
                    self.publishing.remove(&number)
                else {
                    return Ok(());
                };
                let grouped = self.publish_group(&answering, modules, compiled, turn)?;
                if let Grouped::Published { publish, modules, made, kinds } = grouped {
                    if self.hook.is_some() {
                        let pending = match answering {
                            Answering::Paths { held, .. } => PendingSync::Modules { held, publish, modules, made },
                            Answering::Bytes { held } => PendingSync::Bytes { held, publish, made },
                        };
                        return self.sync_with_hook(publish, kinds, pending, turn);
                    }
                    return Self::answer_group(answering, Grouped::Published { publish, modules, made, kinds }, turn);
                }
                return Self::answer_group(answering, grouped, turn);
            }
            Answered::Yes(CodeCompiled::Unfit { why }) => format!("is no module this engine runs: {why}"),
            Answered::No(why) => format!("could not be compiled: {why:?}"),
        };
        let Some(Publishing { answering, phase: PublishPhase::Compiling { compilers, compiled, .. } }) =
            self.publishing.remove(&number)
        else {
            return Ok(());
        };
        Self::cancel_and_discard(compilers, compiled, turn)?;
        turn.log(Level::Error, format_args!("{} {why}", answering.module(place)));

        Self::answer_group(answering, Grouped::Unfit { place }, turn)
    }

    /// Commits every compiled module of `modules`, asked for as `answering` says, and publishes them as one group, the
    /// head of every kind each makes. Why the guests' host refused one, or the engine the publish, is logged as the
    /// library's.
    ///
    /// # Errors
    ///
    /// Why what the modules make, or the holders that refused them, did not encode.
    fn publish_group(
        &mut self,
        answering: &Answering,
        modules: Vec<Bytes>,
        mut compiled: BTreeMap<u32, Handle<CompiledCode>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Grouped, Fault> {
        let mut made = Vec::with_capacity(modules.len());
        for (place, module) in (0..).zip(&modules) {
            let Some(handle) = compiled.remove(&place) else {
                Self::discard_all(compiled, turn)?;
                return Ok(Grouped::Unfit { place });
            };
            let kinds = match turn.commit_code(module, handle)? {
                Ok(kinds) => kinds,
                Err(unfit) => {
                    Self::discard_all(compiled, turn)?;
                    let module = answering.module(place);
                    turn.log(Level::Error, format_args!("{module} is no module this engine runs: {unfit}"));
                    return Ok(Grouped::Unfit { place });
                }
            };
            if kinds.is_empty() {
                Self::discard_all(compiled, turn)?;
                return Ok(Grouped::MakesNothing { place });
            }
            made.push(kinds);
        }

        // Put before the publish, so a group published is never answered as though it were not.
        let Ok(made_bytes) = turn.put(answering.made(&made)?) else {
            turn.log(
                Level::Error,
                format_args!("the kinds {} make did not fit in the engine's blobs", answering.group()),
            );
            return Ok(Grouped::Refused);
        };
        let kind_blobs = made
            .into_iter()
            .zip(modules.iter())
            .flat_map(|(kinds, blob)| kinds.into_iter().map(move |kind| (kind, blob.clone())));
        let refused = match self.publish(&modules, kind_blobs, turn) {
            Ok((publish, kinds)) => return Ok(Grouped::Published { publish, modules, made: made_bytes, kinds }),
            Err(refused) => refused,
        };
        turn.log(Level::Error, format_args!("{} were not published: {refused:?}", answering.group()));
        let grouped = match refused {
            Refused::Twice(kind) => Grouped::Twice { kind },
            Refused::Dependents(dependents) => Self::dependents(dependents, turn)?,
            _ => Grouped::Refused,
        };

        Ok(grouped)
    }

    /// The group refused as `dependents` rely on guests it moves for kinds it drops: each named.
    ///
    /// # Errors
    ///
    /// Why the holders did not encode.
    fn dependents(dependents: Vec<Dependent>, turn: &mut Turn<'_, Self>) -> Result<Grouped, Fault> {
        let holders: Vec<Holder> = dependents.into_iter().map(Holder::of).collect();
        let Ok(holders) = turn.put(to_bytes(&holders)?) else {
            turn.log(
                Level::Error,
                format_args!("the holders that refused the group did not fit in the engine's blobs"),
            );
            return Ok(Grouped::Refused);
        };

        Ok(Grouped::Dependents { holders })
    }

    /// Answers the publish `answering` holds with what became of its group, `grouped`, as it was asked.
    fn answer_group(answering: Answering, grouped: Grouped, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match answering {
            Answering::Paths { held, paths } => {
                let unloaded = |place: u32, why| {
                    let path = usize::try_from(place).ok().and_then(|at| paths.get(at)).cloned()?;

                    Some(ModulesPublished::Unloaded { path, why })
                };
                let published = match grouped {
                    Grouped::Published { publish, modules, made, .. } => {
                        Some(ModulesPublished::Published { publish, modules, made })
                    }
                    Grouped::Unfit { place } => unloaded(place, Unloaded::Unfit),
                    Grouped::MakesNothing { place } => unloaded(place, Unloaded::MakesNothing),
                    Grouped::Twice { kind } => Some(ModulesPublished::Twice { kind }),
                    Grouped::Dependents { holders } => Some(ModulesPublished::Dependents { holders }),
                    Grouped::Refused => Some(ModulesPublished::Refused),
                };
                let Some(published) = published else {
                    return Ok(());
                };
                turn.answer(held, &published)?;
            }
            Answering::Bytes { held } => {
                let published = match grouped {
                    Grouped::Published { publish, made, .. } => BytesPublished::Published { publish, made },
                    Grouped::Unfit { place } => BytesPublished::Unfit { module: place },
                    Grouped::MakesNothing { place } => BytesPublished::MakesNothing { module: place },
                    Grouped::Twice { kind } => BytesPublished::Twice { kind },
                    Grouped::Dependents { holders } => BytesPublished::Dependents { holders },
                    Grouped::Refused => BytesPublished::Refused,
                };
                turn.answer(held, &published)?;
            }
        }

        Ok(())
    }
}

impl Answering {
    /// The module at `place`, as the library's log names it.
    fn module(&self, place: u32) -> String {
        let path = match self {
            Self::Paths { paths, .. } => usize::try_from(place).ok().and_then(|at| paths.get(at)),
            Self::Bytes { .. } => None,
        };

        path.map_or_else(|| format!("module {place} sent"), |path| format!("`{path}` in `Code`"))
    }

    /// The group, as the library's log names it.
    fn group(&self) -> String {
        match self {
            Self::Paths { paths, .. } => format!("{paths:?}"),
            Self::Bytes { .. } => String::from("the modules sent"),
        }
    }

    /// What each module of the group makes, `made`, in the order asked, written as the ask answers it.
    ///
    /// # Errors
    ///
    /// Why it did not encode.
    fn made(&self, made: &[Vec<KindName>]) -> Result<Vec<u8>, EncodeError> {
        match self {
            Self::Paths { paths, .. } => {
                let made: Vec<Made> = paths
                    .iter()
                    .zip(made)
                    .map(|(path, kinds)| Made { path: path.clone(), kinds: kinds.clone() })
                    .collect();
                to_bytes(&made)
            }
            Self::Bytes { .. } => {
                let made: Vec<MadeModule> =
                    (0..).zip(made).map(|(module, kinds)| MadeModule { module, kinds: kinds.clone() }).collect();
                to_bytes(&made)
            }
        }
    }
}

impl Holder {
    /// `dependent` as the library answers it.
    fn of(Dependent { holder, kinds }: Dependent) -> Self {
        Self { path: holder, kinds }
    }
}
