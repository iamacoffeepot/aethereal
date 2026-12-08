//! The bundle of reactors the headless chassis's session tests run: `SessionReactor`, which runs the sessions a program
//! drives, and [`Workflow`], the outer workflow a session serves, which moves the workspace's head to the tree each
//! prompt of any session ends with, whoever drove it (ADR-0065, ADR-0069).

#![no_std]

use aethereal_bloomery_journal::{Entry, Head, HeadMoved, Symbol};
use aethereal_bloomery_llm::{SlotName, TurnCompleted};
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::{Event, OnReaction, Reactor, ReactorEnv, ReactorName, dispatch_reaction};
use aethereal_bloomery_tree::Tree;

/// The head the workflow moves: the workspace as the last prompt left it.
pub const WORKSPACE: Head<Tree> = Head::new(Symbol::new("workspace"));

/// The slot each session threads its workspace through.
pub const SLOT: &str = "workspace";

/// On each prompt's end, moves [`WORKSPACE`] to the tree its slot holds.
#[derive(Default)]
pub struct Workflow;

impl Reactor for Workflow {
    const NAME: ReactorName = ReactorName::new("test.session.workflow");
    const DOC: &'static str = "Moves the workspace's head to the tree each prompt ends with.";

    type Subscribes = (Event<TurnCompleted>,);
    type Reads = ();
    type Emits = (Event<HeadMoved>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<TurnCompleted>> for Workflow {
    async fn on(
        &self,
        _: &Entry,
        completed: TurnCompleted,
        env: &mut ReactorEnv<(), (Event<HeadMoved>,)>,
    ) -> Result<(), FaultError> {
        let Ok(slot) = SlotName::parse(SLOT) else {
            return Err(FaultError::new(aethereal_data::text!("`workspace` is no slot's name")));
        };
        let Some(tree) = completed.slots.get(&slot).and_then(|slot| slot.typed::<Tree>()) else {
            return Ok(());
        };

        Ok(env.emit(&WORKSPACE.move_to(tree).into_event())?)
    }
}

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::reactors!(aethereal_bloomery_llm::SessionReactor, Workflow);
