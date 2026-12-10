//! Defaults: the modules a system ships, compiled apart from the steps and published only for the kinds that have no
//! head (ADR-0054).

use super::{
    CodeCompiled, CompilingDefaults, CompilingModule, CompilingStart, Defaulting, Deferred, Library, Reading, Stage,
};
use crate::{Defaulted, Defaults};
use aethereal_actor::{Answered, Bytes, CompiledCode, Fault, Handle, Level, Reply, Turn};
use aethereal_data::KindName;
use std::collections::{BTreeMap, BTreeSet};
use std::mem;

impl Library {
    /// Compiled and taken once `Code` is published, in arrival order; held until then while `Code` starts, so `Code`
    /// comes first; and answered that it stopped once it has.
    pub(super) fn handle_defaults(
        &mut self,
        Defaults { modules }: Defaults,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Defaulted>, Fault> {
        let deferred = match &mut self.stage {
            Stage::Listing(deferred)
            | Stage::Reading(Reading { deferred, .. })
            | Stage::Compiling(CompilingStart { deferred, .. }) => deferred,
            Stage::Stopped => return Ok(Reply::Now(Defaulted::Stopped)),
            Stage::Open => {
                if let Defaulting::Compiling { queued, .. } = &mut self.defaulting {
                    let (held, later) = turn.hold();
                    queued.push(Deferred { held, modules });
                    return Ok(Reply::Later(later));
                }
                if modules.is_empty() {
                    return Ok(Reply::Now(Defaulted::Taken { published: 0, kept: 0 }));
                }
                let (held, later) = turn.hold();
                self.enqueue_defaults(vec![Deferred { held, modules }], turn)?;
                return Ok(Reply::Later(later));
            }
        };
        let (held, later) = turn.hold();
        deferred.push(Deferred { held, modules });

        Ok(Reply::Later(later))
    }

    /// Takes `deferred` in arrival order once `Code` has opened: empty requests are answered at once, and the first
    /// non-empty one starts compiling with the rest queued behind it, each module on a compiler of its own. One whose
    /// compiler is refused its seat is answered that its module is unfit, and the next is taken.
    pub(super) fn enqueue_defaults(&mut self, deferred: Vec<Deferred>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut iter = deferred.into_iter();
        while let Some(next) = iter.next() {
            if next.modules.is_empty() {
                turn.answer(next.held, &Defaulted::Taken { published: 0, kept: 0 })?;
                continue;
            }
            let number = self.next_number();
            let compiling = |place| CompilingModule::Defaulting { number, place };
            match self.compile_all(&next.modules, compiling, turn)? {
                Ok(compilers) => {
                    let Deferred { held, modules } = next;
                    let active = CompilingDefaults { number, held, modules, compilers, compiled: BTreeMap::new() };
                    self.defaulting = Defaulting::Compiling { active, queued: iter.collect() };
                    return Ok(());
                }
                Err((place, refused)) => {
                    turn.log(Level::Error, format_args!("default {place} could not be compiled: {refused:?}"));
                    turn.answer(next.held, &Defaulted::Unfit { module: place })?;
                }
            }
        }

        Ok(())
    }

    /// The module at `place` in the defaults batch `number`, compiled apart from the steps: once every module of the
    /// batch has compiled, all are committed and published. One that fails cancels the rest, discards what compiled,
    /// answers `Defaulted::Unfit`, and starts the next queued defaults batch.
    pub(super) fn compiled_for_defaults(
        &mut self,
        number: u64,
        place: u32,
        answered: Answered<CodeCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Defaulting::Compiling { active, .. } = &mut self.defaulting else {
            return Ok(());
        };
        if active.number != number {
            return Ok(());
        }
        active.compilers.remove(&place);
        let why = match answered {
            Answered::Yes(CodeCompiled::Compiled { compiled }) => {
                let handle = turn.take(compiled)?;
                active.compiled.insert(place, handle);
                let is_compiled = active.compiled.len() == active.modules.len();
                if !is_compiled {
                    return Ok(());
                }
                let Defaulting::Compiling { active, queued } = mem::replace(&mut self.defaulting, Defaulting::Idle)
                else {
                    return Ok(());
                };
                let CompilingDefaults { held, modules, compiled, .. } = active;
                let defaulted = self.finish_defaults(&modules, compiled, turn)?;
                turn.answer(held, &defaulted)?;

                return self.enqueue_defaults(queued, turn);
            }
            Answered::Yes(CodeCompiled::Unfit { why }) => format!("is no module this engine runs: {why:?}"),
            Answered::Yes(CodeCompiled::Stopped) => String::from("was not compiled, its compiler stopped"),
            Answered::No(why) => format!("could not be compiled: {why:?}"),
        };
        let Defaulting::Compiling { active, queued } = mem::replace(&mut self.defaulting, Defaulting::Idle) else {
            return Ok(());
        };
        Self::cancel_and_discard(active.compilers, active.compiled, turn)?;
        turn.log(Level::Error, format_args!("default {place} {why}"));
        turn.answer(active.held, &Defaulted::Unfit { module: place })?;

        self.enqueue_defaults(queued, turn)
    }

    /// Commits every compiled module of `modules` and takes them as defaults, all or none: the modules none of whose
    /// kinds has a head are published as one group. A module that makes a kind with a head is kept whole, as a publish
    /// moves every kind its modules make: each of its kinds keeps the head it has, and one with none is left with none,
    /// logged.
    fn finish_defaults(
        &mut self,
        modules: &[Bytes],
        mut compiled: BTreeMap<u32, Handle<CompiledCode>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Defaulted, Fault> {
        let mut made: BTreeMap<KindName, usize> = BTreeMap::new();
        for (at, module) in modules.iter().enumerate() {
            let module_number = u32::try_from(at).unwrap_or(u32::MAX);
            let Some(handle) = compiled.remove(&module_number) else {
                Self::discard_all(compiled, turn)?;
                return Ok(Defaulted::Unfit { module: module_number });
            };
            let kinds = match turn.commit_code(module, handle)? {
                Ok(kinds) => kinds,
                Err(unfit) => {
                    Self::discard_all(compiled, turn)?;
                    turn.log(
                        Level::Error,
                        format_args!("default {module_number} is no module this engine runs: {unfit:?}"),
                    );
                    return Ok(Defaulted::Unfit { module: module_number });
                }
            };
            for kind in kinds {
                let is_twice = made.insert(kind.clone(), at).is_some();
                if is_twice {
                    Self::discard_all(compiled, turn)?;
                    return Ok(Defaulted::Twice { kind });
                }
            }
        }

        // The modules kept whole: each makes a kind with a head.
        let whole: BTreeSet<usize> = made.iter().filter(|(kind, _)| self.has_head(kind)).map(|(_, &at)| at).collect();
        let (mut publishing, mut kinds, mut held) = (BTreeSet::new(), Vec::new(), 0);
        for (kind, at) in made {
            if self.has_head(&kind) {
                held += 1;
            } else if whole.contains(&at) {
                turn.log(
                    Level::Warn,
                    format_args!("default {at} is kept, as it makes a kind with a head: `{kind}` has none"),
                );
            } else {
                publishing.insert(at);
                kinds.push(kind);
            }
        }
        let published = u32::try_from(kinds.len()).unwrap_or(u32::MAX);
        let group: Vec<Bytes> = publishing.into_iter().map(|at| modules[at].clone()).collect();
        let is_empty = group.is_empty();
        if !is_empty && let Err(refused) = self.publish(&group, kinds, turn) {
            turn.log(Level::Error, format_args!("the defaults were not published: {refused:?}"));
            return Ok(Defaulted::Refused);
        }

        Ok(Defaulted::Taken { published, kept: held })
    }
}
