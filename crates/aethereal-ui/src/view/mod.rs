//! What a screen is written as (ADR-0056: A screen is an actor; Events call the screen's methods; Focus and keys): the
//! [`View`] its markup compiles into, and the [`Controls`] written by hand beside the methods its events call. The
//! handlers [`screen!`](crate::screen!) writes read both, and take in what input leaves with [`take_in`].
//!
//! ```text
//! inventory.rs: view! ── macro ───> impl View for Inventory { type Event = InventoryEvent; fn view; fn on }
//! inventory.rs  ── by hand ───────> impl Controls for Inventory { type Sends; const HOTKEYS; fn key }
//!                                   fn equip(&mut self, turn, item: ItemId) -> Result<(), Fault>   (what `on` calls)
//! ```

mod method;
mod subview;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use method::{EventArg, EventData, Handed, Method, assert_handed, ended, handed, output, plain};
pub use subview::{Subview, SubviewNode};

use crate::child::Unfocus;
use crate::drag::{Dropped, Drops};
use crate::input::{Event, First, Key, Raised};
use crate::screen::{Clipping, Copying, Heard, ImeAsked, Pasting};
use crate::tree::Tree;
use aethereal_actor::{Actor, Answer, Answered, DependsOn, Fault, Guard, Level, Receives, Slept, Turn, path};
use aethereal_window::{Copied, ImeAllowed, Pasted, ReadClipboard, Windows, WriteClipboard};

/// What a screen writes by hand beside the methods its events call: what those methods and its `key` may send, the
/// keys it hears of its own, and what it does with each.
pub trait Controls: Actor {
    /// The keys `key` handles, by their places on the keyboard (`"KeyI"`, `"Escape"`): the screen's list declares them,
    /// blocking, while no widget that types has its focus. Written beside `key`, whose `match` reads them.
    const HOTKEYS: &'static [&'static str] = &[];

    /// The keys `key` takes before the focused widget hears them, by their places on the keyboard, alone or chorded
    /// with Alt: a key that must reach the screen whatever has its focus, as a console's toggle does while its line has
    /// focus, or its Tab, which completes the line rather than moving focus, or Alt and a digit, which choose a tab
    /// while the digit alone types. The text such a key types is dropped. Listing a key here declares nothing: it
    /// reaches the screen as its list declares it, among [`Self::HOTKEYS`], or as every key while a widget that types
    /// has focus.
    const FIRST: &'static [First] = &[];

    /// Whether the screen takes every key of its window now, whatever has its focus: while it says so, its list
    /// declares every key, blocking, so none reaches what is beneath it, as a console takes every key while it is open
    /// though a press on its panel moved focus off its line. Each key then reaches the focus, if any, then the screen's
    /// `key`. Asked at each `Prepare`; a screen that never takes every key leaves it.
    fn takes_every_key(&self) -> bool {
        false
    }

    /// Takes in a key pressed that neither the focused widget nor the focus keys used: one of [`Self::HOTKEYS`], or,
    /// while a widget that types has focus, any key it passed; and each of [`Self::FIRST`], before the focus hears it.
    ///
    /// # Errors
    ///
    /// A fault when a send was not written.
    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        let _ = (turn, key);

        Ok(())
    }

    /// Called after the screen's viewport has been resized.
    ///
    /// # Errors
    ///
    /// A fault when a send was not written.
    fn resized(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = turn;

        Ok(())
    }

    /// Called when an actor-scheduled [`Sleep`](aethereal_actor::Sleep) armed with
    /// [`Tipping::ActorTimer`](crate::Tipping::ActorTimer) settles.
    ///
    /// # Errors
    ///
    /// A fault when follow-up mail or timers could not be written.
    fn timer(&mut self, turn: &mut Turn<'_, Self>, token: u64, answered: Answered<Slept>) -> Result<(), Fault> {
        let _ = (turn, token, answered);

        Ok(())
    }
}

/// What a screen's markup compiles into: the enum of its events, its view, and the call of the method each event
/// names. [`view!`](crate::view!) writes it, and nothing else in the same impl:
///
/// ```text
/// // what view! { Inventory, ui, … } in inventory.rs expands to
/// pub enum InventoryEvent {
///     Select(<Inventory as EventArg<HASH, 0>>::Type),   // ItemSlot { click => self.select(item.id) }
///     Rename(<Inventory as EventArg<HASH, 0>>::Type),   // TextInput { change => self.rename(item.id) }
/// }                                                            //   each argument's type, as #[events] declares it
///
/// impl aethereal_ui::View for Inventory {
///     type Event = InventoryEvent;
///
///     fn view(&self) -> Tree { /* the tree, each event built from the arguments copied now */ }
///
///     fn on(&mut self, turn: &mut Turn<'_, Self>, raised: Raised<InventoryEvent>) -> Result<(), Fault> {
///         match raised.event() {
///             InventoryEvent::Select(item) => Method::call(Self::select, self, turn, (item,), raised),
///             InventoryEvent::Rename(item) => Method::call(Self::rename, self, turn, (item,), raised),
///         }   // select(turn, item) on a click; rename(turn, item, text) on a change, the text its hand
///     }
/// }
/// ```
pub trait View: Controls {
    /// One variant for each event of the markup, holding the arguments the view copied as it was built.
    type Event: Event;

    /// Builds the screen's tree from the screen as it is.
    fn view(&self) -> Tree;

    /// Calls the method `raised` names, with its arguments, then the value its widget handed with it.
    ///
    /// # Errors
    ///
    /// A fault when a send of the method's was not written.
    fn on(&mut self, turn: &mut Turn<'_, Self>, raised: Raised<Self::Event>) -> Result<(), Fault>;
}

/// Logs an event that came with a value no widget hands with it, which only a tree built by hand can raise: what a
/// generated [`View::on`] answers past its own arms.
///
/// # Errors
///
/// None: it is a result as the arms beside it are.
pub fn unmatched<A, E: Event>(turn: &mut Turn<'_, A>, raised: &Raised<E>) -> Result<(), Fault> {
    turn.log(Level::Error, format!("an event came with a value its method does not take: {raised:?}"));

    Ok(())
}

/// Whether taking in a turn of input called any of the screen's methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// None: no event was raised, and no key was left for the screen.
    Nothing,
    /// One or more: what its view builds may have changed.
    Called,
}

/// Takes in `heard`, what a turn of input left, in `screen`'s handler: asks the window's input method what it said,
/// logs its lines, runs a job that writes each copy and cut to the clipboard, its text put as a blob, and one that
/// reads it for each paste, mails each drag dropped on another actor that takes drops, its payload put as a blob, and
/// mails an `Unfocus` to each child a press left; then calls
/// the method each raised event names, in the order raised, a drag's `drop_outside` last when the actor it was dropped
/// on takes no drops or its payload was not put, and then the screen's `key` with each key left for it. An event of
/// another screen's type, which no markup raises, is logged.
///
/// # Errors
///
/// A fault when a send was not written.
pub fn take_in<A, W, G>(screen: &mut A, heard: Heard, turn: &mut Turn<'_, A, G>) -> Result<Took, Fault>
where
    G: Guard<A>,
    A: View
        + DependsOn<Windows, W>
        + Receives<Answer<Pasted, Pasting>>
        + Receives<Answer<Copied, Copying>>
        + Receives<Answer<ImeAllowed, ImeAsked>>,
{
    // A copy of the selection is taken in before, where the view is built again to copy it (`screen!`).
    let Heard { mut raised, keys, imes, away, unfocused, clips, lines, .. } = heard;
    for (level, line) in lines {
        turn.log(level, line);
    }
    for allow in imes {
        turn.to(path::<Windows>(())).ask(&allow, &ImeAsked)?;
    }
    for child in unfocused {
        turn.to(child).send(&Unfocus)?;
    }
    for clip in clips {
        match clip {
            Clipping::Copy(text) => {
                let Ok(text) = turn.put_utf8_owned(text) else {
                    turn.log(Level::Error, "a copy was not written to the clipboard: its text was not put");
                    continue;
                };
                turn.run(&WriteClipboard { text }, &Copying::Copy)?;
            }
            Clipping::Cut(text, path) => {
                let Ok(text) = turn.put_utf8_owned(text) else {
                    turn.log(Level::Error, "a cut was not written to the clipboard: its text was not put");
                    continue;
                };
                turn.run(&WriteClipboard { text }, &Copying::Cut { path })?;
            }
            Clipping::Paste(path) => {
                turn.run(&ReadClipboard, &Pasting { path })?;
            }
        }
    }
    for away in away {
        let Some(target) = turn.cast::<Drops>(away.to) else {
            raised.extend(away.outside);
            continue;
        };
        let Ok(blob) = turn.put(away.payload.bytes()) else {
            turn.log(Level::Error, "a drop was not mailed: its payload was not put");
            raised.extend(away.outside);
            continue;
        };
        let dropped =
            Dropped { payload: away.payload.carried(blob), entry: away.entry, at: away.at, source: away.source };
        turn.to(target).send(&dropped)?;
    }
    let quiet = raised.is_empty() && keys.is_empty();
    let took = if quiet {
        Took::Nothing
    } else {
        Took::Called
    };
    // The screen's methods are written for a turn from any sender, whatever guard the handler that takes this in states.
    turn.unguarded(|turn| {
        for raised in raised {
            match raised.typed::<A::Event>() {
                Ok(raised) => screen.on(turn, raised)?,
                Err(other) => turn.log(Level::Error, format!("a widget raised another screen's event: {other:?}")),
            }
        }
        for key in keys {
            screen.key(turn, key)?;
        }

        Ok(took)
    })
}
