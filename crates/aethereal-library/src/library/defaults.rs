//! Defaults: the modules a system ships, published only for the kinds that have no head (ADR-0054).

use super::{Deferred, Library, Reading, Stage};
use crate::{Defaulted, Defaults};
use aethereal_actor::{Bytes, Fault, Level, Reply, Turn};
use aethereal_data::KindName;
use std::collections::{BTreeMap, BTreeSet};

impl Library {
    /// Taken at once while the library is open; held until `Code` is published while it starts, so `Code` comes first;
    /// and answered that it stopped once it has.
    #[allow(clippy::unnecessary_wraps, reason = "a handler's body, it takes and answers what its handler does")]
    pub(super) fn handle_defaults(
        &mut self,
        Defaults { modules }: Defaults,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Defaulted>, Fault> {
        let deferred = match &mut self.stage {
            Stage::Listing(deferred) | Stage::Reading(Reading { deferred, .. }) => deferred,
            Stage::Open => return Ok(Reply::Now(self.take_defaults(&modules, turn))),
            Stage::Stopped => return Ok(Reply::Now(Defaulted::Stopped)),
        };
        let (held, later) = turn.hold();
        deferred.push(Deferred { held, modules });

        Ok(Reply::Later(later))
    }
}

impl Library {
    /// Takes `modules` as defaults, all or none: each is taken in as code, and the modules none of whose kinds has a
    /// head are published as one group. A module that makes a kind with a head is kept whole, as a publish moves every
    /// kind its modules make: each of its kinds keeps the head it has, and one with none is left with none, logged.
    pub(super) fn take_defaults(&mut self, modules: &[Bytes], turn: &mut Turn<'_, Self>) -> Defaulted {
        let mut made: BTreeMap<KindName, usize> = BTreeMap::new();
        for (at, module) in modules.iter().enumerate() {
            let module_number = u32::try_from(at).unwrap_or(u32::MAX);
            let kinds = match turn.load_code(module) {
                Ok(kinds) => kinds,
                Err(unfit) => {
                    turn.log(
                        Level::Error,
                        format_args!("default {module_number} is no module this engine runs: {unfit:?}"),
                    );
                    return Defaulted::Unfit { module: module_number };
                }
            };
            for kind in kinds {
                let is_twice = made.insert(kind.clone(), at).is_some();
                if is_twice {
                    return Defaulted::Twice { kind };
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
            return Defaulted::Refused;
        }

        Defaulted::Taken { published, kept: held }
    }
}
