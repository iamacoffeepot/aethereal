//! Tests of the wasmtime guest runtime, split by concept.

mod claims;
mod jobs;
mod mail;
mod spawns;
mod text;

use super::*;
use crate::Monotonic;
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Fault, Forged, Given, Handle, Links, Origin, ProtocolRef, Publisher, Seated,
    Services, Trapped, Turn, Unanswered,
};
use aethereal_actor::{Anywhere, Level, Tick, Time, WallTime};
use aethereal_actor::{JobId, JobType, actor, protocol};
use aethereal_data::{ActorId, ActorPath, Kind, KindName, PathSegment, Plain, Schema, SchemaNodes};
use aethereal_guest_echo as echo;
use aethereal_substrate::harness::{Harness, Jobbed, Unheard};
use aethereal_substrate::{CodeRefused, Engine, Inline, Jobs, Setup, Taken};
use jobs::{Asks, Grow, Tallies};
use mail::{Breeder, Pings, Volleyer, Which};
use spawns::{Asker, Doom, Ledger, kept, settle, sorted};
use std::num::NonZeroUsize;
use std::sync::Mutex;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// `engine`, running guests with wasmtime, and the echo guest put into it as code.
fn with_echo(setup: Setup<()>) -> (Engine, Bytes) {
    with_echo_on(setup, Arc::new(Runtime::default()))
}

/// `engine`, running guests with `runtime`, and the echo guest put into it as code.
fn with_echo_on(setup: Setup<()>, runtime: Arc<Runtime>) -> (Engine, Bytes) {
    let mut engine = setup.with_guests(runtime).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };

    (engine, code)
}

/// The state of the live native actor `id` stands for, which is a `T`, as of the last step: what it kept of what
/// it was told and answered, which is how a test reads what it saw.
fn state<T: 'static>(engine: &Engine, id: ActorId) -> &T {
    let Some(seat) = engine.table().seat(id) else {
        panic!("the actor is live");
    };
    let Some(state) = engine.state(Seated { id, seat }) else {
        panic!("the actor's state is here, and of the type asked for");
    };

    state
}

/// A ping, as the echo guest declares it: the same name and layout, so the same kind.
#[derive(Plain)]
#[kind(name = "aether.guest.ping")]
struct Ping {
    n: u64,
}

#[derive(Plain)]
#[kind(name = "aether.guest.pong")]
struct Pong {
    n: u64,
}

/// How many pings a pinger sends.
#[derive(Plain)]
#[kind(name = "aether.test.volley")]
struct Volley {
    pings: u64,
}

/// A native actor that asks the echo guest a ping, and asks it again on each pong while it has pings left, counting
/// the pongs it has been answered with.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.pinger")]
struct Pinger {
    echo: ProtocolRef<Pings>,
    pongs: u64,
}

#[actor]
impl Pinger {
    fn begin(volley: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let echo = ActorPath::from_root(&PathSegment::new(KindName::new("aether.guest.echo"), &()));
        let Some(echo) = turn.resolve(&echo).and_then(|found| turn.cast::<Pings>(found)) else {
            return Err(Fault::new(&Doom)?);
        };
        turn.to(echo).ask(&echo::Ping { n: volley.pings }, &Which { at: volley.pings })?;

        Ok(Self { echo, pongs: 0 })
    }

    #[answer]
    fn pong(&mut self, (pong, _): (Answered<echo::Pong>, Which), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(pong) = pong else {
            return Ok(());
        };
        self.pongs += 1;
        if pong.n > 0 {
            let n = pong.n - 1;
            turn.to(self.echo).ask(&echo::Ping { n }, &Which { at: n })?;
        }

        Ok(())
    }
}

/// The lines `id` has logged on `engine`.
fn lines(engine: &Engine, id: ActorId) -> Vec<String> {
    let Some(seat) = engine.table().seat(id) else {
        panic!("the actor is seated");
    };
    let lines = engine.log(Seated { id, seat }).filter_map(|entry| match entry {
        aethereal_actor::Entry::Line { text, .. } => Some(text.clone()),
        _ => None,
    });

    lines.collect()
}

#[test]
fn actor_guest_runtime_keeps_wasm_exceptions_and_gc_disabled() {
    // Catches Cargo's `gc` feature silently enabling `wasm_exceptions` or `wasm_gc` on the actor guest runtime.
    let runtime = Runtime::default();
    // Minimal module declaring an exception tag section (id 13): (type 0: ()->(), tag 0: attr 0 type 0).
    let exception_wasm = [b"\0asm\x01\0\0\0".as_slice(), &[1, 4, 1, 0x60, 0, 0], &[13, 3, 1, 0x00, 0x00]].concat();
    assert!(
        matches!(Guests::compile(&runtime, &exception_wasm), Err(Unfit::Uncompiled(_))),
        "actor guest runtime must reject wasm_exceptions modules"
    );
}
