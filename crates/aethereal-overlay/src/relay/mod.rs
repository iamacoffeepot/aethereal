//! The console's chat over the engine's link (ADR-0057: The console is the chat): [`ChatRelay`], a root of its own that
//! a program with a link lists so the overlay depends on no link and a program with none lists no relay.
//!
//! Any overlay actor speaking [`ChatSink`] — whether native or running as a WebAssembly guest pinned on `CorkBoard` —
//! subscribes by sending [`SubscribeChat`] to [`ChatRelay`]. The relay answers with [`Relays`] (and replays the latest
//! [`ShowSessions`] if the link has already listed them), forwards incoming session updates to that subscriber, and
//! forwards [`Chat`] and [`SessionGrant`] from that subscriber alone up to [`Link`].
//!
//! ```text
//! Overlay begin ──> SubscribeChat ──> ChatRelay ──> Relays (+ cached ShowSessions) ──> Overlay
//! Link's ShowSessions / ShowEvents / ShowAsk / ShowDeclined ──> ChatRelay ──> Overlay
//! Overlay's Chat / SessionGrant ──> ChatRelay ──> Link ──> hub
//! ```

mod tickets;

pub use tickets::{SubscribeTickets, TicketsRelay, TicketsRelayConfig, TicketsRelaying, TicketsRelays, TicketsSink};

use aethereal_actor::{ActorRef, Beginning, Ended, Fault, ProtocolRef, Speaks, Turn, actor, path, protocol};
use aethereal_data::{Bound, Plain};
use aethereal_link::{Link, Listen, SessionGrant};
use aethereal_sessions::{Chat, ShowAsk, ShowDeclined, ShowEvents, ShowSessions};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

/// What a chat relay accepts from the overlay: session chat frames and trusted-engine session grants.
pub type Relaying = (Chat, SessionGrant);

/// What an overlay actor must handle to receive chat updates from [`ChatRelay`].
#[protocol(Relays, ShowSessions, ShowEvents, ShowAsk, ShowDeclined)]
pub struct ChatSink;

/// Sent by an overlay actor to [`ChatRelay`] to attach as the engine's chat console.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.subscribe_chat")]
pub struct SubscribeChat;

/// Told to the overlay by an actor that carries its chat and grants to the engine's link: the sender, which must
/// handle [`Relaying`], is told what the owner does from then on, and the console shows the chat once the hub lists
/// the sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.relays")]
pub struct Relays;

/// What [`ChatRelay`] is configured with: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.chat_relay_config")]
pub struct ChatRelayConfig;

/// Whether an overlay is currently attached to [`ChatRelay`].
#[derive(Debug, Bound)]
#[kind(name = "aether.overlay.relay_attachment")]
enum Attachment {
    /// Waiting for an overlay actor to send [`SubscribeChat`].
    Waiting,
    /// Forwarding chat frames to and from this live overlay.
    Attached(ProtocolRef<ChatSink>),
}

/// Whether [`Link`] has already delivered a session listing to replay on late attachment.
#[derive(Debug, Bound)]
#[kind(name = "aether.overlay.relay_sessions")]
enum CachedSessions {
    /// No session listing has arrived from [`Link`] yet.
    Unheard,
    /// Latest session listing received from [`Link`].
    Listed(ShowSessions),
}

/// The root that carries the console's chat between the attached overlay (native or WASM guest) and the engine's link.
#[derive(Debug, Bound)]
#[kind(name = "aether.overlay.chat_relay")]
pub struct ChatRelay {
    attachment: Attachment,
    sessions: CachedSessions,
}

/// It stands up on every host that lists a link.
impl<H: Host> Bootstrap<H> for ChatRelay {
    const SECTION: &'static str = "chat_relay";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ChatRelayConfig)?;

        Ok(())
    }
}

#[actor(depends(Link))]
impl ChatRelay {
    /// Listens to the link immediately so session listings are buffered until an overlay attaches.
    fn begin(_: ChatRelayConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Link>(())).send(&Listen)?;

        Ok(Self { attachment: Attachment::Waiting, sessions: CachedSessions::Unheard })
    }

    /// Attaches an overlay speaking [`ChatSink`], replying with [`Relays`] and any cached session listing. Ignored
    /// while another attached overlay is still live so untrusted guests cannot hijack the relay.
    #[tell]
    fn subscribe(&mut self, _: SubscribeChat, turn: &mut Turn<'_, Self, Speaks<ChatSink>>) -> Result<(), Fault> {
        if matches!(self.attachment, Attachment::Attached(_)) {
            return Ok(());
        }
        let sink = *turn.from();
        self.attachment = Attachment::Attached(sink);
        turn.watch(sink);
        turn.to(sink).send(&Relays)?;
        if let CachedSessions::Listed(sessions) = &self.sessions {
            turn.to(sink).send(sessions)?;
        }

        Ok(())
    }

    /// Clears the attached overlay when it closes or unpins so a replacement overlay can attach.
    #[ended]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    fn sink_ended(&mut self, ended: Ended) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment
            && sink.id() == ended.actor().id()
        {
            self.attachment = Attachment::Waiting;
        }

        Ok(())
    }

    /// The sessions the hub lists, cached and forwarded to the attached overlay.
    #[tell]
    fn show_sessions(&mut self, shown: ShowSessions, turn: &mut Turn<'_, Self, ActorRef<Link>>) -> Result<(), Fault> {
        self.sessions = CachedSessions::Listed(shown.clone());
        if let Attachment::Attached(sink) = self.attachment {
            turn.to(sink).send(&shown)?;
        }

        Ok(())
    }

    /// Events of a tab open, forwarded to the attached overlay.
    #[tell]
    fn show_events(&mut self, shown: ShowEvents, turn: &mut Turn<'_, Self, ActorRef<Link>>) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment {
            turn.to(sink).send(&shown)?;
        }

        Ok(())
    }

    /// An ask that waits on the owner, forwarded to the attached overlay.
    #[tell]
    fn show_ask(&mut self, ask: ShowAsk, turn: &mut Turn<'_, Self, ActorRef<Link>>) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment {
            turn.to(sink).send(&ask)?;
        }

        Ok(())
    }

    /// A chat frame of this engine's that the hub could not do, forwarded to the attached overlay.
    #[tell]
    fn show_declined(
        &mut self,
        declined: ShowDeclined,
        turn: &mut Turn<'_, Self, ActorRef<Link>>,
    ) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment {
            turn.to(sink).send(&declined)?;
        }

        Ok(())
    }

    /// What the owner did at the console, told to the link only when sent by the attached overlay.
    #[tell]
    fn chat(&mut self, chat: Chat, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment
            && sink.id() == turn.from().id()
        {
            turn.to(path::<Link>(())).send(&chat)?;
        }

        Ok(())
    }

    /// A session grant or revoke from the console, told to the link only when sent by the attached overlay.
    #[tell]
    fn session_grant(&mut self, grant: SessionGrant, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment
            && sink.id() == turn.from().id()
        {
            turn.to(path::<Link>(())).send(&grant)?;
        }

        Ok(())
    }
}
