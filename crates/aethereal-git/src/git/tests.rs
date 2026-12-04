//! The git capability's root, on a desk: `Exited` is accepted only from a `Process` actor (ADR-0058).

use super::*;
use aethereal_data::{Str, text};
use aethereal_process::{ExitStatus, Exits, ProcessesConfig};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrapping, Host, Unbuilt};

desk!(
    /// A desk that runs no external programs: `Git` starts unmade from a relative hooks path, enough to test its mail
    /// guard without launching a child.
    struct Desk(());
);

impl Bootstrap<Desk> for Processes {
    const SECTION: &'static str = "processes";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ProcessesConfig { kill_after_millis: 1000 })?;

        Ok(())
    }
}

#[test]
fn exited_from_a_non_process_sender_is_refused_and_never_stored_in_unclaimed() -> Result<(), Unheard> {
    // Catches an unguarded `Git::exited` accepting `Exited` from any actor and inserting arbitrary sender ids into
    // `unclaimed`, or spoofing the exit of a running program.
    let settings = GitSettings { hooks: text!("relative"), ..GitSettings::default() };
    let program = Desk::program().with_cycle::<()>().root::<Processes>().root_with::<Git>(settings);
    let mut harness = Harness::of(program)?;
    let git = harness.root::<Git>();

    harness.tell(git.protocol::<Exits>(), &Exited { status: ExitStatus::Code(0), stderr: Str::empty() })?;
    harness.settle();

    assert!(harness.state(git)?.unclaimed.is_empty(), "a refused Exited must not enter unclaimed");

    Ok(())
}
