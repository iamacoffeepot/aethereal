//! How the controls' tests drive a screen on a harness: one action at a time, each of which must land.

use aethereal_actor::{ActorRef, Answered};
use aethereal_substrate::harness::{Askable, Benched, Harness, Steps, Unheard};
use aethereal_ui::{
    InspectScreen, SandboxAction, SandboxInput, SandboxInputApplied, Screen, ScreenDriver, ScreenInspected,
    assert_lands,
};
use core::time::Duration;

/// A test's actor that keeps a screen.
pub trait Screened: Sized + 'static {
    /// The screen it keeps.
    fn screen(&self) -> &Screen;
}

/// A screen actor driven through mail, whose frames that follow each action are run.
pub struct Driver<'a, H, A> {
    pub harness: &'a mut Harness<H>,
    pub actor: ActorRef<A>,
}

impl<H, A> ScreenDriver for Driver<'_, H, A>
where
    H: Benched,
    A: Screened,
    ActorRef<A>: Askable<SandboxInput, Answer = SandboxInputApplied>,
{
    fn screen(&mut self) -> &Screen {
        self.harness.state(self.actor).expect("the screen is up").screen()
    }

    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied {
        let asked = self.harness.ask(self.actor, &SandboxInput { action }).expect("the screen takes input");
        let Answered::Yes(applied) = self.harness.answer(asked).expect("the screen answers input") else {
            panic!("the screen answered no input");
        };
        run_frames(self.harness, 3);

        applied
    }
}

/// Does `action` to `actor`'s screen and runs the frames that lay out what it changed.
///
/// # Panics
///
/// Panics when the action did not land ([`assert_lands`]).
#[track_caller]
pub fn send_action<H, A>(harness: &mut Harness<H>, actor: ActorRef<A>, action: SandboxAction)
where
    H: Benched,
    A: Screened,
    ActorRef<A>: Askable<SandboxInput, Answer = SandboxInputApplied>,
{
    assert_lands(&mut Driver { harness, actor }, action);
}

/// What `actor`'s screen reports of itself as last laid out, asked for by mail.
pub fn inspect<H, A>(harness: &mut Harness<H>, actor: ActorRef<A>) -> Result<ScreenInspected, Unheard>
where
    H: Steps,
    ActorRef<A>: Askable<InspectScreen, Answer = ScreenInspected>,
{
    let asked = harness.ask(actor, &InspectScreen::default())?;
    let Answered::Yes(report) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("InspectScreen unanswered")));
    };

    Ok(report)
}

/// Settles what was sent, then runs `frames` cycles of 16 milliseconds.
pub fn run_frames<H: Benched>(harness: &mut Harness<H>, frames: usize) {
    harness.settle();
    for _ in 0..frames {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}
