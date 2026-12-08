//! The worker of `engine_stats`, `EngineStatsTool`, which reads the engine's figures as the step began.

use super::logs::spoken_name;
use crate::{BacklogFigure, EngineFigures, GuestFigure, Meter, ProcessMemory, ReadEngineStats};
use crate::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use aethereal_actor::{
    ActorRef, Against, Anywhere, EngineStats, Fault, Figures, LARGEST, Process, ProtocolRef, Turn, actor,
};
use aethereal_data::{Budget, Plain, from_bytes, text, to_bytes};
/// The most bytes reading an input may take. It holds one number.
const INPUT_BYTES: usize = 1024;

impl Meter {
    /// `against` as the agent reads it.
    const fn of(against: Against) -> Self {
        Self { bytes: against.bytes, most: against.most }
    }
}

impl ProcessMemory {
    /// `process` as the agent reads it.
    const fn of(process: Process) -> Self {
        match process {
            Process::Resident { bytes } => Self::Resident { bytes },
            Process::Heap { bytes } => Self::Heap { bytes },
            Process::Unknown => Self::Unknown,
        }
    }
}

impl EngineFigures {
    /// `figures` as the agent reads them, naming at most `most` guests and as many backlogs.
    fn of(figures: Figures, most: usize) -> Self {
        let backlog = Meter::of(figures.backlog());
        let largest_guests = figures.largest_guests.into_iter().take(most).map(|guest| GuestFigure {
            actor: spoken_name(&guest.actor),
            bytes: guest.bytes,
            actors: guest.actors,
        });
        let longest_backlogs = figures.longest_backlogs.into_iter().take(most).map(|longest| BacklogFigure {
            actor: spoken_name(&longest.actor),
            bytes: longest.unsent.bytes,
            most: longest.unsent.most,
        });

        Self {
            process: ProcessMemory::of(figures.process),
            blobs: Meter::of(figures.blobs),
            backlog,
            guest_bytes: figures.guest_bytes,
            largest_guests: largest_guests.collect(),
            longest_backlogs: longest_backlogs.collect(),
        }
    }
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.engine_stats_tool_config")]
pub struct EngineStatsToolConfig;

/// The tool `engine_stats`: answers the engine's memory against its limits, as the step began.
#[derive(Debug, Plain)]
#[kind(name = "aether.tools.engine_stats_tool")]
pub struct EngineStatsTool;

#[actor(parent = Anywhere)]
impl EngineStatsTool {
    fn begin(_: EngineStatsToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        let read = match from_bytes::<ReadEngineStats>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) {
            Ok(read) => read,
            Err(fault) => {
                return Ok(Called::Refused(text!("the input of `{}`: {fault}", ReadEngineStats::NAME)));
            }
        };
        let EngineStats::Read(figures) = turn.engine_stats() else {
            return Ok(Called::Refused(text!("`{}` runs where no engine's figures are read", ReadEngineStats::NAME)));
        };
        let most = read.most.map_or(LARGEST, |most| usize::try_from(most).unwrap_or(usize::MAX));
        let answer = EngineFigures::of(figures, most);

        Ok(Called::output(turn, to_bytes(&answer)?))
    }
}

impl Tool for EngineStatsTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of_spec::<ReadEngineStats>()]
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
        // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from a running
        // engine, and nothing would answer when it is called.
        let sheets = EngineStatsTool::sheets();
        let refused: Vec<(&str, FlagsFault)> = sheets
            .iter()
            .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
            .collect();

        assert!(refused.is_empty(), "{refused:?}");
    }

    #[test]
    fn every_list_sheet_is_bounded() {
        // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
        let sheets = EngineStatsTool::sheets();
        let refused: Vec<(&str, crate::ListBoundFault)> = sheets
            .iter()
            // `engine_stats` already bounds its top-N lists with `most`.
            .filter(|sheet| !&["engine_stats"].contains(&sheet.name.as_str()))
            .filter_map(|sheet| crate::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
            .collect();

        assert!(refused.is_empty(), "{refused:?}");
    }

    #[test]
    fn the_description_names_the_most_the_engine_keeps() {
        // Catches `LARGEST` changed in the engine and not in the description, which is static text.
        let most = text!("({LARGEST} when left out, and never more)");

        assert!(ReadEngineStats::DOC.contains(most.as_str()), "{}", ReadEngineStats::DOC);
    }
}
