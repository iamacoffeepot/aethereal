//! [`Thread`]: the conversation the desk shows, in order. A person's turn is a [`ChatRole::User`] message; the
//! agent's reply to it is its prose in [`ChatRole::Partner`] bubbles and, between stretches of prose, the tool calls it
//! made, each run of them one collapsible [`ChatRole::Tools`] group. No reply bubble is opened before the agent says
//! anything, and a turn that ends having said and called nothing leaves a muted [`ChatRole::Note`] so it never looks
//! dropped, as does one that ends without a word after the session denied a call permission, naming the tools denied.

use crate::tool_group::{Reported, ToolGroup, ToolStatus};
use aethereal_bloomery_llm::{ContentBlock, Message, Role};
use aethereal_data::{Plain, Rope, Str, text};
use aethereal_ui::markdown::Document;

#[cfg(test)]
mod tests;

/// What one message of the thread is, and who it is of.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.chat_role")]
pub enum ChatRole {
    /// The person's turn.
    User,
    /// A stretch of the agent's prose.
    Partner,
    /// The tool calls the agent made between two stretches of its prose.
    Tools(ToolGroup),
    /// A muted line the desk adds itself: a turn that ended with nothing to show, or stopped at a denied call.
    Note,
}

/// When the desk takes something in: its wall clock in whole seconds since the Unix epoch, which dates messages, and
/// its own clock in nanoseconds, the latest `Tick`'s, which times how long a tool group works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub wall_seconds: u64,
    pub nanos: u64,
}

/// Origin of an inbound message in an agent thread (user prompt, peer-agent mail, or subscribed event trigger).
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.message_source")]
pub enum MessageSource {
    /// Direct user prompt or normal agent reply.
    #[default]
    Direct,
    /// Mail delivered from a peer colony agent (`from <Agent>`).
    PeerAgent { sender: Str },
    /// Event delivered via a subscribed trigger (`on <Event>`).
    SubscribedTrigger { event: Str },
}

/// Clickable typed Patch reference attached inline to a chat message (Bloomery ADR-0006, ADR-0007).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.chat_patch_ref")]
pub struct ChatPatchRef {
    pub patch_id: u64,
    pub label: Str,
}

/// One message of the thread.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.chat_message")]
pub struct ChatMessage {
    pub id: u64,
    pub role: ChatRole,
    /// Origin metadata distinguishing peer-agent mail (`from <Agent>`) and subscribed triggers (`on <Event>`).
    pub source: MessageSource,
    /// Single source of truth for this bubble's Markdown blocks and chunked raw [`Rope`]: empty for a tool group.
    pub text: Document,
    pub attachments: Str,
    /// Optional clickable typed `Patch` data links attached to this message.
    pub patch_refs: Vec<ChatPatchRef>,
    /// Unix timestamp in whole seconds when this turn was recorded (from `turn.wall_time()`).
    pub sent_wall_secs: u64,
}

/// The conversation the desk shows, and the id its next message takes.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.thread")]
pub struct Thread {
    messages: Vec<ChatMessage>,
    next: u64,
}

impl Default for Thread {
    fn default() -> Self {
        Self { messages: Vec::new(), next: 1 }
    }
}

impl Thread {
    /// Its messages, in order.
    #[must_use]
    pub fn messages(&self) -> &[ChatMessage] {
        &self.messages
    }

    /// Whether it holds no message.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// How many messages it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// The reply bubble prose streams into: the last message, when it is the agent's prose. None while the latest is
    /// the person's turn or a tool group, so the next prose opens a bubble of its own after it.
    #[must_use]
    pub fn reply(&self) -> Option<&ChatMessage> {
        self.messages.last().filter(|message| message.role == ChatRole::Partner)
    }

    /// Whether the latest turn is the person's with nothing yet back from the agent, as while it thinks.
    #[must_use]
    pub fn awaits_reply(&self) -> bool {
        self.messages.last().is_some_and(|message| message.role == ChatRole::User)
    }

    /// Adds the person's turn `said`, with `attachments` summarising its markup, and answers its id. No reply bubble is
    /// opened for it: the agent's first word or call does that.
    pub fn asked(&mut self, said: Str, attachments: Str, now_seconds: u64) -> u64 {
        self.push(ChatRole::User, said, attachments, now_seconds)
    }

    /// Adds a message received from a peer colony agent (`from <sender>`) with optional typed `Patch` links.
    pub fn from_peer_agent(&mut self, sender: Str, body: Str, patch_refs: Vec<ChatPatchRef>, now_seconds: u64) -> u64 {
        self.push_with_meta(
            ChatRole::Partner,
            MessageSource::PeerAgent { sender },
            body,
            Str::empty(),
            patch_refs,
            now_seconds,
        )
    }

    /// Adds a message triggered by a subscribed event (`on <event>`) with optional typed `Patch` links.
    pub fn from_trigger(&mut self, event: Str, body: Str, patch_refs: Vec<ChatPatchRef>, now_seconds: u64) -> u64 {
        self.push_with_meta(
            ChatRole::Partner,
            MessageSource::SubscribedTrigger { event },
            body,
            Str::empty(),
            patch_refs,
            now_seconds,
        )
    }

    /// Attaches a clickable typed `Patch` reference chip to existing message `id`.
    pub fn attach_patch_ref(&mut self, id: u64, patch_ref: ChatPatchRef) {
        if let Some(message) = self.messages.iter_mut().find(|message| message.id == id) {
            if !message.patch_refs.iter().any(|existing| existing.patch_id == patch_ref.patch_id) {
                message.patch_refs.push(patch_ref);
            }
        }
    }

    /// Sets the summary of the markup the person's turn `id` sent, once its screenshot is attached.
    pub fn attach(&mut self, id: u64, attachments: Str) {
        if let Some(message) = self.messages.iter_mut().find(|message| message.id == id) {
            message.attachments = attachments;
        }
    }

    /// The agent said `chunk`: appended to the bubble its prose streams into, or opening one after the person's turn
    /// or a tool group.
    pub fn stream(&mut self, chunk: Str, now_seconds: u64) {
        if let Some(reply) = self.reply_mut() {
            if now_seconds != 0 {
                reply.sent_wall_secs = now_seconds;
            }
            reply.text.push(chunk);
            return;
        }
        self.push(ChatRole::Partner, chunk, Str::empty(), now_seconds);
    }

    /// Adds `notice` (a fault, a cancellation, a sign-in to make) as a bubble of the agent's own, after anything it
    /// said, which it never writes over.
    pub fn notice(&mut self, notice: Str, now_seconds: u64) {
        self.push(ChatRole::Partner, notice, Str::empty(), now_seconds);
    }

    /// The agent began the call `call`, `reported` so, standing at `status`, at `now`: it joins the running group that
    /// is the latest message, or opens a new group after the prose before it, whose groups it settles as that prose
    /// has ended.
    pub fn tool_began(&mut self, call: Str, reported: &Reported, status: ToolStatus, now: Moment) {
        if let Some(ChatMessage { role: ChatRole::Tools(group), .. }) = self.messages.last_mut() {
            if group.is_running() {
                group.began(call, reported, status);
                return;
            }
        }
        self.settle_groups(now.nanos);
        let group = ChatRole::Tools(ToolGroup::begun(call, reported, status, now.nanos));
        self.push(group, Str::empty(), Str::empty(), now.wall_seconds);
    }

    /// The agent moved the call `call` on, `reported` so: the group of the latest turn holding it takes the update, and
    /// an update of a call none holds begins it when it names the tool, as some agents begin a call by updating it.
    pub fn tool_moved(&mut self, call: Str, reported: &Reported, status: Option<ToolStatus>, now: Moment) {
        let holding = self.turn_mut().iter_mut().rev().find_map(|message| match &mut message.role {
            ChatRole::Tools(group) if group.holds(&call) => Some(group),
            _ => None,
        });
        if let Some(group) = holding {
            group.moved(&call, reported, status);
            return;
        }

        // An update that names neither the tool nor its title has nothing a row could say, so it begins nothing.
        let named = reported.name.is_some() || reported.title.is_some();
        if named {
            self.tool_began(call, reported, status.unwrap_or(ToolStatus::Running), now);
        }
    }

    /// The session refused the agent permission to run the call `call` of `tool`: the group of the latest turn holding
    /// it marks it denied, or one begins it denied, as an agent may ask before it reports the call. A call with no id
    /// joins as one of its own.
    pub fn tool_denied(&mut self, call: Option<Str>, tool: &Str, now: Moment) {
        let reported = Reported { name: Some(tool.clone()), title: None, input: None };
        match call {
            Some(call) => self.tool_moved(call, &reported, Some(ToolStatus::Denied), now),
            None => self.tool_began(Str::empty(), &reported, ToolStatus::Denied, now),
        }
    }

    /// The person pressed the header of the tool group `id`: its list opens or closes, while its turn runs or after.
    pub fn toggle_tools(&mut self, id: u64) {
        let group = self.messages.iter_mut().find(|message| message.id == id);
        if let Some(ChatMessage { role: ChatRole::Tools(group), .. }) = group {
            group.toggle();
        }
    }

    /// The latest turn ended at `now`, the agent's whole reply `committed`: its tool groups settle and fold closed, and
    /// its prose is frozen. A turn whose prose did not stream takes `committed` as its reply; one that said nothing
    /// after the session denied a call permission gets a muted note naming the tools denied, so it never looks as if
    /// the agent went silent; and one that said and called nothing at all gets a muted note that it ended without a
    /// reply.
    pub fn end_turn(&mut self, committed: Str, now: Moment) {
        let Moment { wall_seconds: now_seconds, nanos } = now;
        self.settle_groups(nanos);
        let spoke = self.turn().iter().any(|message| message.role == ChatRole::Partner);
        let wrote = !committed.is_empty();
        if !spoke && wrote {
            self.push(ChatRole::Partner, committed, Str::empty(), now_seconds);
        }

        // The agent's words, when it has any, say what it made of the refusal; silence after one is the refusal's.
        let denied = self.denied_tools();
        let was_denied = !denied.is_empty();
        if !spoke && !wrote && was_denied {
            let notice = text!("Turn stopped — permission was denied for {denied}.");
            self.push(ChatRole::Note, notice, Str::empty(), now_seconds);
        }

        let is_empty = self.turn().iter().all(|message| message.role == ChatRole::User);
        if is_empty {
            self.push(ChatRole::Note, text!("Turn ended without a reply."), Str::empty(), now_seconds);
        }
        for message in self.turn_mut() {
            message.text.freeze();
        }
    }

    /// Fills an empty thread from a persisted session's folded `history` on restart: its people's turns and the agent's
    /// prose, each message's text blocks joined, skipping a message with none.
    pub fn restore(&mut self, history: &[Message], now_seconds: u64) {
        for message in history {
            let role = match message.role {
                Role::User => ChatRole::User,
                Role::Assistant => ChatRole::Partner,
            };
            let said = message_text(message);
            if !said.is_empty() {
                self.push(role, said, Str::empty(), now_seconds);
            }
        }
    }

    /// The reply bubble prose streams into, to change.
    fn reply_mut(&mut self) -> Option<&mut ChatMessage> {
        self.messages.last_mut().filter(|message| message.role == ChatRole::Partner)
    }

    /// Where the latest turn begins: just after the person's last message, or at the start when there is none.
    fn turn_start(&self) -> usize {
        self.messages.iter().rposition(|message| message.role == ChatRole::User).map_or(0, |user| user + 1)
    }

    /// The messages of the latest turn, after the person's own: the agent's prose, tool groups, and notes.
    fn turn(&self) -> &[ChatMessage] {
        &self.messages[self.turn_start()..]
    }

    /// The messages of the latest turn, to change.
    fn turn_mut(&mut self) -> &mut [ChatMessage] {
        let start = self.turn_start();
        &mut self.messages[start..]
    }

    /// The tools the session denied the latest turn's calls permission to run, each once, in the order the agent began
    /// them, as a note names them: `run_command`, or `run_command, write_file`. Empty when it denied none.
    fn denied_tools(&self) -> Str {
        let mut named: Vec<Str> = Vec::new();
        for message in self.turn() {
            if let ChatRole::Tools(group) = &message.role {
                named.extend(group.denied());
            }
        }
        let mut listed = String::new();
        for (place, tool) in named.iter().enumerate() {
            if named[..place].contains(tool) {
                continue;
            }
            if !listed.is_empty() {
                listed.push_str(", ");
            }
            listed.push_str(tool);
        }

        Str::from_owned(listed)
    }

    /// Settles every running tool group of the latest turn at `now_nanos`: the prose after it, or the turn, has ended.
    fn settle_groups(&mut self, now_nanos: u64) {
        for message in self.turn_mut() {
            if let ChatRole::Tools(group) = &mut message.role {
                if group.is_running() {
                    group.settle(now_nanos);
                }
            }
        }
    }

    /// Appends a message of `role` saying `said`, and answers its id.
    fn push(&mut self, role: ChatRole, said: Str, attachments: Str, now_seconds: u64) -> u64 {
        self.push_with_meta(role, MessageSource::Direct, said, attachments, Vec::new(), now_seconds)
    }

    /// Appends a message carrying explicit [`MessageSource`] origin metadata and inline typed `Patch` references.
    fn push_with_meta(
        &mut self,
        role: ChatRole,
        source: MessageSource,
        said: Str,
        attachments: Str,
        patch_refs: Vec<ChatPatchRef>,
        now_seconds: u64,
    ) -> u64 {
        let id = self.next.max(1);
        self.next = id.saturating_add(1);
        let text = Document::from_rope(Rope::from_str_chunk(said));
        self.messages.push(ChatMessage {
            id,
            role,
            source,
            text,
            attachments,
            patch_refs,
            sent_wall_secs: now_seconds,
        });

        id
    }
}

/// Joins all [`ContentBlock::Text`] parts of `message`.
fn message_text(message: &Message) -> Str {
    let mut combined = String::new();
    for block in &message.content {
        if let ContentBlock::Text(chunk) = block {
            combined.push_str(chunk.as_str());
        }
    }

    Str::from_owned(combined)
}
