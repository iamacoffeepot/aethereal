//! Bloomery's last root, which tells the journal its host has booted (ADR-0064): once the corkboard has pinned its
//! defaults and the engine's tools have settled, it appends one [`Booted`] for the launch, so a reactor subscribed to
//! `Event<Booted>` answers each start.
//!
//! ```text
//! begin ──> BoardSubscribe to CorkBoard                                    WaitingBoard
//! BoardEvent::Ready ──> ListTools to Tools                                 SyncingTools
//! Sheets ──> Append { Booted { started_millis }, Cause::Seed } to Journal  Appending
//! Appended::Committed ──> nothing more, whatever the board says after      Done
//! ```
//!
//! The board is ready only once `Library` has taken its defaults, so the library is open; the tools answer their list
//! only after every offer asked before, the toolbox's and the board's, so the tools a program's effects list have
//! settled. It appends against the head it expects and, when the journal has moved past it, again at the head the
//! journal says, as the driver does.

use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Level, Turn, actor, path};
use aethereal_data::{
    Boundary, Decode, DecodeError, Encode, EncodeError, Field, Kind, KindName, Plain, Reader, Schema, Shape, Writer,
    to_bytes,
};
use aethereal_library::Library;
use aethereal_mobius_effects::https::HttpsEffects;
use aethereal_mobius_effects::library::LibraryEffects;
use aethereal_mobius_effects::lifecycle::Booted;
use aethereal_mobius_effects::tools::ToolsEffects;
use aethereal_mobius_journal::{Append, Appended, Batch, Cause, Journal, Seq};
use aethereal_mobius_program::Driver;
use aethereal_mobius_reactor::Reactors;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{ListTools, Sheets, Tools};
use aethereal_ui::{BoardEvent, BoardSubscribe, CorkBoard, DefaultPins};
use core::marker::PhantomData;

/// What [`Boot`] begins with: nothing, its board named by its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot_config")]
pub struct BootConfig;

/// Context kept for [`Boot`]'s ask of the engine's tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.listing")]
pub struct Listing;

/// Context kept for [`Boot`]'s append of [`Booted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.appending")]
pub struct Appending;

/// Fault raised when the engine's blob store refuses the batch [`Booted`] is appended in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.unput")]
struct Unput;

/// Where [`Boot`] stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.stage")]
pub enum Stage {
    /// Subscribed to the board, waiting for it to say it is ready.
    WaitingBoard,
    /// Asked the engine's tools for their list, waiting for it.
    SyncingTools,
    /// Appending [`Booted`] of `started_millis`, the wall time when the tools answered, kept so an append made again at
    /// a moved head says the same moment.
    Appending { started_millis: u64 },
    /// Appended, or given up on, saying why: nothing more is done this launch.
    Done,
}

/// Appends one [`Booted`] to the journal each launch, once the board `CorkBoard<D>` has pinned its defaults and the
/// engine's tools have settled: listed after every root it depends on, last of a program's roots.
///
/// A program has one, as `Boot<D>` shares one kind name whatever `D` is.
pub struct Boot<D = ()> {
    stage: Stage,
    board: PhantomData<fn() -> D>,
}

impl<D> Boot<D> {
    /// Where it stands.
    #[must_use]
    pub const fn stage(&self) -> Stage {
        self.stage
    }
}

impl<D> Schema for Boot<D> {
    const SHAPE: Shape = Shape::Struct { name: "Boot", fields: &[Field { name: "stage", shape: Stage::SHAPE }] };
}

/// Named as one, whatever its board's defaults.
impl<D> Kind for Boot<D> {
    const NAME: KindName = KindName::new("bloomery.boot");
}

impl<D, B: Boundary> Encode<B> for Boot<D>
where
    Stage: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.stage.encode(out)
    }
}

impl<D, B: Boundary> Decode<B> for Boot<D>
where
    Stage: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self { stage: Stage::decode(input)?, board: PhantomData })
    }
}

/// It stands up on every host that lists the board and Mobius's roots before it.
impl<H: Host, D: DefaultPins> Bootstrap<H> for Boot<D> {
    const SECTION: &'static str = "boot";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), BootConfig)?;

        Ok(())
    }
}

#[actor(depends(
    Journal,
    Tools,
    CorkBoard<D>,
    Driver,
    Reactors,
    Library,
    HttpsEffects,
    ToolsEffects,
    LibraryEffects
))]
impl<D: DefaultPins> Boot<D> {
    /// Asks the board to say where it stands.
    fn begin(_: BootConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<CorkBoard<D>>(())).send(&BoardSubscribe)?;

        Ok(Self { stage: Stage::WaitingBoard, board: PhantomData })
    }

    /// The board's word: once it is ready, the engine's tools are asked for their list. Anything else it says, and
    /// anything at all after, is not this root's to act on.
    #[tell]
    fn board_event(
        &mut self,
        event: BoardEvent,
        turn: &mut Turn<'_, Self, ActorRef<CorkBoard<D>>>,
    ) -> Result<(), Fault> {
        let is_ready = matches!(event, BoardEvent::Ready { .. });
        let is_waiting = self.stage == Stage::WaitingBoard;
        if !(is_ready && is_waiting) {
            return Ok(());
        }
        turn.to(path::<Tools>(())).ask(&ListTools, &Listing)?;
        self.stage = Stage::SyncingTools;

        Ok(())
    }

    /// The tools' list, answered after every offer asked before it: [`Booted`] is appended.
    #[answer]
    fn listed(
        &mut self,
        (answered, Listing): (Answered<Sheets>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.stage != Stage::SyncingTools {
            return Ok(());
        }
        let Answered::Yes(Sheets { .. }) = answered else {
            turn.log(Level::Error, format_args!("booted was not appended: the tools did not list: {answered:?}"));
            self.stage = Stage::Done;
            return Ok(());
        };
        let started_millis = turn.wall_time().millis();
        self.append(started_millis, Seq::ZERO, turn)
    }

    /// What became of the append: done once committed, again at the journal's head when it has moved, and given up on,
    /// saying why, when refused or unanswered.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Appending { started_millis } = self.stage else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Appended::Committed { first, .. }) => {
                turn.log(Level::Info, format_args!("booted appended seq={first:?}"));
                self.stage = Stage::Done;
            }
            Answered::Yes(Appended::HeadMoved { actual }) => self.append(started_millis, actual, turn)?,
            refused => {
                turn.log(Level::Error, format_args!("booted was not appended: {refused:?}"));
                self.stage = Stage::Done;
            }
        }

        Ok(())
    }
}

impl<D: DefaultPins> Boot<D> {
    /// Asks the journal to append [`Booted`] of `started_millis` at `expect_head`.
    fn append(&mut self, started_millis: u64, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut batch = Batch::new();
        batch.event(&Booted { started_millis }, Cause::Seed)?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return Err(Fault::new(&Unput)?);
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending)?;
        self.stage = Stage::Appending { started_millis };

        Ok(())
    }
}
