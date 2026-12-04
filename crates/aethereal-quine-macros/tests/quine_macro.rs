//! Integration and `trybuild` compile-fail tests for `aethereal_quine_macros::quine!` (ADR-0066).

use aethereal_actor::{ErasedActorRef, Guard, Portability};
use aethereal_quine_macros::quine;

#[derive(Guard)]
pub enum OnlyErased {
    Caller(#[allow(dead_code)] ErasedActorRef),
}

quine! {
    use aethereal_actor::{Anywhere, Beginning, Ending, Fault, Turn, Upgrade, Upgrades, actor};
    use aethereal_data::Plain;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine_macro.cfg")]
    pub struct MacroCfg {
        pub start: i32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine_macro.ping")]
    pub struct Ping {
        pub x: i32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.quine_macro.pong")]
    pub struct Pong {
        pub y: i32,
    }

    #[derive(Plain, Portability)]
    #[kind(name = "test.quine_macro.actor")]
    pub struct MacroActor {
        pub value: i32,
    }

    impl MacroActor {
        fn bump(&mut self, delta: i32) -> i32 {
            self.value += delta;
            self.value
        }
    }

    #[actor(parent = Anywhere)]
    impl MacroActor {
        fn begin(cfg: MacroCfg, _beginning: &mut Beginning) -> Result<Self, Fault> {
            Ok(Self { value: cfg.start })
        }

        #[request]
        fn on_ping(&mut self, msg: Ping, _turn: &mut Turn<OnlyErased>) -> Result<Pong, Fault> {
            Ok(Pong { y: self.bump(msg.x) })
        }

        fn end(self, _ending: &mut Ending) -> Result<(), Fault> {
            Ok(())
        }
    }

    impl Upgrades for MacroActor {
        fn upgrade(&self) -> Upgrade {
            Upgrade::Now
        }
    }
}

#[test]
fn quine_macro_expands_zero_dead_token_actor_and_preserves_methods() {
    let mut actor = MacroActor { value: 10 };
    assert_eq!(actor.bump(5), 15);
    assert_eq!(actor.upgrade(), Upgrade::Now);
}

#[test]
fn quine_macro_rejects_out_of_subset_constructs() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
}
