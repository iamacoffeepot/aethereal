//! Blocking guests (ADR-0072): actors whose turns their host runs apart from the steps, each in an instance of its
//! own. A grinder sums rounds, keeping what it summed from turn to turn, and spins for good when told to, never looking
//! whether it was asked to stop, so only its host can stop it; a hasty grinder spins past the deadline its type sets.
//! A warden is their sync parent, which interrupts what it is told to.
//! A turncoat is sync in the first build and blocking in the second, a move its host refuses (ADR-0054).

use aethereal_actor::{
    ActorRef, Anywhere, Beginning, BlockingTurn, Bytes, Fault, Portability, Turn, Upgrade, Upgrades, actor,
};
use aethereal_data::{Bound, Digest, Plain};
use core::hint;

/// The version of the code this build is: two when built with the `echo_v2` cfg.
const VERSION: u64 = if cfg!(echo_v2) {
    2
} else {
    1
};

/// What a grinder, a hasty grinder, or a turncoat is made from.
#[derive(Plain)]
#[kind(name = "aether.guest.grinder_config")]
pub struct GrinderConfig;

/// Work for a grinder: as many rounds of a sum, stopped early when it is asked to stop.
#[derive(Plain)]
#[kind(name = "aether.guest.grind")]
pub struct Grind {
    pub rounds: u64,
}

/// What a grinder answers work with: the version of the code that ground it, how many grinds it has answered, this one
/// among them, the rounds it has summed in all of them, and whether its turn read that it was asked to stop.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.ground")]
pub struct Ground {
    pub version: u64,
    pub grinds: u64,
    pub rounds: u64,
    pub cancelled: bool,
}

/// A word to spin for good, never looking whether to stop: what only a host that stops the code apart from it ends.
#[derive(Plain)]
#[kind(name = "aether.guest.spin")]
pub struct Spin;

/// What a spin would be answered with, were it ever to end on its own.
#[derive(Plain)]
#[kind(name = "aether.guest.spun")]
pub struct Spun;

/// A blocking actor that grinds, keeping what it ground in its state, in its own instance, from turn to turn.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.grinder")]
pub struct Grinder {
    grinds: u64,
    rounds: u64,
}

#[actor(blocking, parent = Anywhere)]
impl Grinder {
    fn begin(_: GrinderConfig) -> Result<Self, Fault> {
        Ok(Self { grinds: 0, rounds: 0 })
    }

    #[request]
    fn grind(&mut self, grind: Grind, turn: &mut BlockingTurn<'_, Self>) -> Result<Ground, Fault> {
        self.rounds += rounds(grind.rounds, turn);
        self.grinds += 1;

        Ok(Ground { version: VERSION, grinds: self.grinds, rounds: self.rounds, cancelled: turn.is_cancelled() })
    }

    #[request]
    fn spin(&mut self, _: Spin) -> Result<Spun, Fault> {
        spin()
    }
}

/// Asks a warden which grinder it stood up.
#[derive(Plain)]
#[kind(name = "aether.guest.find_grinder")]
pub struct FindGrinder;

/// What a warden answers [`FindGrinder`] with: the grinder it stood up, whether or not it has ended since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.guest.guarded")]
pub struct Guarded {
    pub grinder: ActorRef<Grinder>,
}

/// Tells a warden to interrupt `grinder`, whether or not it is a child of its own.
#[derive(Bound)]
#[kind(name = "aether.guest.halt")]
pub struct Halt {
    pub grinder: ActorRef<Grinder>,
}

/// The fault of a warden whose grinder was refused.
#[derive(Plain)]
#[kind(name = "aether.guest.unguarded")]
pub struct Unguarded;

/// A sync actor that stands up a blocking child of its own code, and interrupts what it is told to (ADR-0072).
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.warden")]
pub struct Warden {
    grinder: ActorRef<Grinder>,
}

#[actor(parent = Anywhere, spawns(Grinder))]
impl Warden {
    fn begin(_: GrinderConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(grinder) = turn.spawn::<Grinder>(&(), GrinderConfig) else {
            return Err(Fault::new(&Unguarded)?);
        };

        Ok(Self { grinder })
    }

    #[request]
    fn find(&mut self, _: FindGrinder) -> Result<Guarded, Fault> {
        Ok(Guarded { grinder: self.grinder })
    }

    #[tell]
    fn halt(&mut self, halt: Halt, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.interrupt(halt.grinder)?;

        Ok(())
    }
}

/// A blocking actor each of whose turns its engine ends fifty milliseconds after it left.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.hasty")]
pub struct Hasty;

#[actor(blocking, deadline_millis = 50, parent = Anywhere)]
impl Hasty {
    fn begin(_: GrinderConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn spin(&mut self, _: Spin) -> Result<Spun, Fault> {
        spin()
    }
}

/// A question to a turncoat, answered with the version of the code that handled it.
#[derive(Plain)]
#[kind(name = "aether.guest.allegiance")]
pub struct Allegiance;

/// What a turncoat answers a probe with.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.version")]
pub struct Version {
    pub version: u64,
}

/// An actor that is sync in the first build and blocking in the second, of the same kind: a move between the two
/// is refused (ADR-0054, ADR-0072).
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.turncoat")]
pub struct Turncoat;

#[cfg(not(echo_v2))]
#[actor(parent = Anywhere)]
impl Turncoat {
    fn begin(_: GrinderConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn which(&mut self, _: Allegiance) -> Result<Version, Fault> {
        Ok(Version { version: VERSION })
    }
}

#[cfg(echo_v2)]
#[actor(blocking, parent = Anywhere)]
impl Turncoat {
    fn begin(_: GrinderConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn which(&mut self, _: Allegiance) -> Result<Version, Fault> {
        Ok(Version { version: VERSION })
    }
}

/// Sums `most` rounds, or as many as come before `turn` reads that it was asked to stop: how many it summed.
fn rounds<Me>(most: u64, turn: &BlockingTurn<'_, Me>) -> u64 {
    let mut round = 0;
    while round < most && !turn.is_cancelled() {
        round = hint::black_box(round + 1);
    }

    round
}

/// Spins for good, never looking whether it was asked to stop.
fn spin() -> ! {
    loop {
        hint::black_box(());
    }
}

/// Each moves onto its kind's head as soon as it is asked.
macro_rules! moves_when_asked {
    ($($actor:ty),+ $(,)?) => {
        $(
            impl Upgrades for $actor {
                fn upgrade(&self) -> Upgrade {
                    Upgrade::Now
                }
            }
        )+
    };
}

/// Fault returned when [`Vault`]'s `turn.put` is refused.
#[derive(Plain)]
#[kind(name = "aether.guest.vault_put_refused")]
pub struct VaultPutRefused;

/// Configuration for [`Vault`], carrying an initial blob stored during `begin`.
#[derive(Bound)]
#[kind(name = "aether.guest.vault_config")]
pub struct VaultConfig {
    pub initial: Bytes,
}

/// Stashes a blob from mail and puts a new blob from a deterministic byte pattern inside [`Vault`].
#[derive(Bound)]
#[kind(name = "aether.guest.vault_stash")]
pub struct VaultStash {
    pub incoming: Bytes,
    pub put_byte: u8,
    pub put_len: u16,
}

/// Reads every blob currently stored in [`Vault`].
#[derive(Plain)]
#[kind(name = "aether.guest.vault_read")]
pub struct VaultRead;

/// Drops every blob stored in [`Vault`].
#[derive(Plain)]
#[kind(name = "aether.guest.vault_clear")]
pub struct VaultClear;

/// Digests of every blob [`Vault`] read out of its stored state, with the running guest version.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.guest.vault_contents")]
pub struct VaultContents {
    pub version: u64,
    pub initial: Option<Digest>,
    pub incoming: Option<Digest>,
    pub put_blob: Option<Digest>,
}

/// A blocking guest actor that retains blobs across turns and across live code upgrades.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.vault")]
pub struct Vault {
    initial: Option<Bytes>,
    incoming: Option<Bytes>,
    put_blob: Option<Bytes>,
}

#[actor(blocking, parent = Anywhere)]
impl Vault {
    fn begin(config: VaultConfig) -> Result<Self, Fault> {
        Ok(Self { initial: Some(config.initial), incoming: None, put_blob: None })
    }

    #[request]
    fn stash(&mut self, msg: VaultStash, turn: &mut BlockingTurn<'_, Self>) -> Result<VaultContents, Fault> {
        let put_blob =
            turn.put(vec![msg.put_byte; usize::from(msg.put_len)]).map_err(|_| Fault::bare::<VaultPutRefused>())?;
        self.incoming = Some(msg.incoming);
        self.put_blob = Some(put_blob);

        Ok(self.snapshot_contents(turn))
    }

    #[request]
    fn read(&mut self, _: VaultRead, turn: &mut BlockingTurn<'_, Self>) -> Result<VaultContents, Fault> {
        Ok(self.snapshot_contents(turn))
    }

    #[request]
    fn clear(&mut self, _: VaultClear) -> Result<VaultContents, Fault> {
        self.initial = None;
        self.incoming = None;
        self.put_blob = None;

        Ok(VaultContents { version: VERSION, initial: None, incoming: None, put_blob: None })
    }
}

impl Vault {
    fn snapshot_contents(&self, turn: &BlockingTurn<'_, Self>) -> VaultContents {
        VaultContents {
            version: VERSION,
            initial: self.initial.as_ref().map(|blob| Digest::of(turn.read(blob))),
            incoming: self.incoming.as_ref().map(|blob| Digest::of(turn.read(blob))),
            put_blob: self.put_blob.as_ref().map(|blob| Digest::of(turn.read(blob))),
        }
    }
}

moves_when_asked!(Grinder, Hasty, Turncoat, Vault, Warden);
