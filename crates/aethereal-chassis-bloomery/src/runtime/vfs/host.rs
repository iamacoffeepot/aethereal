//! [`HostWriteTool`]: `write_file`, set to read a file of the host's when its caller names one (ADR-0039).

use aethereal_actor::{Answered, Beginning, Ending, Fault, Level, Top, Turn, actor, path};
use aethereal_data::{Bound, Kind, Plain, Str};
use aethereal_files::{Files, WriteTool, WriteToolConfig};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Offer, Offered, Tool, Tools, Unlisted, Withdraw};

/// What the root is made from: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.host_write_tool.config")]
pub struct HostWriteToolConfig;

/// What the root keeps for its offer: nothing, as any refusal ends the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.host_write_tool.offering")]
pub struct Offering;

/// Stands [`WriteTool`] up with [`WriteToolConfig::allow_host_path`], and offers it to the engine's [`Tools`]. A
/// [`Toolbox`](aethereal_tools::Toolbox) begins each tool it lists from its default config, which reads no file of the
/// host's, so a program that means to allow it says so with a root of its own.
///
/// Whoever calls the engine's tools as their owner may then copy any file the program's user can read into a mount. A
/// scoped caller, as an agent's session is, is refused it by the tool itself, whatever it is offered.
#[derive(Bound)]
#[kind(name = "bloomery.host_write_tool")]
pub struct HostWriteTool {
    /// What to take back as it ends.
    offered: Vec<Withdraw>,
}

#[actor(parent = Top, depends(Files, Tools), spawns(WriteTool))]
impl HostWriteTool {
    fn begin(_: HostWriteToolConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(tool) = turn.spawn::<WriteTool>(&(), WriteToolConfig { allow_host_path: true }) else {
            return Err(Fault::new(&Unlisted::Unspawned(Str::copy_str(WriteTool::NAME.as_str())))?);
        };
        let offer = Offer { tools: WriteTool::sheets(), worker: WriteTool::worker(tool) };
        let worker = offer.worker;
        let offered = offer.tools.iter().map(|sheet| Withdraw { tool: sheet.name.clone(), worker }).collect();
        turn.to(path::<Tools>(())).ask(&offer, &Offering)?;

        Ok(Self { offered })
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        for withdraw in &self.offered {
            turn.to(path::<Tools>(())).send(withdraw)?;
        }

        Ok(())
    }

    #[answer]
    fn offered(
        &mut self,
        (answered, Offering): (Answered<Offered>, Offering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered == Answered::Yes(Offered::Yes) {
            return Ok(());
        }
        // As a toolbox's is, an offer refused is a program built wrong.
        turn.log(Level::Error, format_args!("`write_file` was refused, so the program stops: {answered:?}"));
        turn.quit();

        Ok(())
    }
}

/// It stands up on every host, with no settings of its own.
impl<H: Host> Bootstrap<H> for HostWriteTool {
    const SECTION: &'static str = "host_write_tool";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), HostWriteToolConfig)?;

        Ok(())
    }
}
