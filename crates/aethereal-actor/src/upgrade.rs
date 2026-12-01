//! A guest actor that moves onto its kind's new code: what it answers when it is asked, how it builds its state from
//! the one its old code left, and what the engine reaches of its host to ask it and move it with its group (ADR-0054).

use crate::{Actor, Portability, Portable, TakeOverError};
#[cfg(feature = "std")]
use crate::{BlobId, BlobType, Bytes, Fault, Instances, Seated};
#[cfg(feature = "std")]
use alloc::boxed::Box;
#[cfg(feature = "std")]
use alloc::string::String;
#[cfg(feature = "std")]
use alloc::vec::Vec;
#[cfg(feature = "std")]
use core::any::Any;

/// An actor type a guest's module makes, which says when it moves onto its kind's head and how it builds its state
/// from the state its old code left (ADR-0054).
///
/// `guest!` requires it of every type it lists, so a guest that does not say how
/// it moves does not build. A native actor does not implement it: a native kind's
/// code is the program's own, and moves only with a rebuild (ADR-0009).
///
/// ```
/// use aethereal_actor::{Portable, TakeOverError, Upgrade, Upgrades};
/// # use aethereal_actor::{Anywhere, Fault, Portability, actor};
/// # use aethereal_data::{Bound, Plain};
/// # #[derive(Plain)]
/// # #[kind(name = "doc.hud_config")]
/// # struct HudConfig;
/// # #[derive(Bound, Portability)]
/// # #[kind(name = "doc.hud")]
/// # struct Hud { health: f32, saving: bool, show_cooldowns: bool }
/// # #[actor(parent = Anywhere)]
/// # impl Hud {
/// #     fn begin(_: HudConfig) -> Result<Self, Fault> {
/// #         Ok(Self { health: 100.0, saving: false, show_cooldowns: false })
/// #     }
/// # }
///
/// impl Upgrades for Hud {
///     // A hud in the middle of a save waits for it to finish.
///     fn upgrade(&self) -> Upgrade {
///         if self.saving { Upgrade::Later } else { Upgrade::Now }
///     }
///
///     fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
///         let Some(health) = old.form.health? else { return Err(TakeOverError::missing("health")) };
///
///         Ok(Self { health, saving: false, show_cooldowns: old.form.show_cooldowns?.unwrap_or(false) })
///     }
/// }
/// ```
pub trait Upgrades: Actor + Portability {
    /// Asked between steps while the actor is behind its kind's head, with the rest of its publish's group, in a call of
    /// its own. It takes `&self`, so deciding changes nothing.
    fn upgrade(&self) -> Upgrade;

    /// Builds this version's state from the state the actor had, read by field name into its portable form. Called
    /// only when the old and new kinds' layouts differ: a state of the same kind is taken in as it is.
    ///
    /// # Errors
    ///
    /// Why it cannot: the actor's group then stays on its old code, parked until one of its heads moves again. Unless
    /// it is written, [`TakeOverError::Unwritten`].
    fn take_over(_old: Portable<Self>) -> Result<Self, TakeOverError> {
        Err(TakeOverError::Unwritten)
    }
}

/// What an actor behind its kind's head answers when it is asked whether to move (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upgrade {
    /// It moves with its group, once every guest of the group answers `Now`.
    Now,
    /// Not yet: its group stays on its old code, and is asked again after the next step.
    Later,
}

/// What the engine reaches of an actor whose code moves, a guest's, to move it with its publish's group between
/// steps, in the part it sits in, whose instances each call is lent (ADR-0054). Every call is made where the engine
/// holds every part, so no turn of the actor runs between them.
///
/// A move is made in two calls, so a group moves whole or not at all: [`Self::stage`] takes the actor's state out of
/// its old code and into its new code's instance, and leaves it running its old code; once every guest of the group
/// is staged, each is handed back its [`Staged`] move, to [`Self::commit`], or, when one was not staged, to
/// [`Self::unstage`].
#[cfg(feature = "std")]
pub trait Moving {
    /// Whether it runs other code than `head`, the blob of its kind's head, and can still be run: an actor of an
    /// instance a trap dropped runs nothing more (ADR-0015).
    fn is_behind(&self, head: BlobId, instances: &mut Instances) -> bool;

    /// What it answers, asked in a call of its own whether to move.
    ///
    /// # Errors
    ///
    /// The call broke the instance of its code: it ends, with every other actor of the instance.
    fn ask(&mut self, instances: &mut Instances) -> Result<Upgrade, Broken>;

    /// Takes its state out of the code it runs and into the instance of `head`, its kind's head, in its part, made
    /// there when the part has none: as it is, when the old and new kinds are the same, or through its new type's
    /// `take_over` when their layouts differ. It runs its old code, from the state taken out, until its move is
    /// committed.
    ///
    /// # Errors
    ///
    /// Why it was not staged: it runs its old code, with the state it had.
    fn stage(&mut self, head: &Bytes, instances: &mut Instances) -> Result<Staged, Unstaged>;

    /// Makes `staged`, its own move, its: it runs the new code from now on, its path, watchers and references as they
    /// were.
    fn commit(&mut self, staged: Staged, instances: &mut Instances);

    /// Undoes `staged`, its own move, as another guest of its group was not staged: its new state is dropped from the
    /// new code's instance, and it runs its old code.
    fn unstage(&mut self, staged: Staged, instances: &mut Instances);
}

/// A guest's move taken as far as its new code's instance, which its host makes the guest's or undoes once every guest
/// of its group has come as far (ADR-0054).
#[cfg(feature = "std")]
pub struct Staged {
    /// The new code: the head's blob, and its type of the actor's kind.
    made: &'static BlobType,
    /// The fields of the new state the old state had none of, which the new code worked out.
    absent: Vec<String>,
    /// What the host keeps of the move, which only the host that staged it reads.
    host: Box<dyn Any + Send>,
}

/// Why a guest's move was not staged (ADR-0054).
#[cfg(feature = "std")]
#[derive(Debug)]
pub enum Unstaged {
    /// Its new code did not take its state, for `reason`: its group is parked. Each of `ended` ended as the new code's
    /// instance broke taking it over: the actors that lived there (ADR-0015).
    Refused { reason: String, ended: Vec<(Seated, Fault)> },
    /// A call into the instance of its old code broke as its state was taken out.
    Broke(Broken),
}

/// A call into an instance of a guest's code that broke as the engine asked it whether to move or moved it: each actor
/// that ends with the instance, the guest among them, and why (ADR-0015).
#[cfg(feature = "std")]
#[derive(Debug)]
pub struct Broken {
    pub ended: Vec<(Seated, Fault)>,
}

#[cfg(feature = "std")]
impl Staged {
    /// A move onto the code `made` names, whose new state lacked the fields `absent` names, with what the host keeps
    /// of it.
    #[must_use]
    pub fn new(made: &'static BlobType, absent: Vec<String>, host: Box<dyn Any + Send>) -> Self {
        Self { made, absent, host }
    }

    /// The new code: the head's blob, and its type of the actor's kind.
    #[must_use]
    pub const fn made(&self) -> &'static BlobType {
        self.made
    }

    /// The fields of the new state the old state had none of.
    #[must_use]
    pub fn absent(&self) -> &[String] {
        &self.absent
    }

    /// What the host keeps of the move.
    #[must_use]
    pub fn into_host(self) -> Box<dyn Any + Send> {
        self.host
    }
}
