//! The overlay's tools (ADR-0053: Commands are tools), all served by one worker, [`OverlayTools`], which the overlay
//! spawns as it begins: `mark`, which pins a mark at this moment on the band's chart and in the scrollback; `memory`,
//! which prints the engine's memory against its limits with its largest guests and longest backlogs; `set_theme`
//! (`theme`), which tints the overlay's greys; and the chat's words (`words`), which the overlay offers with the same
//! worker only once the hub has shown it the chat. A person at the console and an agent through the hub call them alike,
//! and an agent's mark shows on the owner's screen.
//!
//! The worker reads each call's input and keeps no state of the overlay's: what needs it, a mark, a theme, or a change
//! of the chat, is mailed to the overlay, told when the answer does not hang on it and asked when it does, and the call
//! is answered once the overlay has answered.
//!
//! ```text
//! Call ──> OverlayTools ──> the input read ──> refused, or:
//!   mark            ──> Marked told to the overlay ──> Called: done
//!   memory          ──> the engine's figures ──> Called: MemoryShown
//!   set_theme       ──> Choice asked of the overlay ──> ThemesShown ──> Called: ThemesShown
//!   the chat's words ──> the owner's alone ──> ChatWord asked of the overlay ──> Worded ──> Called: done, or refused
//! ```

mod opacity;
#[cfg(test)]
mod tests;
mod theme;
mod words;

pub use opacity::{ChooseOpacity, OpacitiesShown, OpacityChoice, chosen_opacity};
pub use theme::{Choice, ChooseTheme, ThemesShown, chosen};
pub use words::{ChatWord, GrantSession, NewSession, Worded, chat_sheets};

use aethereal_actor::{
    ActorName, ActorRef, Against, Answered, Anywhere, EngineStats, Fault, Figures, LARGEST, Portability, Portable,
    Process, ProtocolRef, Reply, TakeOverError, Turn, Upgrade, Upgrades, actor, protocol,
};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_tools::{Called, Caller, Done, ForwardedCall, ToolError, ToolSheet, ToolSpec, Tooling, tools};
use words::{ArchiveSession, HibernateSession, InterruptSession, RevokeSession, WakeSession};

/// The most bytes reading an input may take: a mark's text, or a session's name, is typed by hand.
const INPUT_BYTES: usize = 8 * 1024;

/// Pins a mark at this moment, saying `text`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.overlay.mark")]
#[tool(
    output = Done,
    doc = "Pins a mark at this moment on the dev overlay. The mark is a tick in the mark's ink on the overlay's frame \
           chart at this time, sliding left with the columns for sixty seconds, and a line in the mark's ink in its \
           console's scrollback. Answers once the overlay has been told.",
)]
pub struct Mark {
    /// What the mark says, in the scrollback beside its time. Quote it to say more than a word.
    #[flag(position)]
    pub text: Str,
}

// What `memory` says of itself, and of its flag, names the most as a number.
const _: () = assert!(LARGEST == 8);

/// Asks for the engine's memory, naming at most `most` of its largest guests and longest backlogs.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.overlay.memory")]
#[tool(
    output = MemoryShown,
    doc = "Prints the engine's memory against its limits. It reads them as the step began: `process`, the program's \
           memory as its chassis reads it; `blobs`, the bytes the blob store holds against its most; `backlog`, the \
           most bytes any one actor holds unsent against its most; `guests`, every guest's memory added up; and the \
           guests with the most memory and the actors holding the most bytes unsent, each by path, the most first, at \
           most `most` of each (8 when left out, and never more).",
)]
pub struct Memory {
    /// The most guests, and the most backlogs, named: none for 8, the most the engine keeps.
    #[flag(short = 'm')]
    pub most: Option<u32>,
}

/// The engine's memory against its limits, as a person reads it: each figure in bytes counted in powers of 1,024.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.memory_shown")]
pub struct MemoryShown {
    /// The memory the program holds, as its chassis reads it.
    pub process: Str,
    /// The bytes the blob store holds, against the most it may.
    pub blobs: Str,
    /// The most bytes any one actor holds unsent, against its most.
    pub backlog: Str,
    /// Every guest's memory, added up.
    pub guests: Str,
    /// The guests with the most memory, the most first.
    pub largest_guests: Vec<GuestShown>,
    /// The actors holding the most bytes unsent, the most first.
    pub longest_backlogs: Vec<BacklogShown>,
}

/// One guest's memory, named by the first actor that runs in it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.guest_shown")]
pub struct GuestShown {
    pub actor: Str,
    pub memory: Str,
    /// How many actors run in it.
    pub actors: u32,
}

/// The bytes one actor holds unsent, against its most.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.backlog_shown")]
pub struct BacklogShown {
    pub actor: Str,
    pub unsent: Str,
}

/// A mark pinned through the `mark` tool, told to the overlay, which pins it at the newest moment it has heard.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.marked")]
pub struct Marked {
    pub text: Str,
}

/// The protocol [`Overlay`](crate::Overlay) speaks to its [`OverlayTools`] worker, whether native or running as a
/// WebAssembly guest.
#[protocol(Marked, Choice(answers = ThemesShown), OpacityChoice(answers = OpacitiesShown), ChatWord(answers = Worded))]
pub struct OverlayControl;

/// What the overlay's tools' worker is made from: a handle to its overlay under [`OverlayControl`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.overlay.overlay_tools_config")]
pub struct OverlayToolsConfig {
    pub overlay: ProtocolRef<OverlayControl>,
}

/// The worker of every tool the overlay offers, spawned by the overlay as it begins: it answers `memory` itself, tells
/// the overlay a mark, and asks the overlay for a theme or a change of the chat, answering the call with what the
/// overlay answered.
#[derive(Bound, Portability)]
#[kind(name = "aether.overlay.overlay_tools")]
pub struct OverlayTools {
    /// The overlay this worker forwards marks, theme changes, and chat words to.
    overlay: ProtocolRef<OverlayControl>,
}

#[tools(flagged, async)]
#[actor(parent = Anywhere)]
impl OverlayTools {
    fn begin(config: OverlayToolsConfig) -> Result<Self, Fault> {
        Ok(Self { overlay: config.overlay })
    }

    /// The overlay chose the surface opacity preset, and answered the presets and the one in use; or no overlay answered.
    #[answer]
    fn opacities_shown(
        &mut self,
        (answered, call): (Answered<OpacitiesShown>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(shown) => Ok(shown),
            Answered::No(_) => Err(text!("the overlay ended before it could set its opacity")),
        };

        call.answer(turn, output)
    }

    /// The overlay chose the theme, and answered the themes and the one in use; or no overlay answered.
    #[answer]
    fn themes_shown(
        &mut self,
        (answered, call): (Answered<ThemesShown>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(shown) => Ok(shown),
            Answered::No(why) => Err(text!("the overlay did not answer: {why:?}")),
        };

        call.answer(turn, output)
    }

    /// The overlay told the link the chat a word came to, or said why it told nothing; or no overlay answered.
    #[answer]
    fn worded(
        &mut self,
        (answered, call): (Answered<Worded>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(Worded::Told) => Ok(Done {}),
            Answered::Yes(Worded::Refused(why)) => Err(why),
            Answered::No(why) => Err(text!("the overlay did not answer: {why:?}")),
        };

        call.answer(turn, output)
    }

    /// Tells the overlay the mark, and answers done without waiting on it.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn mark(&self, mark: Mark, turn: &mut Turn<'_, Self>) -> Result<Done, Fault> {
        turn.to(self.overlay).send(&Marked { text: mark.text })?;

        Ok(Done {})
    }

    /// The engine's figures as the step began, at most `most` guests and backlogs named.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn memory(memory: Memory, turn: &mut Turn<'_, Self>) -> Result<MemoryShown, ToolError> {
        let EngineStats::Read(figures) = turn.engine_stats() else {
            return Err(ToolError::refused(text!("`{}` runs where no engine's figures are read", Memory::NAME)));
        };
        let most = memory.most.map_or(LARGEST, |most| usize::try_from(most).unwrap_or(usize::MAX));

        Ok(MemoryShown::of(&figures, most))
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn set_theme(&self, choose: ChooseTheme, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.overlay, &choose.choice())
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn set_opacity(&self, choose: ChooseOpacity, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.overlay, &choose.choice())
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn new_session(&self, new: NewSession, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.word(&ChatWord::New { name: new.name }, caller, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn interrupt_session(
        &self,
        interrupt: InterruptSession,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        self.word(&ChatWord::Interrupt(interrupt.which()), caller, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn hibernate_session(
        &self,
        hibernate: HibernateSession,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        self.word(&ChatWord::Hibernate(hibernate.which()), caller, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn wake_session(
        &self,
        wake: WakeSession,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        self.word(&ChatWord::Wake(wake.which()), caller, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn archive_session(
        &self,
        archive: ArchiveSession,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        self.word(&ChatWord::Archive(archive.which()), caller, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn grant_session(
        &self,
        grant: GrantSession,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        self.word(&ChatWord::Grant(grant.which()), caller, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn revoke_session(
        &self,
        revoke: RevokeSession,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        self.word(&ChatWord::Revoke(revoke.which()), caller, turn)
    }
}

impl Upgrades for OverlayTools {
    /// At once: a call the overlay has yet to answer is held in the context of its ask, which the worker's new code is
    /// handed with the answer, and an ask whose context changed waits for the old code (ADR-0054).
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(overlay) = old.form.overlay? else {
            return Err(TakeOverError::missing("overlay"));
        };

        Ok(Self { overlay })
    }
}

/// What the overlay offers as it begins: `mark`, `memory`, and `set_theme`, in every engine, trusted or not. The chat's
/// words, served by the same worker, are offered apart, once the hub shows the overlay the chat (`chat_sheets`).
impl OverlayTools {
    #[must_use]
    pub fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::of_spec::<Mark>(),
            ToolSheet::of_spec::<Memory>(),
            ToolSheet::of_spec::<ChooseTheme>(),
            ToolSheet::of_spec::<ChooseOpacity>(),
        ]
    }

    #[must_use]
    pub fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

impl OverlayTools {
    /// Asks the overlay for `word`, which `caller` called. Every tool of the chat's words asks here, as each is the
    /// owner's alone: a session is refused, as the sessions are the owner's, and so is a scoped caller.
    fn word(&self, word: &ChatWord, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let refusal = match caller {
            Caller::Owner => return ForwardedCall::ask(turn, self.overlay, word),
            Caller::Session { session } => text!("the chat's words are the owner's, not session {session}'s"),
            Caller::Scoped { .. } => text!("the chat's words are the owner's, not a scoped caller's"),
        };

        Ok(Reply::Now(Called::Refused(refusal)))
    }
}

impl MemoryShown {
    /// `figures` as a person reads them, naming at most `most` guests and as many backlogs.
    fn of(figures: &Figures, most: usize) -> Self {
        let process = match figures.process {
            Process::Resident { bytes } => text!("{} resident", bytes_shown(bytes)),
            Process::Heap { bytes } => text!("{} of script heap", bytes_shown(bytes)),
            Process::Unknown => text!("unknown"),
        };
        let largest_guests = figures.largest_guests.iter().take(most).map(|guest| GuestShown {
            actor: named(&guest.actor),
            memory: bytes_shown(guest.bytes),
            actors: guest.actors,
        });
        let longest_backlogs = figures
            .longest_backlogs
            .iter()
            .take(most)
            .map(|backlog| BacklogShown { actor: named(&backlog.actor), unsent: against(backlog.unsent) });

        Self {
            process,
            blobs: against(figures.blobs),
            backlog: against(figures.backlog()),
            guests: bytes_shown(figures.guest_bytes),
            largest_guests: largest_guests.collect(),
            longest_backlogs: longest_backlogs.collect(),
        }
    }
}

/// `actor` as a person names it: its path, or its id in hex.
pub fn named(actor: &ActorName) -> Str {
    match actor {
        ActorName::Path(path) => text!("{path}"),
        ActorName::Unnamed(id) => text!("{:#018x}", id.bits()),
    }
}

/// Bytes held against their most, and the share of it: `12.0 MiB of 1.0 GiB (1%)`; the bytes alone against no most.
fn against(held: Against) -> Str {
    if held.most == 0 {
        return bytes_shown(held.bytes);
    }
    let percent = held.bytes.saturating_mul(100) / held.most;

    text!("{} of {} ({percent}%)", bytes_shown(held.bytes), bytes_shown(held.most))
}

/// `bytes` in the largest power of 1,024 they reach, with one place: `412.3 MiB`; bytes below a KiB whole. The
/// band's GPU memory and upload rows show their values so too.
pub fn bytes_shown(bytes: u64) -> Str {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return text!("{bytes} B");
    }
    // Bytes of memory, which an f64 holds closely enough to show with one place.
    #[allow(clippy::cast_precision_loss)]
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    loop {
        let reaches_next = value >= 1024.0;
        let has_next = unit + 1 < UNITS.len();
        let climbs = reaches_next && has_next;
        if !climbs {
            break;
        }
        value /= 1024.0;
        unit += 1;
    }

    text!("{value:.1} {}", UNITS[unit])
}
