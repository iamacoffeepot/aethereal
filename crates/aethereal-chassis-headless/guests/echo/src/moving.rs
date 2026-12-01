//! Guests a test moves onto new code (ADR-0054): the echo is built a second time with the `echo_v2` cfg set, and a test
//! publishes that build as their kinds' head. Each answers a probe with the version of the code that handled it and
//! what its state holds, so a test sees which code ran a turn and what the move carried. When each was asked whether
//! to move, what it answered, and about which publish, the test reads in the engine's record of its asks.

use crate::{Ping, Pong, Shut};
use aethereal_actor::{Anywhere, Bytes, Fault, Portability, Speaks, Turn, Upgrade, Upgrades, actor, protocol};
#[cfg(echo_v2)]
use aethereal_actor::{Portable, TakeOverError};
use aethereal_data::{Bound, Plain};

/// The version of the code this build is: two when built with the `echo_v2` cfg.
const VERSION: u64 = if cfg!(echo_v2) {
    2
} else {
    1
};

/// What a mover is made from: whether it holds, answering `Later` while it does.
#[derive(Plain)]
#[kind(name = "aether.guest.mover_config")]
pub struct MoverConfig {
    pub holds: bool,
}

/// A probe, which is answered with a report.
#[derive(Plain)]
#[kind(name = "aether.guest.probe")]
pub struct Probe;

/// A blob for a mover to keep a reference to.
#[derive(Bound)]
#[kind(name = "aether.guest.keep")]
pub struct Keep {
    pub blob: Bytes,
}

/// A word to stop holding, on which a mover answers `Now` from then on.
#[derive(Plain)]
#[kind(name = "aether.guest.let_go")]
pub struct LetGo;

/// What a probe is answered with: the version of the code that handled it; how many probes the actor has answered,
/// this one among them, and how many since it last moved, for an actor that counts them; whether its new code found a
/// field absent as it took its state over; and how many bytes the blobs it keeps hold, read through the references it
/// keeps.
#[derive(Plain)]
#[kind(name = "aether.guest.report")]
pub struct Report {
    pub version: u64,
    pub count: u64,
    pub since_move: u64,
    pub first_move: bool,
    pub kept: u64,
}

/// What a mover counts, held inside its state: the probes it has answered.
#[cfg(not(echo_v2))]
#[derive(Plain)]
pub struct Counts {
    probes: u64,
}

/// What a mover counts, held inside its state: the probes it has answered, and, new in this version, those since it
/// moved, which its `take_over` finds absent while the probes are carried.
#[cfg(echo_v2)]
#[derive(Plain, Portability)]
pub struct Counts {
    since_move: u64,
    probes: u64,
}

impl Counts {
    /// None counted.
    #[cfg(not(echo_v2))]
    const fn new() -> Self {
        Self { probes: 0 }
    }

    /// None counted.
    #[cfg(echo_v2)]
    const fn new() -> Self {
        Self { since_move: 0, probes: 0 }
    }

    /// Counts a probe.
    #[cfg(not(echo_v2))]
    const fn probe(&mut self) {
        self.probes += 1;
    }

    /// Counts a probe, and one since the move.
    #[cfg(echo_v2)]
    const fn probe(&mut self) {
        self.probes += 1;
        self.since_move += 1;
    }

    /// The probes answered since the move: none counted, for the first version, which counts none.
    #[cfg(not(echo_v2))]
    const fn since_move(&self) -> u64 {
        0
    }

    /// The probes answered since the move.
    #[cfg(echo_v2)]
    const fn since_move(&self) -> u64 {
        self.since_move
    }
}

/// An actor whose second version changes its state's layout: its fields reordered, one added that the first lacks,
/// which its `take_over` finds absent, and one added inside the counts it holds, whose other fields are carried. It
/// answers `Later` while it holds.
#[cfg(not(echo_v2))]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.mover")]
pub struct Mover {
    counts: Counts,
    holds: bool,
    kept: Vec<Bytes>,
}

/// An actor whose second version changes its state's layout: its fields reordered, one added that the first lacks,
/// which its `take_over` finds absent, and one added inside the counts it holds, whose other fields are carried. It
/// answers `Later` while it holds.
#[cfg(echo_v2)]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.mover")]
pub struct Mover {
    kept: Vec<Bytes>,
    first_move: bool,
    holds: bool,
    #[portable]
    counts: Counts,
}

impl Mover {
    /// A mover that has answered no probe and keeps nothing.
    #[cfg(not(echo_v2))]
    const fn new(holds: bool) -> Self {
        Self { counts: Counts::new(), holds, kept: Vec::new() }
    }

    /// A mover that has answered no probe and keeps nothing.
    #[cfg(echo_v2)]
    const fn new(holds: bool) -> Self {
        Self { kept: Vec::new(), first_move: false, holds, counts: Counts::new() }
    }

    /// Whether its code found its `first_move` field absent as it took its state over: never, for the first version,
    /// which has no such field.
    #[cfg(not(echo_v2))]
    const fn first_move(&self) -> bool {
        false
    }

    /// Whether its code found its `first_move` field absent as it took its state over.
    #[cfg(echo_v2)]
    const fn first_move(&self) -> bool {
        self.first_move
    }
}

#[actor]
impl Mover {
    fn begin(config: MoverConfig) -> Result<Self, Fault> {
        Ok(Self::new(config.holds))
    }

    #[request]
    fn probe(&mut self, _: Probe, turn: &mut Turn<'_, Self>) -> Result<Report, Fault> {
        self.counts.probe();
        let kept = self.kept.iter().map(|blob| u64::try_from(turn.read(blob).len()).unwrap_or(u64::MAX)).sum();
        let (count, since_move) = (self.counts.probes, self.counts.since_move());

        Ok(Report { version: VERSION, count, since_move, first_move: self.first_move(), kept })
    }

    /// Answers a ping with a pong of the same number, told to its sender: mail one version's code sends that may be
    /// handed over once the actor has moved onto the next (ADR-0054, ADR-0058).
    #[tell]
    fn ping(&mut self, ping: Ping, turn: &mut Turn<'_, Self, Speaks<(Pong,)>>) -> Result<(), Fault> {
        turn.to(*turn.from()).send(&Pong { n: ping.n })?;

        Ok(())
    }

    #[tell]
    fn keep(&mut self, keep: Keep) -> Result<(), Fault> {
        self.kept.push(keep.blob);

        Ok(())
    }

    #[tell]
    fn let_go(&mut self, _: LetGo) -> Result<(), Fault> {
        self.holds = false;

        Ok(())
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

impl Upgrades for Mover {
    fn upgrade(&self) -> Upgrade {
        if self.holds {
            Upgrade::Later
        } else {
            Upgrade::Now
        }
    }

    /// Its fields by name, wherever they stand; `first_move`, which the first version lacks, is true when absent, and
    /// so are the probes since the move none.
    #[cfg(echo_v2)]
    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(counts) = old.form.counts? else {
            return Err(TakeOverError::missing("counts"));
        };
        let Some(probes) = counts.form.probes? else {
            return Err(TakeOverError::missing("probes"));
        };
        let counts = Counts { since_move: counts.form.since_move?.unwrap_or(0), probes };
        let first_move = old.form.first_move?.is_none();

        Ok(Self {
            kept: old.form.kept?.unwrap_or_default(),
            first_move,
            holds: old.form.holds?.unwrap_or(false),
            counts,
        })
    }
}

/// An actor whose second version keeps its state's layout, so its state is taken in as it is: it writes no
/// `take_over`, and a move that called one would fail.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.keeper")]
pub struct Keeper {
    count: u64,
}

#[actor]
impl Keeper {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        self.count += 1;

        Ok(Report { version: VERSION, count: self.count, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Keeper {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// An actor whose second version adds a field its `take_over` requires, which the first lacks: its move from the
/// first always fails. It answers `Later` while it holds.
#[cfg(not(echo_v2))]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.stubborn")]
pub struct Stubborn {
    count: u64,
    holds: bool,
}

/// An actor whose second version adds a field its `take_over` requires, which the first lacks: its move from the
/// first always fails. It answers `Later` while it holds.
#[cfg(echo_v2)]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.stubborn")]
pub struct Stubborn {
    count: u64,
    holds: bool,
    answered: u64,
}

impl Stubborn {
    /// One that has answered no probe.
    #[cfg(not(echo_v2))]
    const fn new(holds: bool) -> Self {
        Self { count: 0, holds }
    }

    /// One that has answered no probe.
    #[cfg(echo_v2)]
    const fn new(holds: bool) -> Self {
        Self { count: 0, holds, answered: 0 }
    }

    /// Scores a probe answered.
    #[cfg(not(echo_v2))]
    const fn answer(&mut self) {
        self.count += 1;
    }

    /// Scores a probe answered, and one since it moved.
    #[cfg(echo_v2)]
    const fn answer(&mut self) {
        self.count += 1;
        self.answered += 1;
    }
}

#[actor]
impl Stubborn {
    fn begin(config: MoverConfig) -> Result<Self, Fault> {
        Ok(Self::new(config.holds))
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        self.answer();

        Ok(Report { version: VERSION, count: self.count, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn let_go(&mut self, _: LetGo) -> Result<(), Fault> {
        self.holds = false;

        Ok(())
    }
}

impl Upgrades for Stubborn {
    fn upgrade(&self) -> Upgrade {
        if self.holds {
            Upgrade::Later
        } else {
            Upgrade::Now
        }
    }

    /// Refused: `answered`, which the first version lacks, is required.
    #[cfg(echo_v2)]
    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(answered) = old.form.answered? else {
            return Err(TakeOverError::missing("answered"));
        };

        Ok(Self { count: old.form.count?.unwrap_or(0), holds: old.form.holds?.unwrap_or(false), answered })
    }
}

/// An actor whose second version's `take_over` panics, which traps the instance it runs in: the second version's in
/// the actor's part, and every actor living there with it (ADR-0015). It answers `Later` while it holds.
#[cfg(not(echo_v2))]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.breaker")]
pub struct Breaker {
    count: u64,
    holds: bool,
}

/// An actor whose second version's `take_over` panics, which traps the instance it runs in: the second version's in
/// the actor's part, and every actor living there with it (ADR-0015). It answers `Later` while it holds. Its fields
/// are reordered, so its layout changes and `take_over` is called.
#[cfg(echo_v2)]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.breaker")]
pub struct Breaker {
    holds: bool,
    count: u64,
}

#[actor]
impl Breaker {
    fn begin(config: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0, holds: config.holds })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        self.count += 1;

        Ok(Report { version: VERSION, count: self.count, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn let_go(&mut self, _: LetGo) -> Result<(), Fault> {
        self.holds = false;

        Ok(())
    }
}

impl Upgrades for Breaker {
    fn upgrade(&self) -> Upgrade {
        if self.holds {
            Upgrade::Later
        } else {
            Upgrade::Now
        }
    }

    /// Panics, which traps.
    #[cfg(echo_v2)]
    fn take_over(_: Portable<Self>) -> Result<Self, TakeOverError> {
        panic!("a breaker's second version takes over no state");
    }
}

/// An actor whose second version no longer takes pings: one relied on for pings does not move onto it, and one no
/// proof relies on does (ADR-0054). Its state's layout is the same in both, so a move takes its state in as it is.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.dropper")]
pub struct Dropper {
    count: u64,
}

impl Dropper {
    /// What it answers a probe with, counting the probe: the version of the code that handled it.
    const fn report(&mut self) -> Report {
        self.count += 1;

        Report { version: VERSION, count: self.count, since_move: 0, first_move: false, kept: 0 }
    }
}

#[cfg(not(echo_v2))]
#[actor(key = u64, parent = Anywhere)]
impl Dropper {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(self.report())
    }

    #[tell]
    fn ping(&mut self, _: Ping) -> Result<(), Fault> {
        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor(key = u64, parent = Anywhere)]
impl Dropper {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(self.report())
    }
}

impl Upgrades for Dropper {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// A tally, which a tallier answers with a pong in its first version and with a report in its second.
#[derive(Plain)]
#[kind(name = "aether.guest.tally")]
pub struct Tally;

/// The protocol a tallier's first version is asked tallies through: each answered with a pong.
#[protocol(Tally(answers = Pong))]
pub struct Tallies;

/// A score, which a tallier answers with a pong in its first version and is told in its second.
#[derive(Plain)]
#[kind(name = "aether.guest.score")]
pub struct Score;

/// The protocol a tallier's first version is asked scores through: each answered with a pong.
#[protocol(Score(answers = Pong))]
pub struct Scores;

/// A mark, which a tallier is told in its first version and answers with a pong in its second.
#[derive(Plain)]
#[kind(name = "aether.guest.mark")]
pub struct Mark;

/// An actor whose second version answers what its first did otherwise: a tally with another kind, a score with
/// nothing, and a mark it was told with a pong. Each is relied on as a proof of the first version allows it, which the
/// second keeps or not as a move asks it (ADR-0054). It answers a probe with the version of the code that handled it,
/// and its state's layout is the same in both.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.tallier")]
pub struct Tallier {
    count: u64,
}

impl Tallier {
    /// A pong, counting what it answers.
    const fn pong(&mut self) -> Pong {
        self.count += 1;

        Pong { n: self.count }
    }

    /// A report, counting what it answers: the version of the code that handled it.
    const fn report(&mut self) -> Report {
        self.count += 1;

        Report { version: VERSION, count: self.count, since_move: 0, first_move: false, kept: 0 }
    }
}

#[cfg(not(echo_v2))]
#[actor]
impl Tallier {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(self.report())
    }

    #[request]
    fn tally(&mut self, _: Tally) -> Result<Pong, Fault> {
        Ok(self.pong())
    }

    #[request]
    fn score(&mut self, _: Score) -> Result<Pong, Fault> {
        Ok(self.pong())
    }

    #[tell]
    fn mark(&mut self, _: Mark) -> Result<(), Fault> {
        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor]
impl Tallier {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(self.report())
    }

    #[request]
    fn tally(&mut self, _: Tally) -> Result<Report, Fault> {
        Ok(self.report())
    }

    #[tell]
    fn score(&mut self, _: Score) -> Result<(), Fault> {
        Ok(())
    }

    #[request]
    fn mark(&mut self, _: Mark) -> Result<Pong, Fault> {
        Ok(self.pong())
    }
}

impl Upgrades for Tallier {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
