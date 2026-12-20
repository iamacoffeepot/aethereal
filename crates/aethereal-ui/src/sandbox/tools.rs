//! The offscreen UI sandbox tools (`open_ui_sandbox`, `inspect_ui_sandbox`, `sandbox_input`, `capture_ui_sandbox`,
//! `close_ui_sandbox`, `list_ui_sandboxes`), served by [`UiSandboxTools`].

use super::{
    CaptureUiSandbox, CloseUiSandbox, DriveUiSandbox, InspectUiSandbox, ListUiSandboxes, OpenUiSandbox,
    UiSandboxCaptureReply, UiSandboxControl, UiSandboxDriveReply, UiSandboxInspectReply, UiSandboxList, UiSandboxReply,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Done, ToolSheet, ToolSpec, Tooling};
use std::collections::BTreeMap;

/// Maximum input bytes decoded for a sandbox tool call.
const INPUT_BYTES: usize = 16 * 1024;

/// Context kept for each call forwarded to [`UiSandbox`](super::UiSandbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_tool_answering")]
pub struct SandboxToolAnswering {
    call: u64,
}

/// Configuration for [`UiSandboxTools`]: protocol handle to [`UiSandbox`](super::UiSandbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.ui.ui_sandbox_tools_config")]
pub struct UiSandboxToolsConfig {
    pub sandbox: ProtocolRef<UiSandboxControl>,
}

/// Decoded tool order forwarded to [`UiSandbox`](super::UiSandbox).
enum Order {
    Open(OpenUiSandbox),
    Inspect(InspectUiSandbox),
    Drive(DriveUiSandbox),
    Capture(CaptureUiSandbox),
    Close(CloseUiSandbox),
    List(ListUiSandboxes),
}

/// Tool worker serving the offscreen UI sandbox MCP tools.
#[derive(Bound)]
#[kind(name = "aether.ui.ui_sandbox_tools")]
pub struct UiSandboxTools {
    sandbox: ProtocolRef<UiSandboxControl>,
    calls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

#[actor(parent = Anywhere)]
impl UiSandboxTools {
    fn begin(config: UiSandboxToolsConfig) -> Result<Self, Fault> {
        Ok(Self { sandbox: config.sandbox, calls: BTreeMap::new(), next: 0 })
    }

    /// Decodes a sandbox tool call and forwards it to [`UiSandbox`](super::UiSandbox).
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input = turn.read(&call.input);
        let order = match call.tool.as_str() {
            OpenUiSandbox::NAME => read_input::<OpenUiSandbox>(input).map(Order::Open),
            InspectUiSandbox::NAME => read_input::<InspectUiSandbox>(input).map(Order::Inspect),
            DriveUiSandbox::NAME => read_input::<DriveUiSandbox>(input).map(Order::Drive),
            CaptureUiSandbox::NAME => read_input::<CaptureUiSandbox>(input).map(Order::Capture),
            CloseUiSandbox::NAME => read_input::<CloseUiSandbox>(input).map(Order::Close),
            ListUiSandboxes::NAME => read_input::<ListUiSandboxes>(input).map(Order::List),
            other => Err(text!("UiSandbox has no tool named `{other}`")),
        };
        let order = match order {
            Ok(order) => order,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };

        let answering = SandboxToolAnswering { call: self.next };
        self.next += 1;
        let (held, later) = turn.hold();
        match order {
            Order::Open(open) => {
                turn.to(self.sandbox).ask(&open, &answering)?;
            }
            Order::Inspect(inspect) => {
                turn.to(self.sandbox).ask(&inspect, &answering)?;
            }
            Order::Drive(drive) => {
                turn.to(self.sandbox).ask(&drive, &answering)?;
            }
            Order::Capture(capture) => {
                turn.to(self.sandbox).ask(&capture, &answering)?;
            }
            Order::Close(close) => {
                turn.to(self.sandbox).ask(&close, &answering)?;
            }
            Order::List(list) => {
                turn.to(self.sandbox).ask(&list, &answering)?;
            }
        }
        self.calls.insert(answering.call, held);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn replied(
        &mut self,
        (answered, answering): (Answered<UiSandboxReply>, SandboxToolAnswering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(UiSandboxReply::Opened(info)) => Called::output(turn, to_bytes(&info)?),
            Answered::Yes(UiSandboxReply::Closed) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(UiSandboxReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }

    #[answer]
    fn inspected(
        &mut self,
        (answered, answering): (Answered<UiSandboxInspectReply>, SandboxToolAnswering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(UiSandboxInspectReply::Inspected(snapshot)) => Called::output(turn, to_bytes(&snapshot)?),
            Answered::Yes(UiSandboxInspectReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer inspect: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }

    #[answer]
    fn driven(
        &mut self,
        (answered, answering): (Answered<UiSandboxDriveReply>, SandboxToolAnswering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(UiSandboxDriveReply::Applied(applied)) => Called::output(turn, to_bytes(&applied)?),
            Answered::Yes(UiSandboxDriveReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer input: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }

    #[answer]
    fn captured(
        &mut self,
        (answered, answering): (Answered<UiSandboxCaptureReply>, SandboxToolAnswering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(UiSandboxCaptureReply::Image { png, text }) => Called::Image { png, text },
            Answered::Yes(UiSandboxCaptureReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer capture: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, answering): (Answered<UiSandboxList>, SandboxToolAnswering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(list) => Called::output(turn, to_bytes(&list)?),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer list: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }
}

impl UiSandboxTools {
    /// Tool sheets offered by [`UiSandbox`](super::UiSandbox) to `Tools`.
    #[must_use]
    pub fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::of_spec::<OpenUiSandbox>(),
            ToolSheet::of_spec::<InspectUiSandbox>(),
            ToolSheet::json_spec::<DriveUiSandbox>(),
            ToolSheet::json_spec::<CaptureUiSandbox>(),
            ToolSheet::of_spec::<CloseUiSandbox>(),
            ToolSheet::json_spec::<ListUiSandboxes>(),
        ]
    }

    /// Worker protocol handle offered to `Tools`.
    #[must_use]
    pub fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }

    fn answer(
        &mut self,
        SandboxToolAnswering { call }: SandboxToolAnswering,
        called: &Called,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&call) else {
            return Ok(());
        };
        turn.answer(held, called)?;

        Ok(())
    }
}

/// Decodes tool input bytes or returns a human-readable refusal naming the tool.
fn read_input<T: ToolSpec>(bytes: &[u8]) -> Result<T::Input, Str> {
    from_bytes::<T::Input>(bytes, &mut Budget::new(INPUT_BYTES))
        .map_err(|fault| text!("the input of `{}`: {fault}", T::NAME))
}
