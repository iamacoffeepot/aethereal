//! What the clock's tools take and answer: the pacer's own mail, plain data named by a program that calls them.

use crate::pacer::{Advance, Advanced, PaceSet, SetPace};
use aethereal_tools::ToolSpec;

/// `set_pace`.
impl ToolSpec for SetPace {
    const NAME: &'static str = "set_pace";
    const DOC: &'static str = "Sets how the program's clock moves, held or real. `Held` runs no cycle but those \
        `advance` asks for, and `Real` runs with the chassis's own time again. It answers how it moved before. A \
        clock set running refuses the advances it held. The program must list the pacer.";
    type Input = Self;
    type Output = PaceSet;
}

/// `advance`.
impl ToolSpec for Advance {
    const NAME: &'static str = "advance";
    const DOC: &'static str = "Runs `cycles` cycles of a held clock, one after another. Each Tick carries exactly \
        `delta_nanos` (a sixtieth of a second, 16666666, when left out), and it answers once the last has finished, \
        with the program's elapsed time then. Refused while the clock runs, for no cycles or no time, and for a delta \
        past the most the engine gives one Tick. Hold the clock with set_pace first.";
    type Input = Self;
    type Output = Advanced;
}
