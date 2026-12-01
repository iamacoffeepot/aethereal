//! Guests a test moves onto new code (ADR-0054): the echo is built a second time with the `echo_v2` cfg set, and a test
//! publishes that build as their kinds' head. Each answers a probe with the version of the code that handled it and
//! what its state holds, so a test sees which code ran a turn and what the move carried. When each was asked whether
//! to move, what it answered, and about which publish, the test reads in the engine's record of its asks.

use crate::{Lamp, Ping, Pong, RelyingOn, Shut};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Bytes, Fault, Given, Handle, Portability, ProtocolRef, Speaks, Turn, Upgrade,
    Upgrades, actor, path, protocol,
};
#[cfg(not(echo_v2))]
use aethereal_actor::{Ended, Tick};
#[cfg(echo_v2)]
use aethereal_actor::{Portable, TakeOverError};
use aethereal_data::{ActorPath, Bound, Plain};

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

/// A word to hold again, on which a mover answers `Later` from then on.
#[derive(Plain)]
#[kind(name = "aether.guest.hold")]
pub struct Hold;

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
    fn hold(&mut self, _: Hold) -> Result<(), Fault> {
        self.holds = true;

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

/// An actor whose second version no longer takes pings, and answers a tally with a report where its first answered a
/// pong: one relied on for pings does not move onto it, and one no proof relies on does (ADR-0054). Its state's layout
/// is the same in both, so a move takes its state in as it is. It counts each probe it answers and each ping its first
/// version takes.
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
        self.count += 1;

        Ok(())
    }

    /// A pong of the version of the code that answered.
    #[request]
    fn tally(&mut self, _: Tally) -> Result<Pong, Fault> {
        Ok(Pong { n: VERSION })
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

    /// A report, where its first version answered a pong: another kind, which an asker of the first does not read.
    #[request]
    fn tally(&mut self, _: Tally) -> Result<Report, Fault> {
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

/// A word to an asker to ask the keeper a probe.
#[derive(Plain)]
#[kind(name = "aether.guest.ask_keeper")]
pub struct AskKeeper;

/// What an asker keeps while the probe it asked the keeper is out: how many answers it had taken when it asked.
#[derive(Plain)]
#[kind(name = "aether.guest.probing")]
pub struct Probing {
    pub taken: u64,
}

/// What a reframer's second version keeps while a probe it asked is out, where its first kept a [`Probing`]: another
/// kind of context, of another layout.
#[derive(Plain)]
#[kind(name = "aether.guest.probing_since")]
pub struct ProbingSince {
    pub taken: u64,
    pub version: u64,
}

/// An actor that asks the keeper a probe when told to, and counts each answer to its asks its code takes: it answers a
/// probe of its own with the version of the code that handled it and that count. Its second version takes the
/// keeper's report as its first does, with the same kind of context, so a move does not wait for an answer still to
/// come (ADR-0054).
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.asker")]
pub struct Asker {
    taken: u64,
}

#[actor(depends(Keeper))]
impl Asker {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn ask_keeper(&mut self, _: AskKeeper, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Keeper>(())).ask(&Probe, &Probing { taken: self.taken })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, _: (Answered<Report>, Probing)) -> Result<(), Fault> {
        self.taken += 1;

        Ok(())
    }
}

impl Upgrades for Asker {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// An asker whose second version has no handler for the keeper's report, so a move waits for an answer still to come,
/// which its first version takes (ADR-0054). Its state's layout is the same in both.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.unasker")]
pub struct Unasker {
    taken: u64,
}

#[cfg(not(echo_v2))]
#[actor(depends(Keeper))]
impl Unasker {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn ask_keeper(&mut self, _: AskKeeper, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Keeper>(())).ask(&Probe, &Probing { taken: self.taken })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, _: (Answered<Report>, Probing)) -> Result<(), Fault> {
        self.taken += 1;

        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor]
impl Unasker {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Unasker {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// An asker whose second version takes the keeper's report with another kind of context, a [`ProbingSince`], so a move
/// waits for an answer still to come, whose context its first version kept as a [`Probing`] (ADR-0054). Its state's
/// layout is the same in both.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.reframer")]
pub struct Reframer {
    taken: u64,
}

#[cfg(not(echo_v2))]
#[actor(depends(Keeper))]
impl Reframer {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn ask_keeper(&mut self, _: AskKeeper, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Keeper>(())).ask(&Probe, &Probing { taken: self.taken })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, _: (Answered<Report>, Probing)) -> Result<(), Fault> {
        self.taken += 1;

        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor(depends(Keeper))]
impl Reframer {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn ask_keeper(&mut self, _: AskKeeper, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Keeper>(())).ask(&Probe, &ProbingSince { taken: self.taken, version: VERSION })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, _: (Answered<Report>, ProbingSince)) -> Result<(), Fault> {
        self.taken += 1;

        Ok(())
    }
}

impl Upgrades for Reframer {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// A probe through a reference proven for it alone, answered with a report.
#[protocol(Probe(answers = Report))]
pub struct Probes;

/// An actor that holds a reference to the actor at its config's path, proven for pings as it begins. Its second
/// version's layout changes, so its `take_over` runs, and keeps the reference: moved with a dropper, whose second
/// version takes no pings, the reference would no longer prove what it says, and its group is parked (ADR-0054).
#[cfg(not(echo_v2))]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.pinner")]
pub struct Pinner {
    pings: ProtocolRef<(Ping,)>,
}

/// An actor that holds a reference to the actor at its config's path, proven for pings as it begins. Its second
/// version's layout changes, so its `take_over` runs, and keeps the reference: moved with a dropper, whose second
/// version takes no pings, the reference would no longer prove what it says, and its group is parked (ADR-0054).
#[cfg(echo_v2)]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.pinner")]
pub struct Pinner {
    pings: ProtocolRef<(Ping,)>,
    moved: bool,
}

impl Pinner {
    /// One that holds `pings`.
    #[cfg(not(echo_v2))]
    const fn new(pings: ProtocolRef<(Ping,)>) -> Self {
        Self { pings }
    }

    /// One that holds `pings`, and has not moved.
    #[cfg(echo_v2)]
    const fn new(pings: ProtocolRef<(Ping,)>) -> Self {
        Self { pings, moved: false }
    }
}

#[actor]
impl Pinner {
    fn begin(relying: RelyingOn, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let pings = turn.resolve(&relying.at).and_then(|found| turn.cast(found));
        let Some(pings) = pings else {
            return Err(Fault::new(&Shut)?);
        };

        Ok(Self::new(pings))
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: 0, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Pinner {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    /// The reference it held, kept.
    #[cfg(echo_v2)]
    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(pings) = old.form.pings? else {
            return Err(TakeOverError::missing("pings"));
        };

        Ok(Self { pings, moved: true })
    }
}

/// The protocol a tallier's second version is told marks through, each answered with a pong, as its first, which is
/// told them, does not answer them.
#[protocol(Mark(answers = Pong))]
pub struct Marks;

/// An actor that holds a reference to the actor at its config's path, a tallier, proven for marks as it begins: told,
/// in its first version, and answered with a pong, in its second, whose `take_over` keeps it. The tallier's second
/// version answers marks with a pong, and its first does not, so the reference holds only of the tallier's code once the
/// group has moved (ADR-0054).
#[cfg(not(echo_v2))]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.marker")]
pub struct Marker {
    marks: ProtocolRef<(Mark,)>,
}

/// An actor that holds a reference to the actor at its config's path, a tallier, proven for marks as it begins: told,
/// in its first version, and answered with a pong, in its second, whose `take_over` keeps it. The tallier's second
/// version answers marks with a pong, and its first does not, so the reference holds only of the tallier's code once the
/// group has moved (ADR-0054).
#[cfg(echo_v2)]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.marker")]
pub struct Marker {
    marks: ProtocolRef<Marks>,
}

#[actor]
impl Marker {
    fn begin(relying: RelyingOn, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let marks = turn.resolve(&relying.at).and_then(|found| turn.cast(found));
        let Some(marks) = marks else {
            return Err(Fault::new(&Shut)?);
        };

        Ok(Self { marks })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: 0, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Marker {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    /// The reference it held, read as one proven for what the tallier's second version answers.
    #[cfg(echo_v2)]
    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(marks) = old.form.marks? else {
            return Err(TakeOverError::missing("marks"));
        };

        Ok(Self { marks })
    }
}

/// What a scout keeps while the probe it asked the keeper is out: a reference to the actor at its path, proven for
/// pings.
#[derive(Bound)]
#[kind(name = "aether.guest.scouting")]
pub struct Scouting {
    pings: ProtocolRef<(Ping,)>,
}

/// An actor that, told to ask the keeper a probe, proves the actor at its config's path for pings and keeps the
/// reference in the ask's context, not in its state: what it holds while the answer is out (ADR-0054). Its two versions
/// are the same.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.scout")]
pub struct Scout {
    at: ActorPath,
    taken: u64,
}

#[actor(depends(Keeper))]
impl Scout {
    fn begin(relying: RelyingOn) -> Result<Self, Fault> {
        Ok(Self { at: relying.at, taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn ask_keeper(&mut self, _: AskKeeper, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let pings = turn.resolve(&self.at).and_then(|found| turn.cast(found));
        let Some(pings) = pings else {
            return Err(Fault::new(&Shut)?);
        };
        turn.to(path::<Keeper>(())).ask(&Probe, &Scouting { pings })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, _: (Answered<Report>, Scouting)) -> Result<(), Fault> {
        self.taken += 1;

        Ok(())
    }
}

impl Upgrades for Scout {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// What a lantern is made from: the lamps it keeps.
#[derive(Bound)]
#[kind(name = "aether.guest.lanterns")]
pub struct Lanterns {
    pub lamps: Vec<Given<Lamp>>,
}

/// What a lantern keeps while the probe it asked the keeper is out: one of its lamps.
#[derive(Bound)]
#[kind(name = "aether.guest.lit")]
pub struct Lit {
    lamp: Handle<Lamp>,
}

/// An actor that keeps the lamps its config hands it, and, told to ask the keeper a probe, keeps one of them in the
/// ask's context until the answer comes: its second version's `take_over` drops the lamps its state held, and keeps
/// what the answer hands back, so a move leaves it the lamp of the ask alone (ADR-0010, ADR-0054).
#[cfg(not(echo_v2))]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.lantern")]
pub struct Lantern {
    lamps: Vec<Handle<Lamp>>,
}

/// An actor that keeps the lamps its config hands it, and, told to ask the keeper a probe, keeps one of them in the
/// ask's context until the answer comes: its second version's `take_over` drops the lamps its state held, and keeps
/// what the answer hands back, so a move leaves it the lamp of the ask alone (ADR-0010, ADR-0054).
#[cfg(echo_v2)]
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.lantern")]
pub struct Lantern {
    lit: Vec<Handle<Lamp>>,
    moved: bool,
}

impl Lantern {
    /// One that keeps `lamps`.
    #[cfg(not(echo_v2))]
    const fn new(lamps: Vec<Handle<Lamp>>) -> Self {
        Self { lamps }
    }

    /// One that keeps `lamps`, and has not moved.
    #[cfg(echo_v2)]
    const fn new(lamps: Vec<Handle<Lamp>>) -> Self {
        Self { lit: lamps, moved: false }
    }

    /// The lamps it keeps.
    #[cfg(not(echo_v2))]
    const fn lamps(&mut self) -> &mut Vec<Handle<Lamp>> {
        &mut self.lamps
    }

    /// The lamps it keeps.
    #[cfg(echo_v2)]
    const fn lamps(&mut self) -> &mut Vec<Handle<Lamp>> {
        &mut self.lit
    }
}

#[actor(depends(Keeper))]
impl Lantern {
    fn begin(lanterns: Lanterns, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let lamps = lanterns.lamps.into_iter().map(|lamp| turn.take(lamp)).collect::<Result<_, _>>()?;

        Ok(Self::new(lamps))
    }

    #[tell]
    fn ask_keeper(&mut self, _: AskKeeper, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(lamp) = self.lamps().pop() else {
            return Ok(());
        };
        turn.to(path::<Keeper>(())).ask(&Probe, &Lit { lamp })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, (_, lit): (Answered<Report>, Lit)) -> Result<(), Fault> {
        self.lamps().push(lit.lamp);

        Ok(())
    }
}

impl Upgrades for Lantern {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    /// The lamps its state held, dropped.
    #[cfg(echo_v2)]
    fn take_over(_: Portable<Self>) -> Result<Self, TakeOverError> {
        Ok(Self { lit: Vec::new(), moved: true })
    }
}

/// A word to a rallier to stand up its rallied and ping it.
#[derive(Plain)]
#[kind(name = "aether.guest.rally")]
pub struct Rally;

/// An actor whose first version, told to rally, stands up a rallied beneath it and pings it, and pings back whoever
/// pings it, so it and its rallied keep sending each other pings, one a step, which their second versions take no more:
/// a group that waits for them to stop waits for ever (ADR-0054). It answers a probe with the version of the code that
/// handled it and how many pings it has taken, and its state's layout is the same in both.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.rallier")]
pub struct Rallier {
    count: u64,
}

#[cfg(not(echo_v2))]
#[actor(spawns(Rallied))]
impl Rallier {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.count, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn rally(&mut self, _: Rally, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let rallied: aethereal_actor::ActorRef<Rallied> =
            turn.spawn(&0, MoverConfig { holds: false }).map_err(|why| crate::unhatched(&why))?;
        turn.to(rallied).send(&Ping { n: 0 })?;

        Ok(())
    }

    #[tell]
    fn ping(&mut self, ping: Ping, turn: &mut Turn<'_, Self, Speaks<(Ping,)>>) -> Result<(), Fault> {
        self.count += 1;
        turn.to(*turn.from()).send(&ping)?;

        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor]
impl Rallier {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { count: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.count, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Rallier {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// What a rallier stands up beneath it: its first version pings back whoever pings it, and its second takes no pings.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.rallied")]
pub struct Rallied;

#[cfg(not(echo_v2))]
#[actor(key = u64, parent = Anywhere)]
impl Rallied {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn ping(&mut self, ping: Ping, turn: &mut Turn<'_, Self, Speaks<(Ping,)>>) -> Result<(), Fault> {
        turn.to(*turn.from()).send(&ping)?;

        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor(key = u64, parent = Anywhere)]
impl Rallied {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self)
    }
}

impl Upgrades for Rallied {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// An asker that asks the keeper a probe when told to, and again each time its first version takes the answer, so a
/// guest of its group always waits on another for an answer its second version has no handler for: a group that waits
/// for it to stop waits for ever (ADR-0054). Its state's layout is the same in both.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.nagger")]
pub struct Nagger {
    taken: u64,
}

#[cfg(not(echo_v2))]
#[actor(depends(Keeper))]
impl Nagger {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn ask_keeper(&mut self, _: AskKeeper, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Keeper>(())).ask(&Probe, &Probing { taken: self.taken })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, _: (Answered<Report>, Probing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.taken += 1;
        turn.to(path::<Keeper>(())).ask(&Probe, &Probing { taken: self.taken })?;

        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor]
impl Nagger {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { taken: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.taken, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Nagger {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// A word to an onlooker to watch the actor at `at`.
#[derive(Plain)]
#[kind(name = "aether.guest.look")]
pub struct Look {
    pub at: ActorPath,
}

/// An actor whose first version watches what it is told to and counts each ending it is shown, and whose second has no
/// handler for endings: one that still watches does not move onto it, and one whose watched actor's ending is on its
/// way to it moves once its first version has taken it (ADR-0054). It answers a probe with the version of the code that
/// handled it and the endings it was shown, and its state's layout is the same in both.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.onlooker")]
pub struct Onlooker {
    seen: u64,
}

#[cfg(not(echo_v2))]
#[actor]
impl Onlooker {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { seen: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.seen, since_move: 0, first_move: false, kept: 0 })
    }

    #[tell]
    fn look(&mut self, look: Look, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(found) = turn.resolve(&look.at) {
            turn.watch(found);
        }

        Ok(())
    }

    #[ended]
    fn ended(&mut self, _: Ended) -> Result<(), Fault> {
        self.seen += 1;

        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor]
impl Onlooker {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { seen: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.seen, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Onlooker {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// An actor whose first version subscribes to `Tick` as it begins and counts each tick it takes, and whose second has
/// no handler for the stage: one still subscribed does not move onto it (ADR-0020, ADR-0054). It answers a probe with
/// the version of the code that handled it and the ticks it took, and its state's layout is the same in both. An engine
/// whose cycle runs no `Tick` does not make it.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.tocker")]
pub struct Tocker {
    ticks: u64,
}

#[cfg(not(echo_v2))]
#[actor]
impl Tocker {
    fn begin(_: MoverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Tick>();

        Ok(Self { ticks: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.ticks, since_move: 0, first_move: false, kept: 0 })
    }

    #[on]
    fn tick(&mut self, _: Tick) -> Result<(), Fault> {
        self.ticks += 1;

        Ok(())
    }
}

#[cfg(echo_v2)]
#[actor]
impl Tocker {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { ticks: 0 })
    }

    #[request]
    fn probe(&mut self, _: Probe) -> Result<Report, Fault> {
        Ok(Report { version: VERSION, count: self.ticks, since_move: 0, first_move: false, kept: 0 })
    }
}

impl Upgrades for Tocker {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
