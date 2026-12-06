//! The dataflow scheduler of one turn's tool calls (ADR-0069, §5): calls that only read a slot run together, and a call
//! that writes a slot runs after every call before it that touches the slot, and before every call after it that does.

use crate::{SlotName, ToolName, ToolOffer};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// One call of a wave: where it stands among the turn's calls, and the offer of the tool it calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledCall<'offer> {
    /// Its place among the turn's calls, as the model wrote them.
    pub index: usize,
    /// The offer of the tool it calls: none when the session offers no tool of its name, which is answered with an
    /// error without running, so it waits on nothing.
    pub offer: Option<&'offer ToolOffer>,
}

/// Calls that run together: none of them writes a slot another of them reads or writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wave<'offer> {
    /// Its calls, in the order the model wrote them.
    pub calls: Vec<ScheduledCall<'offer>>,
}

impl Wave<'_> {
    /// The places of its calls among the turn's calls.
    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.calls.iter().map(|call| call.index)
    }
}

/// The first wave each slot may next be touched in, by a reader and by a writer.
#[derive(Default)]
struct Frontier<'offer> {
    /// The wave after the last that writes each slot: a reader of it runs no earlier.
    readable_from: BTreeMap<&'offer SlotName, usize>,
    /// The wave after the last that reads or writes each slot: a writer of it runs no earlier.
    writable_from: BTreeMap<&'offer SlotName, usize>,
}

impl<'offer> Frontier<'offer> {
    /// The first wave `offer` may run in.
    fn earliest(&self, offer: &'offer ToolOffer) -> usize {
        let after_writes = offer.read_slots().into_iter().map(|slot| self.readable_from.get(slot).copied());
        let after_touches = offer.write_slots().into_iter().map(|slot| self.writable_from.get(slot).copied());

        after_writes.chain(after_touches).flatten().max().unwrap_or(0)
    }

    /// Records that `offer` runs in `wave`.
    fn place(&mut self, offer: &'offer ToolOffer, wave: usize) {
        let next = wave + 1;
        for slot in offer.read_slots() {
            raise(&mut self.writable_from, slot, next);
        }
        for slot in offer.write_slots() {
            raise(&mut self.readable_from, slot, next);
            raise(&mut self.writable_from, slot, next);
        }
    }
}

/// Raises the wave `slot` is next free from in `frontier` to at least `wave`.
fn raise<'offer>(frontier: &mut BTreeMap<&'offer SlotName, usize>, slot: &'offer SlotName, wave: usize) {
    let free_from = frontier.entry(slot).or_insert(wave);
    *free_from = (*free_from).max(wave);
}

/// Partitions the tool calls a turn made, named in the order the model wrote them, into waves run one after another.
///
/// Each call runs in the first wave the slots it touches allow: after every earlier call that writes a slot it reads,
/// and, if it writes a slot, after every earlier call that reads or writes it. So calls that only read a slot run
/// together, a writer of a slot is a barrier on it in program order, and calls on disjoint slots, or on none, never
/// wait on each other. A call of a tool the session does not offer touches no slot, and runs in the first wave. No wave
/// is empty, and each lists its calls in the order the model wrote them.
pub fn plan_waves<'call, 'offer>(
    calls: impl IntoIterator<Item = &'call ToolName>,
    offers: &'offer [ToolOffer],
) -> Vec<Wave<'offer>> {
    let mut frontier = Frontier::default();
    let mut waves: Vec<Wave<'offer>> = Vec::new();
    for (index, name) in calls.into_iter().enumerate() {
        let offer = offers.iter().find(|offer| offer.tool_name == *name);
        let wave = offer.map_or(0, |offer| frontier.earliest(offer));
        if let Some(offer) = offer {
            frontier.place(offer, wave);
        }

        // A call's wave is at most one past the last a call is in, so the waves grow one at a time with none empty.
        if wave == waves.len() {
            waves.push(Wave::default());
        }
        if let Some(placed) = waves.get_mut(wave) {
            placed.calls.push(ScheduledCall { index, offer });
        }
    }

    waves
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputBinding;
    use crate::samples::{field, program, slot, tool};
    use alloc::vec;
    use alloc::vec::Vec;

    /// The offer of `name`, reading `reads` through fields of the same names and writing `writes` through fields of
    /// the same names.
    fn offer(name: &str, reads: &[&str], writes: &[&str]) -> ToolOffer {
        let input_bindings = reads.iter().map(|read| (field(read), slot(read))).collect();
        let output_binding = match writes {
            [] => None,
            [only] => Some(OutputBinding::Root(slot(only))),
            several => Some(OutputBinding::Fields(several.iter().map(|write| (field(write), slot(write))).collect())),
        };

        ToolOffer { tool_name: tool(name), description: None, program: program(), input_bindings, output_binding }
    }

    /// The offers every test plans over.
    fn offers() -> Vec<ToolOffer> {
        vec![
            offer("read", &["workspace"], &[]),
            offer("list", &["workspace"], &[]),
            offer("edit", &["workspace"], &["workspace"]),
            offer("fetch", &[], &["remote"]),
            offer("stamp", &[], &["log"]),
            offer("sync", &["remote"], &["workspace", "log"]),
            offer("now", &[], &[]),
            offer("diff", &["remote", "workspace"], &[]),
        ]
    }

    /// The places of the calls of each wave planned for `calls`.
    fn planned(calls: &[&str]) -> Vec<Vec<usize>> {
        let offers = offers();
        let names: Vec<ToolName> = calls.iter().map(|name| tool(name)).collect();

        plan_waves(&names, &offers).iter().map(|wave| wave.indices().collect()).collect()
    }

    #[test]
    fn no_calls_plan_no_waves() {
        // Catches a plan that opens an empty first wave, which a reactor would dispatch as a batch of nothing.
        assert_eq!(planned(&[]), Vec::<Vec<usize>>::new());
    }

    #[test]
    fn readers_of_one_slot_run_together() {
        // Catches a scheduler that serializes every call touching a slot, losing the read fan-out.
        assert_eq!(planned(&["read", "list", "read", "now"]), vec![vec![0, 1, 2, 3]]);
    }

    #[test]
    fn a_writer_between_readers_makes_three_waves() {
        // Catches a writer joined to the readers before it, or the reader after it run before it, so it reads the
        // slot as it stood before the write.
        assert_eq!(planned(&["read", "edit", "read"]), vec![vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn two_writers_of_one_slot_run_in_order() {
        // Catches two writers of a slot put in one wave, whose updates would race.
        assert_eq!(planned(&["edit", "edit"]), vec![vec![0], vec![1]]);
    }

    #[test]
    fn writers_of_disjoint_slots_run_together() {
        // Catches a writer treated as a barrier on every slot rather than its own.
        assert_eq!(planned(&["fetch", "stamp", "edit", "now"]), vec![vec![0, 1, 2, 3]]);
    }

    #[test]
    fn a_call_waits_only_on_the_slots_it_touches() {
        // Catches a scheduler that cuts waves in program order, so a call waits on an earlier call on another slot.
        // `sync` reads `remote` after `fetch` writes it, and writes `workspace` after `read` reads it; `list` reads
        // `workspace` after `sync` writes it; `stamp` writes `log` after `sync` does; `read` again has nothing to wait
        // for but the writer of its slot, `sync`, and so joins `list`.
        assert_eq!(
            planned(&["fetch", "read", "sync", "now", "list", "stamp", "read"]),
            vec![vec![0, 1, 3], vec![2], vec![4, 5, 6]]
        );
    }

    #[test]
    fn a_writer_waits_for_a_reader_held_back_by_another_slot() {
        // Catches a writer placed after the last writer of its slot alone, so it runs before, or beside, a reader of
        // the slot that another slot held back: `diff` waits on `fetch` for `remote`, and `edit` must wait on `diff`.
        assert_eq!(planned(&["fetch", "diff", "edit"]), vec![vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn unknown_tools_run_first_and_hold_nothing_back() {
        // Catches an unknown tool that panics, is dropped from the plan so its error is never answered, or blocks
        // calls after it.
        let offers = offers();
        let names = [tool("edit"), tool("missing"), tool("read")];
        let waves = plan_waves(&names, &offers);
        let places: Vec<Vec<usize>> = waves.iter().map(|wave| wave.indices().collect()).collect();
        assert_eq!(places, vec![vec![0, 1], vec![2]]);
        let missing = waves.first().and_then(|wave| wave.calls.get(1)).map(|call| call.offer);
        assert_eq!(missing, Some(None));
        let read = waves.get(1).and_then(|wave| wave.calls.first()).and_then(|call| call.offer);
        assert_eq!(read.map(|offer| offer.tool_name.as_str()), Some("read"));
    }

    #[test]
    fn calls_keep_their_places_and_order_within_waves() {
        // Catches a wave that lists its calls by tool or by completion rather than as the model wrote them, so
        // results are matched to the wrong calls.
        let planned = planned(&["now", "edit", "read", "list", "fetch", "edit", "now"]);
        assert_eq!(planned, vec![vec![0, 1, 4, 6], vec![2, 3], vec![5]]);
        let mut every: Vec<usize> = planned.concat();
        every.sort_unstable();
        assert_eq!(every, (0..7).collect::<Vec<_>>());
    }
}
