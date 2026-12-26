//! An event a widget raises: a value of its screen's event type, and the value the widget hands with it, which the
//! screen's method takes after the arguments the view copied.
//!
//! A tree holds widgets of whatever type, so what they raise is held without its screen's event type, [`Erased`], and
//! turned back into it as the screen takes it ([`Raised::typed`]). The markup builds every event of a screen's widgets
//! from the screen's own event type, so none is of another.

use crate::drag::Payload;
use aethereal_data::{Kind, Plain};
use core::any::Any;
use core::fmt::Debug;

/// A screen's event: what its markup's events compile into, one variant for each, holding the arguments the
/// view copied as it was built. Those are `Copy`, ids rather than snapshots of what may change before the click, so an
/// event is too.
pub trait Event: Debug + PartialEq + Copy + Send + 'static {}

impl<E: Debug + PartialEq + Copy + Send + 'static> Event for E {}

/// An event raised, and the value its widget hands with it: none, as a button's click; the text, as a text input's
/// change and submit; whether it is on, as a toggle's change; a number, as a slider's; which of its choices, counted
/// from zero, as tabs' change; or the payload a drag carried, as a drop's, a `drop_accepted`'s, and a `drop_outside`'s.
#[derive(Debug, Clone, PartialEq)]
pub enum Raised<E> {
    Event(E),
    Text(E, String),
    Flag(E, bool),
    Number(E, f32),
    Index(E, u32),
    /// A custom typed `Kind + Plain` payload raised by a primitive widget (read via [`EventData`](crate::EventData)).
    Data(E, Payload),
    Dropped(E, Payload),
}

impl<E: Copy> Raised<E> {
    /// The event raised, whatever its widget handed with it: what a screen's `on` matches first.
    #[must_use]
    pub const fn event(&self) -> E {
        match self {
            Self::Event(event)
            | Self::Text(event, _)
            | Self::Flag(event, _)
            | Self::Number(event, _)
            | Self::Index(event, _)
            | Self::Data(event, _)
            | Self::Dropped(event, _) => *event,
        }
    }
}

impl<E> Raised<E> {
    /// It, raising `event` in place of its own, with the same hand: what a screen hands a part it holds, its own
    /// event's variant for the part unwrapped to the part's event inside it.
    #[must_use]
    pub fn with_event<F>(self, event: F) -> Raised<F> {
        match self {
            Self::Event(_) => Raised::Event(event),
            Self::Text(_, text) => Raised::Text(event, text),
            Self::Flag(_, on) => Raised::Flag(event, on),
            Self::Number(_, value) => Raised::Number(event, value),
            Self::Index(_, index) => Raised::Index(event, index),
            Self::Data(_, payload) => Raised::Data(event, payload),
            Self::Dropped(_, payload) => Raised::Dropped(event, payload),
        }
    }

    /// Raises `event` carrying a typed `Kind + Plain` value, avoiding stringly-typed widget protocols.
    #[must_use]
    pub fn data<T: Kind + Plain>(event: E, value: &T) -> Self {
        Self::Data(event, Payload::from_plain(value))
    }
}

/// A screen's event, held without its type.
#[derive(Debug)]
pub struct Erased(Box<dyn Any + Send>);

/// Erases `raised`'s event type into [`Erased`]: used by `widget!` composites relaying parameterized `raises` events.
#[doc(hidden)]
pub fn erase_raised<E: Event>(raised: Raised<E>) -> Raised<Erased> {
    raised.erase()
}

impl<E: Event> Raised<E> {
    /// It, its event held without its type.
    pub(crate) fn erase(self) -> Raised<Erased> {
        let erased = |event: E| Erased(Box::new(event));
        match self {
            Self::Event(event) => Raised::Event(erased(event)),
            Self::Text(event, text) => Raised::Text(erased(event), text),
            Self::Flag(event, on) => Raised::Flag(erased(event), on),
            Self::Number(event, value) => Raised::Number(erased(event), value),
            Self::Index(event, index) => Raised::Index(erased(event), index),
            Self::Data(event, payload) => Raised::Data(erased(event), payload),
            Self::Dropped(event, payload) => Raised::Dropped(erased(event), payload),
        }
    }
}

impl Raised<Erased> {
    /// It, its event of the type `E`.
    ///
    /// # Errors
    ///
    /// It, as it was, when its event is not an `E`: one a widget of another screen's events raised.
    pub fn typed<E: Event>(self) -> Result<Raised<E>, Self> {
        match self {
            Self::Event(event) => event.typed().map(Raised::Event).map_err(Self::Event),
            Self::Text(event, text) => match event.typed() {
                Ok(event) => Ok(Raised::Text(event, text)),
                Err(event) => Err(Self::Text(event, text)),
            },
            Self::Flag(event, on) => event.typed().map(|event| Raised::Flag(event, on)).map_err(|e| Self::Flag(e, on)),
            Self::Number(event, value) => {
                event.typed().map(|event| Raised::Number(event, value)).map_err(|e| Self::Number(e, value))
            }
            Self::Index(event, index) => {
                event.typed().map(|event| Raised::Index(event, index)).map_err(|e| Self::Index(e, index))
            }
            Self::Data(event, payload) => match event.typed() {
                Ok(event) => Ok(Raised::Data(event, payload)),
                Err(event) => Err(Self::Data(event, payload)),
            },
            Self::Dropped(event, payload) => match event.typed() {
                Ok(event) => Ok(Raised::Dropped(event, payload)),
                Err(event) => Err(Self::Dropped(event, payload)),
            },
        }
    }
}

impl Erased {
    /// The event, of the type `E`.
    fn typed<E: Event>(self) -> Result<E, Self> {
        match self.0.downcast::<E>() {
            Ok(event) => Ok(*event),
            Err(other) => Err(Self(other)),
        }
    }
}
