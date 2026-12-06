//! `Link` bootstrapped and begun on a desk of the tests' own, over a TCP capability whose host serves no dialer: so a
//! dial `Link` makes is answered as unavailable, and ends its program as a lost hub does (ADR-0036, ADR-0038).

use super::{Line, Link, LinkSettings, Set};
use crate::Token;
use aethereal_actor::Services;
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{
    Bootstrap, Bootstrapping, EngineSettings, Halted, Host, Inline, Lifecycle, ProgramError, Unbuilt,
};
use aethereal_tcp::{Tcp, TcpSettings};
use aethereal_tools::Tools;
use std::sync::Arc;

desk!(
    /// A desk that keeps nothing, and serves its jobs no dialer.
    struct Bench(());
);

/// The TCP capability on the desk: its root alone, its host serving no dialer, so each dial is unavailable.
impl Bootstrap<Bench> for Tcp {
    const SECTION: &'static str = "tcp";
    type Settings = TcpSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: TcpSettings, (): (), cx: &mut Bootstrapping<'_, Bench, Self>) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|why| Unbuilt::Failed(Box::new(why)))?;
        cx.begin(&(), config)?;

        Ok(())
    }
}

/// The most bytes of a frame, each way: within the engine's `read_limit`, so `Link` stands up.
const MOST_BYTES: u32 = 64 * 1024;

/// The token a hub minted, as the tests' engines bring it.
const TOKEN: Token = Token([0xA5; 16]);

/// An engine with the TCP capability, its tools, and a link of `settings`, its frame limit the tests', built: its jobs
/// run inline, with no services, as it begins.
fn linked(settings: LinkSettings) -> Result<Harness<Bench>, Unheard> {
    let link = LinkSettings { most_bytes: MOST_BYTES, ..settings };
    let engine = EngineSettings { read_limit: MOST_BYTES, ..EngineSettings::default() };
    let program = Bench::program().with_engine(engine).root::<Tcp>().root::<Tools>().root_with::<Link>(link);
    let built = program.build().map_err(|error: ProgramError| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));

    Ok(harness)
}

/// Where the engine's program stands.
fn lifecycle(harness: &mut Harness<Bench>) -> Lifecycle {
    Steps::engine(harness.host()).lifecycle()
}

/// Why the program of `settings` did not start, or a panic when it did.
fn refused(settings: LinkSettings) -> String {
    let Err(Unheard::Program(why)) = linked(settings) else {
        panic!("the program does not start");
    };

    why
}

#[test]
fn a_link_not_optional_with_no_token_fails_as_it_begins_naming_the_setting() {
    // Catches the optional mode leaking into the default: an engine of the hub's started with no token, which would
    // run on linked to nothing instead of failing as ADR-0040 says.
    let why = refused(LinkSettings::default());

    assert!(why.contains("--link.hub-token"), "{why}");
}

#[test]
fn an_optional_link_with_a_token_of_the_wrong_length_fails_as_it_begins() {
    // Catches an optional link that takes any token it cannot read as none and runs unlinked: a person who meant to
    // link the application would be left with no hub and no word of why.
    let token = Vec::from(&TOKEN.0[..15]);

    let why = refused(LinkSettings { optional: true, token, ..LinkSettings::default() });

    assert!(why.contains("--link.hub-token") && why.contains("15 bytes"), "{why}");
}

#[test]
fn an_optional_link_with_no_token_dials_nothing_and_runs_until_its_program_stops() -> Result<(), Unheard> {
    // Catches an optional link that dials with no token anyway, which the desk answers unavailable, ending the
    // program; one that subscribes to the engine's tools to write to no hub; and one that ends its program at all.
    let mut harness = linked(LinkSettings { optional: true, ..LinkSettings::default() })?;
    let link = harness.root::<Link>();

    harness.settle();

    assert_eq!(lifecycle(&mut harness), Lifecycle::Running, "the program runs on with no hub");
    let state = harness.state(link)?;
    assert!(matches!(state.line, Line::Dormant), "{:?}", state.line);
    assert!(matches!(state.set, Set::Unheard), "the link subscribed to the engine's tools");

    Ok(())
}

#[test]
fn an_optional_link_with_a_token_dials_and_ends_with_its_hub_as_any_link_does() -> Result<(), Unheard> {
    // Catches an optional link given a token that does not dial, does not subscribe to the engine's tools, or outlives
    // its hub: a spawned standalone application must link and end as every engine does (ADR-0038).
    for optional in [false, true] {
        let mut harness = linked(LinkSettings { optional, token: Vec::from(TOKEN.0), ..LinkSettings::default() })?;
        let link = harness.root::<Link>();
        let state = harness.state(link)?;
        assert!(matches!(state.line, Line::Dialing { .. }), "optional={optional}: {:?}", state.line);

        harness.settle();

        assert_eq!(lifecycle(&mut harness), Lifecycle::Stopped(Halted::Quit), "optional={optional}");
        let state = harness.state(link)?;
        assert!(matches!(state.line, Line::Ended), "optional={optional}: {:?}", state.line);
        assert!(matches!(state.set, Set::Heard(_)), "optional={optional}: the link heard the engine's tools");
    }

    Ok(())
}
