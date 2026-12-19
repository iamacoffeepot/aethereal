//! The worker of `recent_stalls`, `RecentStallsTool`, which reads frozen stall snapshots as the step began.

use super::logs::spoken_name;
use crate::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use crate::{ReadRecentStalls, RecentStallsReport, StallEntry, StallTurnEntry};
use aethereal_actor::{
    ActorRef, Anywhere, Fault, MOST_STALLS, ProtocolRef, RecentStalls, StallReport, StallSnapshot, StallTurn, Turn,
    actor,
};
use aethereal_data::{Budget, Plain, from_bytes, text, to_bytes};

/// The most bytes reading an input may take. It holds two optional numbers.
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
            actor_kind: turn.actor_kind,
            from: spoken_name(&turn.from),
            mail_kind: turn.mail_kind,
            payload_bytes: turn.payload_bytes,
            duration_nanos: turn.duration_nanos,
            sent_count: turn.sent_count,
            fused: turn.fused,
            root_sender: spoken_name(&turn.root_sender),
            root_count: turn.root_count,
        }
    }
}

impl StallEntry {
    /// `snapshot` as the agent reads it.
    fn of(snapshot: StallSnapshot) -> Self {
        Self {
            step: snapshot.step,
            time_millis: snapshot.time_nanos / NANOS_PER_MILLIS,
            step_millis: snapshot.step_nanos / NANOS_PER_MILLIS,
            step_nanos: snapshot.step_nanos,
            hot_turn: StallTurnEntry::of(snapshot.hot_turn),
            causal_chain: snapshot.causal_chain.into_iter().map(StallTurnEntry::of).collect(),
            chain_omitted: snapshot.chain_omitted,
            other_hot_turns: snapshot.other_hot_turns.into_iter().map(StallTurnEntry::of).collect(),
            background_turns: snapshot.background_turns,
            background_nanos: snapshot.background_nanos,
        }
    }
}

impl RecentStallsReport {
    /// `report` as the agent reads it, filtered by `min_nanos` and bounded to at most `most` entries.
    fn of(report: StallReport, most: usize, min_nanos: u64) -> Self {
        let matching: Vec<StallSnapshot> = report
            .stalls
            .into_iter()
            .filter(|stall| stall.hot_turn.duration_nanos >= min_nanos || stall.step_nanos >= min_nanos)
            .collect();
        let kept = matching.len().min(most);
        let omitted = u32::try_from(matching.len() - kept).unwrap_or(u32::MAX);
        let stalls = matching.into_iter().take(kept).map(StallEntry::of).collect();

        Self {
            threshold_millis: report.threshold_nanos / NANOS_PER_MILLIS,
            recorded_turns: report.recorded_turns,
            total_stalls: report.total_stalls,
            stalls,
            omitted,
        }
    }
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.recent_stalls_tool_config")]
pub struct RecentStallsToolConfig;

/// The tool `recent_stalls`: answers frozen stall snapshots and causal mail chains recorded by the engine.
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
        let most = read.most.map_or(MOST_STALLS, |most| usize::try_from(most).unwrap_or(usize::MAX));
        let min_nanos = u64::from(read.min_millis.unwrap_or(0)).saturating_mul(NANOS_PER_MILLIS);
        let answer = RecentStallsReport::of(report, most, min_nanos);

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
        let most = text!("({MOST_STALLS} when left out, and never more)");

        assert!(ReadRecentStalls::DOC.contains(most.as_str()), "{}", ReadRecentStalls::DOC);
    }
}
