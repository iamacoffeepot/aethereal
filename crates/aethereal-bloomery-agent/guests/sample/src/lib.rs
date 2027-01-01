//! Sample programmable `#[agent]` guest compiled to `wasm32-unknown-unknown` with `--cfg aethereal_guest` to verify
//! real `bloomery.agents` + `aethereal.declared` emission, `#[tools]` stacking, and helper exclusion (Bloomery
//! ADR-0005).

use aethereal_actor::{Anywhere, Beginning, Fault, Portability, Turn, Upgrades, actor};
use aethereal_bloomery_agent::{AgentControl, AgentMail, AgentStatus, TimerToken, TurnDone, agent};
use aethereal_data::{Plain, Str};
use aethereal_tools::{ToolSpec, tools};

/// Sample subscribed event kind recorded in `bloomery.agents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.sample.head_moved")]
pub struct SampleHeadMoved {
    /// Generation counter incremented per move.
    pub generation: u64,
}

/// Input payload for the sample watchdog's offered tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agent.sample.status_in")]
#[tool(name = "read_status", output = StatusOut)]
pub struct StatusIn {
    /// Whether to reset the alert counter after reading.
    pub reset: bool,
}

/// Output payload returned by the sample watchdog's offered tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.sample.status_out")]
pub struct StatusOut {
    /// Count of alerts observed so far.
    pub alerts: u32,
}

/// Configuration for [`SampleHelper`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.sample.helper_cfg")]
pub struct SampleHelperCfg;

/// Internal helper actor exported in `aethereal.declared` alongside [`SampleWatchdog`] but excluded from
/// `bloomery.agents`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agent.sample.helper")]
pub struct SampleHelper;

#[actor(parent = Anywhere, key = u64)]
impl SampleHelper {
    fn begin(_: SampleHelperCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self)
    }
}

/// Configuration for [`SampleWatchdog`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.sample.watchdog_cfg")]
pub struct SampleWatchdogCfg;

/// Sample programmable `#[agent]` stacking `#[agent]`, `#[tools]`, and `#[actor]` on one `impl` block.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agent.sample.watchdog")]
pub struct SampleWatchdog {
    alerts: u32,
}

#[agent(
    label = "Sample Watchdog",
    prompt = "Watch head movements and report anomalies.",
    on = [SampleHeadMoved],
    helpers(SampleHelper),
)]
#[tools]
#[actor(parent = Anywhere, key = u64)]
impl SampleWatchdog {
    fn begin(_: SampleWatchdogCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent::begin(turn)?;
        agent::offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self { alerts: 0 })
    }

    /// Reads the watchdog's alert counter and optionally resets it.
    #[tool(spec)]
    fn read_status(&mut self, input: StatusIn) -> StatusOut {
        let alerts = self.alerts;
        if input.reset {
            self.alerts = 0;
        }
        StatusOut { alerts }
    }

    #[agent]
    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.alerts = self.alerts.saturating_add(1);
        agent::prompt(turn, mail.body)
    }

    #[agent]
    fn on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let status = if done.succeeded() {
            AgentStatus::Resting
        } else {
            AgentStatus::Error
        };
        agent::report_status(turn, status, done.summary)
    }

    #[agent]
    fn on_timer(&mut self, _token: TimerToken, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        agent::report_status(turn, AgentStatus::Reflex, Str::from_static("debounce elapsed"))
    }

    #[agent]
    fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(control, AgentControl::StopTurn | AgentControl::Pause) {
            agent::interrupt(turn)?;
        }
        Ok(())
    }
}
