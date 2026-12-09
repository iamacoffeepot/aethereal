//! A guest Bloomery's build tests hot-reload (ADR-0054, ADR-0071): built twice, the second with its `reload_v2` cfg, so
//! a test publishes one build's module, then the other's, then the first's again, and asks which code answers.
//!
//! Both versions keep one layout of [`Greeter`]'s state, so its live state is taken in as it is on a move either way,
//! and the count it carries shows the move kept it.

use aethereal_actor::{Fault, Portability, Upgrade, Upgrades, actor};
use aethereal_data::{Bound, Plain};

/// The version of the code this build is: two when built with the `reload_v2` cfg.
const VERSION: u64 = if cfg!(reload_v2) {
    2
} else {
    1
};

/// What a greeter is made from: nothing.
#[derive(Plain)]
#[kind(name = "bloomery.reload.greeter_config")]
pub struct GreeterConfig;

/// Asks a greeter which code answers it.
#[derive(Plain)]
#[kind(name = "bloomery.reload.ask_version")]
pub struct AskVersion;

/// What a greeter answers: the version of the code that handled the ask, and how many asks it has answered, this one
/// among them, across every move.
#[derive(Plain)]
#[kind(name = "bloomery.reload.version")]
pub struct Version {
    pub version: u64,
    pub asked: u64,
}

/// A guest that answers which code it runs, and moves onto new code as soon as it is published.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.reload.greeter")]
pub struct Greeter {
    asked: u64,
}

#[actor]
impl Greeter {
    fn begin(_: GreeterConfig) -> Result<Self, Fault> {
        Ok(Self { asked: 0 })
    }

    #[request]
    fn ask(&mut self, _: AskVersion) -> Result<Version, Fault> {
        self.asked += 1;

        Ok(Version { version: VERSION, asked: self.asked })
    }
}

impl Upgrades for Greeter {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

aethereal_actor::guest!(Greeter);
