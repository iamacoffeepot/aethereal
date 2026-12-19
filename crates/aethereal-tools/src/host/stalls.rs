//! The worker of `recent_stalls`, `RecentStallsTool`, which reads frozen stall snapshots as the step began.

use super::logs::spoken_name;
use crate::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use crate::{
    DEFAULT_STALLS, ReadRecentStalls, RecentStallsReport, StallDetail, StallEntry, StallHopEntry, StallOrder,
    StallTurnEntry,
};
use aethereal_actor::{
    ActorRef, Anywhere, Fault, MOST_STALLS, ProtocolRef, RecentStalls, StallHop, StallReport, StallSnapshot, StallTurn,
    Turn, actor,
};
use aethereal_data::{Budget, Plain, from_bytes, text, to_bytes};

/// The most bytes reading an input may take. It holds optional filter/order/detail flags.
const INPUT_BYTES: usize = 1024;

/// Nanoseconds per millisecond for converting between wire units.
const NANOS_PER_MILLIS: u64 = 1_000_000;

impl StallTurnEntry {
    /// `turn` as the agent reads it.
    fn of(turn: StallTurn) -> Self {
        Self {
            step: turn.step,
            depth: turn.depth,
            actor: spoken_name(&turn.actor),
            from: spoken_name(&turn.from),
            mail_kind: turn.mail_kind,
            payload_bytes: turn.payload_bytes,
            duration_nanos: turn.duration_nanos,
            sent_count: turn.sent_count,
            fused: turn.fused,
        }
    }
}

impl StallHopEntry {
    /// `hop` as the agent reads it.
    fn of(hop: StallHop) -> Self {
        Self {
            step: hop.step,
            depth: hop.depth,
            actor: spoken_name(&hop.actor),
            from: spoken_name(&hop.from),
            mail_kind: hop.mail_kind,
            count: hop.count,
            total_nanos: hop.total_nanos,
            max_nanos: hop.max_nanos,
            payload_bytes: hop.payload_bytes,
            sent_count: hop.sent_count,
            fused: hop.fused,
        }
    }
}

impl StallEntry {
    /// `snapshot` as the agent reads it at `detail`.
    fn of(snapshot: StallSnapshot, detail: StallDetail) -> Self {
        let (causal_chain, chain_omitted, other_hot_turns) = match detail {
            StallDetail::Summary => {
                let hidden_hops = u32::try_from(snapshot.causal_chain.len()).unwrap_or(u32::MAX);
                (Vec::new(), snapshot.chain_omitted.saturating_add(hidden_hops), Vec::new())
            }
            StallDetail::Full => (
                snapshot.causal_chain.into_iter().map(StallHopEntry::of).collect(),
                snapshot.chain_omitted,
                snapshot.other_hot_turns.into_iter().map(StallTurnEntry::of).collect(),
            ),
        };

        Self {
            step: snapshot.step,
            time_millis: snapshot.time_nanos / NANOS_PER_MILLIS,
            step_millis: snapshot.step_nanos / NANOS_PER_MILLIS,
            step_nanos: snapshot.step_nanos,
            root_sender: spoken_name(&snapshot.root_sender),
            root_count: snapshot.root_count,
            hot_turn: StallTurnEntry::of(snapshot.hot_turn),
            causal_chain,
            chain_omitted,
            other_hot_turns,
            background_turns: snapshot.background_turns,
            background_nanos: snapshot.background_nanos,
        }
    }
}

impl RecentStallsReport {
    /// `report` as the agent reads it from `order` at `detail`, filtered by `min_nanos` and bounded to `most`.
    fn of(report: StallReport, order: StallOrder, detail: StallDetail, most: usize, min_nanos: u64) -> Self {
        let source = match order {
            StallOrder::Recent => report.stalls,
            StallOrder::Slowest => report.worst_stalls,
        };
        let matching: Vec<StallSnapshot> = source
            .into_iter()
            .filter(|stall| stall.hot_turn.duration_nanos >= min_nanos || stall.step_nanos >= min_nanos)
            .collect();
        let kept = matching.len().min(most);
        let omitted = u32::try_from(matching.len() - kept).unwrap_or(u32::MAX);
        let stalls = matching.into_iter().take(kept).map(|stall| StallEntry::of(stall, detail)).collect();

        Self {
            threshold_millis: report.threshold_nanos / NANOS_PER_MILLIS,
            recorded_turns: report.recorded_turns,
            total_stalls: report.total_stalls,
            frozen_stalls: report.frozen_stalls,
            stalls,
            omitted,
        }
    }
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.recent_stalls_tool_config")]
pub struct RecentStallsToolConfig;

/// The tool `recent_stalls`: answers frozen stall snapshots and grouped causal mail chains recorded by the engine.
#[derive(Debug, Plain)]
#[kind(name = "aether.tools.recent_stalls_tool")]
pub struct RecentStallsTool;

#[actor(parent = Anywhere)]
impl RecentStallsTool {
    fn begin(_: RecentStallsToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        let read = match from_bytes::<ReadRecentStalls>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) {
            Ok(read) => read,
            Err(fault) => {
                return Ok(Called::Refused(text!("the input of `{}`: {fault}", ReadRecentStalls::NAME)));
            }
        };
        let RecentStalls::Read(report) = turn.recent_stalls() else {
            return Ok(Called::Refused(text!("`{}` runs where no engine's stalls are read", ReadRecentStalls::NAME)));
        };
        let order = read.order.unwrap_or(StallOrder::Recent);
        let detail = read.detail.unwrap_or(StallDetail::Summary);
        let most =
            read.most.map_or(DEFAULT_STALLS, |most| usize::try_from(most).unwrap_or(MOST_STALLS).min(MOST_STALLS));
        let min_nanos = u64::from(read.min_millis.unwrap_or(0)).saturating_mul(NANOS_PER_MILLIS);
        let answer = RecentStallsReport::of(report, order, detail, most, min_nanos);

        Ok(Called::output(turn, to_bytes(&answer)?))
    }
}

impl Tool for RecentStallsTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of_spec::<ReadRecentStalls>()]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandLine, FlagsFault};

    #[test]
    fn every_sheet_s_flags_fit_its_input() {
        let sheets = RecentStallsTool::sheets();
        let refused: Vec<(&str, FlagsFault)> = sheets
            .iter()
            .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
            .collect();

        assert!(refused.is_empty(), "{refused:?}");
    }

    #[test]
    fn every_list_sheet_is_bounded() {
        let sheets = RecentStallsTool::sheets();
        let refused: Vec<(&str, crate::ListBoundFault)> = sheets
            .iter()
            .filter_map(|sheet| crate::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
            .collect();

        assert!(refused.is_empty(), "{refused:?}");
    }

    #[test]
    fn the_description_names_the_most_the_engine_keeps() {
        let bounds = text!("({DEFAULT_STALLS} when left out, and never more than {MOST_STALLS})");

        assert!(ReadRecentStalls::DOC.contains(bounds.as_str()), "{}", ReadRecentStalls::DOC);
    }
}
