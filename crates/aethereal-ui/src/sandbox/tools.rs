//! The offscreen UI sandbox tools (`open_ui_sandbox`, `inspect_ui_sandbox`, `sandbox_input`, `capture_ui_sandbox`,
//! `close_ui_sandbox`, `list_ui_sandboxes`), served by [`UiSandboxTools`].

use super::{
    CaptureUiSandbox, CloseUiSandbox, DriveUiSandbox, InspectUiSandbox, ListUiSandboxes, OpenUiSandbox,
    UiSandboxCaptureReply, UiSandboxControl, UiSandboxDriveReply, UiSandboxInspectReply, UiSandboxList, UiSandboxReply,
};
use aethereal_actor::{Answered, Anywhere, Fault, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Bound, text, to_bytes};
use aethereal_tools::{Called, Done, ForwardedCall, tools};

/// Maximum input bytes decoded for a sandbox tool call.
const INPUT_BYTES: usize = 16 * 1024;

/// Configuration for [`UiSandboxTools`]: protocol handle to [`UiSandbox`](super::UiSandbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.ui.ui_sandbox_tools_config")]
pub struct UiSandboxToolsConfig {
    pub sandbox: ProtocolRef<UiSandboxControl>,
}

/// Tool worker serving the offscreen UI sandbox MCP tools.
#[derive(Bound)]
#[kind(name = "aether.ui.ui_sandbox_tools")]
pub struct UiSandboxTools {
    sandbox: ProtocolRef<UiSandboxControl>,
}

#[tools(flagged, async)]
#[actor(parent = Anywhere)]
impl UiSandboxTools {
    fn begin(config: UiSandboxToolsConfig) -> Result<Self, Fault> {
        Ok(Self { sandbox: config.sandbox })
    }

    #[answer]
    fn replied(
        &mut self,
        (answered, call): (Answered<UiSandboxReply>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(UiSandboxReply::Opened(info)) => Called::output(turn, to_bytes(&info)?),
            Answered::Yes(UiSandboxReply::Closed) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(UiSandboxReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer: {why:?}")),
        };

        call.answer_called(turn, &called)
    }

    #[answer]
    fn inspected(
        &mut self,
        (answered, call): (Answered<UiSandboxInspectReply>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(UiSandboxInspectReply::Inspected(snapshot)) => Ok(snapshot),
            Answered::Yes(UiSandboxInspectReply::Refused(why)) => Err(why),
            Answered::No(why) => Err(text!("UiSandbox did not answer inspect: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn driven(
        &mut self,
        (answered, call): (Answered<UiSandboxDriveReply>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(UiSandboxDriveReply::Applied(applied)) => Ok(applied),
            Answered::Yes(UiSandboxDriveReply::Refused(why)) => Err(why),
            Answered::No(why) => Err(text!("UiSandbox did not answer input: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn captured(
        &mut self,
        (answered, call): (Answered<UiSandboxCaptureReply>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(UiSandboxCaptureReply::Image { png, text }) => Called::Image { png, text },
            Answered::Yes(UiSandboxCaptureReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer capture: {why:?}")),
        };

        call.answer_called(turn, &called)
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, call): (Answered<UiSandboxList>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(list) => Ok(list),
            Answered::No(why) => Err(text!("UiSandbox did not answer list: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn open_ui_sandbox(&self, open: OpenUiSandbox, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.sandbox, &open)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn inspect_ui_sandbox(&self, inspect: InspectUiSandbox, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.sandbox, &inspect)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn sandbox_input(&self, drive: DriveUiSandbox, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.sandbox, &drive)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn capture_ui_sandbox(&self, capture: CaptureUiSandbox, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.sandbox, &capture)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn close_ui_sandbox(&self, close: CloseUiSandbox, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.sandbox, &close)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn list_ui_sandboxes(&self, list: ListUiSandboxes, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.sandbox, &list)
    }
}
