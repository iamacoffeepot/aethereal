//! The root that holds an engine's tools, whether or not it links to a hub (ADR-0053).

#[cfg(test)]
mod kind;
mod kinds;
mod settings;
#[cfg(all(test, feature = "host"))]
mod tests;

pub use kinds::{CallTool, ListTools, Sheets, Subscribe};
pub use settings::ToolsSettings;

use crate::{Call, Called, Holder, Offer, Offered, ReplaceOffer, Table, Withdraw};
use aethereal_actor::{Answered, Ended, Fault, Held, Level, Reply, Subscribers, Turn, Unanswered, actor};
use aethereal_data::{Bound, Plain, text};
use std::collections::BTreeMap;

/// What the root keeps for a call it asked of a worker: which it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.forwarding")]
pub struct Forwarding {
    number: u64,
}

/// The engine's tools (ADR-0053): the [`Holder`] every engine lists, which any actor may [`Offer`] tools at its typed
/// path, `path::<Tools>(())`, naming a worker that speaks [`Tooling`](crate::Tooling). It checks each offer with the shared [`Table`],
/// answers [`Offered`] in the turn that asks, and watches each worker, as `Mcp` does in a hub, so a worker's end drops
/// its tools.
///
/// Any actor may ask it to [`ListTools`], answered with every sheet as [`Sheets`], or [`Subscribe`], to be sent the
/// `Sheets` as they stand and again after each change. A [`CallTool`] is asked of the worker that offered the tool,
/// due when the call is (ADR-0041), and answered with what the worker answered: a call of a revision it has changed
/// since, or of a tool it does not hold, is refused at once, and a worker that does not answer is refused saying why.
///
/// It needs no hub. Where one is wanted, `Link` subscribes to it, writes each set to the hub, and asks it for each
/// call the hub sends (ADR-0038).
#[derive(Bound)]
#[cfg_attr(feature = "host", derive(aethereal_substrate::Bootstrap))]
#[kind(name = "aether.tools")]
pub struct Tools {
    settings: ToolsSettings,
    table: Table,
    /// The revision of what it holds: raised with every change, and never reset.
    revision: u64,
    subscribers: Subscribers<(Sheets,)>,
    /// Each call asked of a worker, by the root's own number, held until the worker answers.
    calls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

/// It holds the tools an engine's own program offers.
impl Holder for Tools {}

#[actor]
impl Tools {
    fn begin(settings: ToolsSettings) -> Result<Self, Fault> {
        Ok(Self {
            settings,
            table: Table::new(),
            revision: 0,
            subscribers: Subscribers::new(),
            calls: BTreeMap::new(),
            next: 0,
        })
    }

    /// Holds the offer, when its tools fit in the table, and sends the set with them to each subscriber.
    #[request]
    fn offer(&mut self, offer: Offer, turn: &mut Turn<'_, Self>) -> Result<Offered, Fault> {
        let room = usize::try_from(self.settings.most_tools).unwrap_or(usize::MAX);
        let worker = offer.worker;
        let offered = self.table.take(offer.tools, worker, room);
        if offered == Offered::Yes {
            turn.watch(worker);
            self.changed(turn)?;
        }

        Ok(offered)
    }

    /// Replaces every tool `worker` holds with `tools`, all or none, when they fit in the table, and sends the set to
    /// each subscriber once. An empty `tools` withdraws every tool `worker` holds, sending the set only when one was
    /// held.
    #[request]
    fn replace_offer(&mut self, offer: ReplaceOffer, turn: &mut Turn<'_, Self>) -> Result<Offered, Fault> {
        let ReplaceOffer { tools, worker } = offer;
        let room = usize::try_from(self.settings.most_tools).unwrap_or(usize::MAX);
        let held = self.table.len();
        let is_empty = tools.is_empty();
        let offered = self.table.replace(tools, worker, room);
        if offered == Offered::Yes {
            if !is_empty {
                turn.watch(worker);
                self.changed(turn)?;
            } else if self.table.len() < held {
                self.changed(turn)?;
            }
        }

        Ok(offered)
    }

    /// Stops holding the tool, and sends the set without it to each subscriber.
    #[tell]
    fn withdraw(&mut self, withdraw: Withdraw, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let held = self.table.len();
        self.table.withdraw(&withdraw.tool, withdraw.worker);
        let is_changed = self.table.len() < held;
        if is_changed {
            self.changed(turn)?;
        }

        Ok(())
    }

    /// A subscriber has ended, and is dropped; or a worker has, and its tools are dropped and the set sent.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(&ended);
        let held = self.table.len();
        self.table.ended(ended.actor());
        let is_changed = self.table.len() < held;
        if is_changed {
            self.changed(turn)?;
        }

        Ok(())
    }

    #[request]
    fn list_tools(&mut self, _: ListTools) -> Result<Sheets, Fault> {
        Ok(self.sheets())
    }

    /// Adds the sender, and sends it the set as it stands: nothing, when it is subscribed already.
    #[tell]
    fn subscribe(&mut self, _: Subscribe, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sender = turn.sender();
        let Some(subscriber) = turn.cast::<(Sheets,)>(sender) else {
            turn.log(Level::Warn, "an actor that does not handle `Sheets` asked to be sent them");
            return Ok(());
        };
        let added = self.subscribers.subscribe(turn, subscriber);
        if !added {
            return Ok(());
        }
        turn.to(subscriber).send(&self.sheets())?;

        Ok(())
    }

    /// Asks the call of the worker that offered the tool, holding it until the worker answers: the ask is made in this
    /// turn, so it is due when the call is (ADR-0041). A call of a revision it has changed since is refused at once, in
    /// the turn that looks the tool up, so no tool offered since is called with bytes written for another schema; and a
    /// tool it does not hold is refused at once.
    #[request]
    fn call_tool(&mut self, call: CallTool, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let CallTool { tool, revision, input, caller } = call;
        if revision != self.revision {
            let changed = text!("the engine's tools have changed since revision {revision}: read them again");
            return Ok(Reply::Now(Called::Refused(changed)));
        }
        let Some(held) = self.table.tool(&tool) else {
            return Ok(Reply::Now(Called::Refused(text!("the engine holds no tool named {tool}"))));
        };
        let worker = held.worker;
        let (held, later) = turn.hold();
        let number = self.next;
        self.next += 1;
        turn.to(worker).ask(&Call { tool, input, caller }, &Forwarding { number })?;
        self.calls.insert(number, held);

        Ok(Reply::Later(later))
    }

    /// The worker's answer, answered to whoever called: a worker that did not answer is refused, saying why.
    #[answer]
    fn called(
        &mut self,
        (answered, Forwarding { number }): (Answered<Called>, Forwarding),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(called) => called,
            Answered::No(Unanswered::Expired) => Called::Refused(text!("the tool did not answer in time")),
            Answered::No(why) => Called::Refused(text!("the tool did not answer: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    /// Every tool it holds, as the set of its revision.
    fn sheets(&self) -> Sheets {
        Sheets { revision: self.revision, tools: self.table.sheets() }
    }

    /// What it holds has changed: the revision is raised, and the set sent to each subscriber.
    fn changed(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.revision += 1;
        turn.to(&self.subscribers).send(&self.sheets())?;

        Ok(())
    }
}
