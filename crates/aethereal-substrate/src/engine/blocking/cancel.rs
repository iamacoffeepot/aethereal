//! What asks a blocking turn to stop: a flag its code reads, and a hook a host that can stop the code apart from it
//! registers, fired once as the flag is set (ADR-0072).

use aethereal_actor::Cancels;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

/// The stop of one blocking turn in flight: set by its parent's [`interrupt`](aethereal_actor::Doing::interrupt), by its
/// deadline, or by the engine as it drops (ADR-0072). Setting it twice changes nothing.
///
/// The turn's code reads the flag through [`Turn::is_cancelled`](aethereal_actor::Turn::is_cancelled), and stops where
/// it chooses: cooperatively. A host that can stop the code apart from it, as one running a guest's code can trap its
/// instance, registers that with [`Self::on_cancel`], and the token fires it once as it is set, however the two race.
pub struct CancelToken {
    /// Whether the turn has been asked to stop.
    ///
    /// An atomic rather than one-mail-at-a-time: the turn reads it on a thread of the host's crew, apart from the steps,
    /// while a parent's turn on a step's worker, or the engine between steps, sets it.
    cancelled: AtomicBool,
    /// What else stops the turn.
    ///
    /// A lock rather than one-mail-at-a-time: the host registers its hook on the crew's thread that runs the turn while
    /// the engine, or a parent's turn on a worker, fires it, and the two must agree on which of them runs it.
    hook: Mutex<Hook>,
}

/// Where a token's hook stands.
enum Hook {
    /// No host has registered one, and the token is not set.
    Unset,
    /// A host registered this, to run as the token is set.
    Set(Box<dyn FnOnce() + Send>),
    /// The token is set: a hook registered now runs at once.
    Fired,
}

impl CancelToken {
    /// A token nothing has set.
    #[must_use]
    pub fn new() -> Self {
        Self { cancelled: AtomicBool::new(false), hook: Mutex::new(Hook::Unset) }
    }

    /// Asks the turn to stop: sets the flag its code reads, then runs the hook a host registered, if any, once.
    pub fn cancel(&self) {
        let was_set = self.cancelled.swap(true, Ordering::AcqRel);
        if was_set {
            return;
        }
        let hook = mem::replace(&mut *self.hook.lock().unwrap_or_else(PoisonError::into_inner), Hook::Fired);
        if let Hook::Set(hook) = hook {
            hook();
        }
    }

    /// Whether the turn has been asked to stop.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Registers `hook`, what stops the turn's code apart from it, to run once as the token is set: at once, on this
    /// thread, when it is set already. A second hook takes the first's place, as one turn's code runs in one place.
    pub fn on_cancel(&self, hook: impl FnOnce() + Send + 'static) {
        let mut held = self.hook.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*held, Hook::Fired) {
            drop(held);
            hook();
            return;
        }
        *held = Hook::Set(Box::new(hook));
    }
}

impl Cancels for CancelToken {
    fn is_cancelled(&self) -> bool {
        Self::is_cancelled(self)
    }

    fn on_cancel(&self, hook: Box<dyn FnOnce() + Send>) {
        Self::on_cancel(self, hook);
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}
