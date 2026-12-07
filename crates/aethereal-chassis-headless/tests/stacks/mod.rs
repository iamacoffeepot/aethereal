//! A stack as a test writes one (ADR-0035): an actor of the test's own, each of its handlers of HTTP's and TCP's kinds
//! one call into its `Serving`, and the port it listens on once `Tcp` has bound it. What the HTTP tests that serve a
//! stack share.

use aethereal_actor::{Actor, Root};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_substrate::harness::Harness;

/// A stack named `$stack`, of the kind `$name`, its settings the section `$section`, whose layers are `$layers`, whose
/// actor layers pass on each of `$inward`, and which depends on TCP and on each of `$depends`, its actor layers and its
/// handlers, as it finds each at its typed path: its forwarding handlers written by `aethereal_http::stack!`, and its
/// listen's answer, of which one `Tcp` refuses is logged, and the stack serves nothing.
macro_rules! stack {
    ($stack:ident, $name:tt, $section:tt, $layers:ty, [$($inward:ty),*], depends($($depends:ty),*)) => {
        #[derive(::aethereal_data::Bound)]
        #[kind(name = $name)]
        struct $stack {
            serving: ::aethereal_http::stack::Serving<Self, $layers>,
        }

        impl<H: ::aethereal_substrate::Host> ::aethereal_substrate::Bootstrap<H> for $stack {
            const SECTION: &'static str = $section;
            type Settings = ::aethereal_http::stack::StackSettings;
            type Needs = ();
            type Provides = ();

            async fn bootstrap(
                settings: ::aethereal_http::stack::StackSettings,
                (): (),
                cx: &mut ::aethereal_substrate::Bootstrapping<'_, H, Self>,
            ) -> Result<(), ::aethereal_substrate::Unbuilt> {
                settings.fit(cx)?;

                cx.begin(&(), settings)?;

                Ok(())
            }
        }

        ::aethereal_http::stack!($stack, $layers, [$($inward),*], depends($($depends),*));

        impl ::aethereal_actor::Receives<
            ::aethereal_actor::Answer<::aethereal_tcp::Listening, ::aethereal_http::stack::Binding>,
        > for $stack
        {
            fn handle(
                &mut self,
                listening: (::aethereal_actor::Answered<::aethereal_tcp::Listening>, ::aethereal_http::stack::Binding),
                turn: &mut ::aethereal_actor::Turn<'_, Self>,
            ) -> Result<(), ::aethereal_actor::Fault> {
                let listened = self.serving.listened(listening, turn)?;
                if let ::aethereal_http::stack::Listened::Refused(_)
                | ::aethereal_http::stack::Listened::Unanswered(_) = listened
                {
                    turn.log(::aethereal_actor::Level::Warn, format!("the stack serves nothing: {listened:?}"));
                }

                Ok(())
            }
        }
    };
}

pub(crate) use stack;

/// The port the stack `S` listens on, as `port` reads it from the stack, the harness stepping the host until `Tcp`
/// has bound it.
pub fn bound<S: Actor<Key = ()> + Root>(harness: &mut Harness<Headless>, port: impl Fn(&S) -> Option<u16>) -> u16 {
    let stack = harness.root::<S>();
    let mut bound = None;
    waiting::until(BUDGET, || {
        harness.step();
        bound = harness.state(stack).ok().and_then(&port);

        bound.is_some()
    });
    let Some(port) = bound else {
        panic!("the stack binds its port");
    };

    port
}
