//! What a view's or a reactor's module runs on inside its instance: its one view or reaction, the inbox its host
//! writes into, and the outbox it answers from (ADR-0065, §5).
//!
//! [`ViewGuest`] and [`ReactorGuest`] are a module's state, driven by bytes, so they are the same code a test drives
//! natively. With the `guest` feature, one is kept for the module's life, and the exports [`views!`](crate::views) and
//! [`reactors!`](crate::reactors) write call it.

use crate::section::reactor::DeclaredReactor;
use crate::section::view::DeclaredView;
use crate::wire::{
    ReactorResume, ReactorStart, ReactorStep, ViewFoldResume, ViewFoldStep, ViewOpened, ViewQueryReply,
    ViewRestoreReply, ViewSnapshotReply,
};
use crate::{ReactorRun, ViewName, ViewRun};
use aethereal_data::{Budget, Plain, from_bytes, to_bytes};
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use aethereal_mobius_journal::{Entry, Seq};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The buffers a module's host writes into and reads from.
struct Mailbox {
    inbox: Vec<u8>,
    outbox: Vec<u8>,
}

impl Mailbox {
    /// Empty buffers.
    const fn new() -> Self {
        Self { inbox: Vec::new(), outbox: Vec::new() }
    }

    /// The inbox, made `len` bytes long, for the host to write what it hands in next.
    fn inbox(&mut self, len: usize) -> &mut [u8] {
        self.inbox.resize(len, 0);
        &mut self.inbox
    }

    /// The inbox's first `len` bytes, or why it holds fewer.
    fn received(&self, len: usize) -> Result<&[u8], String> {
        self.inbox.get(..len).ok_or_else(|| format!("the inbox holds fewer than {len} bytes"))
    }

    /// The `T` the inbox's first `len` bytes hold, or why they do not.
    fn read<T: Plain>(&self, len: usize) -> Result<T, String> {
        from_bytes(self.received(len)?, &mut Budget::new(len.saturating_mul(BYTES_PER_WRITTEN)))
            .map_err(|error| format!("what was handed in does not read: {error}"))
    }

    /// The outbox, holding `value`'s plain bytes: empty when they do not encode, which its host refuses.
    fn answer<T: Plain>(&mut self, value: &T) -> &[u8] {
        self.outbox = to_bytes(value).unwrap_or_default();
        &self.outbox
    }
}

/// A view module's state: its one view, once opened, and the buffers its host writes into and reads from (ADR-0065).
pub struct ViewGuest {
    mailbox: Mailbox,
    view: Opened,
}

/// Whether a view module has opened its view.
enum Opened {
    /// None is open yet.
    Unopened,
    /// The view, open.
    View(ViewRun),
}

impl ViewGuest {
    /// No view open, and empty buffers.
    #[must_use]
    pub const fn new() -> Self {
        Self { mailbox: Mailbox::new(), view: Opened::Unopened }
    }

    /// The inbox, made `len` bytes long, for the host to write what it hands in next.
    pub fn inbox(&mut self, len: usize) -> &mut [u8] {
        self.mailbox.inbox(len)
    }

    /// Opens the view of `views` the [`ViewName`] in the inbox's first `len` bytes names, in place of any open, and
    /// answers with the plain bytes of [`ViewOpened`].
    pub fn init(&mut self, views: &[&DeclaredView], len: usize) -> &[u8] {
        let opened = self.mailbox.read::<ViewName>(len).and_then(|name| {
            let view = views.iter().find(|view| view.name() == name);
            view.map(|view| view.open()).ok_or_else(|| format!("the bundle has no view {name}"))
        });
        let reply = match opened {
            Ok(view) => {
                self.view = Opened::View(view);
                ViewOpened::Ready
            }
            Err(detail) => ViewOpened::Fault(detail),
        };

        self.mailbox.answer(&reply)
    }

    /// Folds the entries in the inbox's first `len` bytes into the open view, and answers with the plain bytes of its
    /// first [`ViewFoldStep`].
    pub fn fold(&mut self, len: usize) -> &[u8] {
        let step = match (&mut self.view, self.mailbox.read::<Vec<Entry>>(len)) {
            (Opened::View(view), Ok(entries)) => view.fold_batch(entries),
            (Opened::View(_), Err(detail)) => ViewFoldStep::Fault { entry: Seq::ZERO, detail },
            (Opened::Unopened, _) => unopened(),
        };

        self.mailbox.answer(&step)
    }

    /// Resumes the open view's fold with the [`ViewFoldResume`] in the inbox's first `len` bytes, and answers with the
    /// plain bytes of its next [`ViewFoldStep`].
    pub fn resume(&mut self, len: usize) -> &[u8] {
        let step = match (&mut self.view, self.mailbox.read::<ViewFoldResume>(len)) {
            (Opened::View(view), Ok(input)) => view.resume(input),
            (Opened::View(_), Err(detail)) => ViewFoldStep::Fault { entry: Seq::ZERO, detail },
            (Opened::Unopened, _) => unopened(),
        };

        self.mailbox.answer(&step)
    }

    /// Answers the query whose plain bytes are the inbox's first `len` bytes from the open view, with the plain bytes
    /// of its [`ViewQueryReply`].
    pub fn query(&mut self, len: usize) -> &[u8] {
        let reply = match (&self.view, self.mailbox.received(len)) {
            (Opened::View(view), Ok(query)) => view.query(query),
            (Opened::View(_), Err(detail)) => ViewQueryReply::Fault(detail),
            (Opened::Unopened, _) => ViewQueryReply::Fault(String::from("no view is open")),
        };

        self.mailbox.answer(&reply)
    }

    /// Captures the open view's materialized state as opaque bytes, answering with the plain bytes of
    /// [`ViewSnapshotReply`].
    pub fn snapshot(&mut self) -> &[u8] {
        let reply = match &self.view {
            Opened::View(view) => view.snapshot().map_or(ViewSnapshotReply::Unavailable, ViewSnapshotReply::Snapshot),
            Opened::Unopened => ViewSnapshotReply::Unavailable,
        };

        self.mailbox.answer(&reply)
    }

    /// Restores the open view's state from the raw snapshot bytes in the inbox's first `len` bytes, answering with the
    /// plain bytes of [`ViewRestoreReply`].
    pub fn restore(&mut self, len: usize) -> &[u8] {
        let Opened::View(view) = &mut self.view else {
            return self.mailbox.answer(&ViewRestoreReply::Fault(String::from("no view is open")));
        };
        let bytes = match self.mailbox.received(len) {
            Ok(bytes) => bytes,
            Err(detail) => return self.mailbox.answer(&ViewRestoreReply::Fault(detail)),
        };
        let reply = match view.restore(bytes) {
            Ok(()) => ViewRestoreReply::Restored,
            Err(error) => ViewRestoreReply::Fault(String::from(error.detail())),
        };

        self.mailbox.answer(&reply)
    }
}

impl Default for ViewGuest {
    fn default() -> Self {
        Self::new()
    }
}

/// The step that refuses a fold because no view is open.
fn unopened() -> ViewFoldStep {
    ViewFoldStep::Fault { entry: Seq::ZERO, detail: String::from("no view is open") }
}

/// A reactor module's state: its one reaction, and the buffers its host writes into and reads from (ADR-0065).
pub struct ReactorGuest {
    mailbox: Mailbox,
    run: ReactorRun,
}

impl ReactorGuest {
    /// No reaction, and empty buffers.
    #[must_use]
    pub const fn new() -> Self {
        Self { mailbox: Mailbox::new(), run: ReactorRun::new() }
    }

    /// The inbox, made `len` bytes long, for the host to write what it hands in next.
    pub fn inbox(&mut self, len: usize) -> &mut [u8] {
        self.mailbox.inbox(len)
    }

    /// Starts the reaction the [`ReactorStart`] in the inbox's first `len` bytes asks for, of one of `reactors`, and
    /// answers with the plain bytes of its first [`ReactorStep`].
    pub fn start(&mut self, reactors: &[&DeclaredReactor], len: usize) -> &[u8] {
        let step = match self.mailbox.read::<ReactorStart>(len) {
            Ok(ReactorStart { name, entry, config }) => match reactors.iter().find(|reactor| reactor.name() == name) {
                Some(reactor) => match config {
                    None => reactor.start(&mut self.run, entry),
                    Some(bytes) => reactor.start_configured(&mut self.run, entry, &bytes),
                },
                None => ReactorStep::Fault(format!("the bundle has no reactor {name}")),
            },
            Err(detail) => ReactorStep::Fault(detail),
        };

        self.mailbox.answer(&step)
    }

    /// Resumes the reaction with the [`ReactorResume`] in the inbox's first `len` bytes, and answers with the plain
    /// bytes of its next [`ReactorStep`].
    pub fn resume(&mut self, len: usize) -> &[u8] {
        let step = match self.mailbox.read::<ReactorResume>(len) {
            Ok(input) => self.run.resume(input),
            Err(detail) => ReactorStep::Fault(detail),
        };

        self.mailbox.answer(&step)
    }
}

impl Default for ReactorGuest {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "guest")]
mod kept {
    use super::{ReactorGuest, ViewGuest};
    use crate::section::reactor::DeclaredReactor;
    use crate::section::view::DeclaredView;
    use aethereal_mobius_program::guest::{address, packed};
    use core::cell::RefCell;

    std::thread_local! {
        /// A view module's state, for its life: a module runs on the one thread its host calls it on.
        static VIEW: RefCell<ViewGuest> = const { RefCell::new(ViewGuest::new()) };

        /// A reactor module's state, for its life: a module runs on the one thread its host calls it on.
        static REACTOR: RefCell<ReactorGuest> = const { RefCell::new(ReactorGuest::new()) };
    }

    /// `aethereal_alloc`, in a view module: the inbox, made `len` bytes long, by its address.
    #[must_use]
    pub fn view_alloc(len: u32) -> u32 {
        VIEW.with_borrow_mut(|guest| address(guest.inbox(len as usize)))
    }

    /// `aethereal_view_init`: opens one of `views` from the inbox, and answers with where its reply lies.
    #[must_use]
    pub fn view_init(views: &[&DeclaredView], len: u32) -> u64 {
        VIEW.with_borrow_mut(|guest| packed(guest.init(views, len as usize)))
    }

    /// `aethereal_view_fold`: folds the entries in the inbox, and answers with where the fold's first step lies.
    #[must_use]
    pub fn view_fold(len: u32) -> u64 {
        VIEW.with_borrow_mut(|guest| packed(guest.fold(len as usize)))
    }

    /// `aethereal_view_resume`: resumes the fold from the inbox, and answers with where its next step lies.
    #[must_use]
    pub fn view_resume(len: u32) -> u64 {
        VIEW.with_borrow_mut(|guest| packed(guest.resume(len as usize)))
    }

    /// `aethereal_view_query`: answers the query in the inbox, and answers with where the reply lies.
    #[must_use]
    pub fn view_query(len: u32) -> u64 {
        VIEW.with_borrow_mut(|guest| packed(guest.query(len as usize)))
    }

    /// `aethereal_view_snapshot`: captures the open view's snapshot, and answers with where its reply lies.
    #[must_use]
    pub fn view_snapshot() -> u64 {
        VIEW.with_borrow_mut(|guest| packed(guest.snapshot()))
    }

    /// `aethereal_view_restore`: restores the open view from the snapshot bytes in the inbox, and answers with where
    /// its reply lies.
    #[must_use]
    pub fn view_restore(len: u32) -> u64 {
        VIEW.with_borrow_mut(|guest| packed(guest.restore(len as usize)))
    }

    /// `aethereal_alloc`, in a reactor module: the inbox, made `len` bytes long, by its address.
    #[must_use]
    pub fn reactor_alloc(len: u32) -> u32 {
        REACTOR.with_borrow_mut(|guest| address(guest.inbox(len as usize)))
    }

    /// `aethereal_react_start`: starts a reaction of one of `reactors` from the inbox, and answers with where its first
    /// step lies.
    #[must_use]
    pub fn react_start(reactors: &[&DeclaredReactor], len: u32) -> u64 {
        REACTOR.with_borrow_mut(|guest| packed(guest.start(reactors, len as usize)))
    }

    /// `aethereal_react_resume`: resumes the reaction from the inbox, and answers with where its next step lies.
    #[must_use]
    pub fn react_resume(len: u32) -> u64 {
        REACTOR.with_borrow_mut(|guest| packed(guest.resume(len as usize)))
    }
}

#[cfg(feature = "guest")]
pub use kept::{
    react_resume, react_start, reactor_alloc, view_alloc, view_fold, view_init, view_query, view_restore, view_resume,
    view_snapshot,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Echo, Note, Notes, Posted, Tally, Totals, entry, plain, staged};
    use crate::{Reactor, ReactorName, View, ViewQueryReply};
    use aethereal_mobius_journal::Cause;
    use alloc::vec;

    const VIEWS: &[&DeclaredView] = &[&DeclaredView::of::<Tally>()];
    const REACTORS: &[&DeclaredReactor] = &[&DeclaredReactor::of::<Echo>()];

    /// What the host hands a guest: the inbox made the length of `bytes`, and those written in.
    fn hand_in(inbox: &mut [u8], bytes: &[u8]) {
        inbox.copy_from_slice(bytes);
    }

    /// The `T` `bytes` hold.
    fn read<T: Plain>(bytes: &[u8]) -> T {
        let Ok(value) = from_bytes(bytes, &mut Budget::new(1 << 16)) else {
            panic!("an answer reads back")
        };
        value
    }

    #[test]
    fn a_view_guest_opens_the_view_it_names_then_folds_and_answers() {
        // Catches a guest that folds or answers before a view is open, opens a view the bundle lacks, or reads another
        // length of the inbox than the host wrote.
        let mut guest = ViewGuest::new();
        let totals = plain(&Totals);
        hand_in(guest.inbox(totals.len()), &totals);
        assert!(matches!(read::<ViewQueryReply>(guest.query(totals.len())), ViewQueryReply::Fault(_)));

        let absent = plain(&ViewName::new("absent"));
        hand_in(guest.inbox(absent.len()), &absent);
        assert!(matches!(read::<ViewOpened>(guest.init(VIEWS, absent.len())), ViewOpened::Fault(_)));
        let name = plain(&Tally::NAME);
        hand_in(guest.inbox(name.len()), &name);
        assert_eq!(read::<ViewOpened>(guest.init(VIEWS, name.len())), ViewOpened::Ready);

        let list = Notes { notes: vec![] };
        let entries = plain(&vec![entry(1, &Posted { notes: staged(&list) }, Cause::Seed)]);
        hand_in(guest.inbox(entries.len()), &entries);
        assert!(matches!(read::<ViewFoldStep>(guest.fold(entries.len())), ViewFoldStep::Read(_)));
        let answer = plain(&ViewFoldResume::Artifacts(vec![Some(plain(&list))]));
        hand_in(guest.inbox(answer.len()), &answer);
        assert_eq!(read::<ViewFoldStep>(guest.resume(answer.len())), ViewFoldStep::Done);
        hand_in(guest.inbox(totals.len()), &totals);
        assert!(matches!(read::<ViewQueryReply>(guest.query(totals.len())), ViewQueryReply::Answer { .. }));
        assert!(matches!(read::<ViewQueryReply>(guest.query(totals.len() + 1)), ViewQueryReply::Fault(_)));
    }

    #[test]
    fn a_reactor_guest_starts_the_reactor_it_names_and_refuses_one_the_bundle_lacks() {
        // Catches a start that runs the first reactor listed whatever it names, or traps rather than answering with a
        // fault.
        let mut guest = ReactorGuest::new();
        let list = Notes { notes: vec![staged(&Note { text: 1 })] };
        let post = entry(3, &Posted { notes: staged(&list) }, Cause::Seed);
        let absent = plain(&ReactorStart { name: ReactorName::new("absent"), entry: post.clone(), config: None });
        hand_in(guest.inbox(absent.len()), &absent);
        assert!(matches!(read::<ReactorStep>(guest.start(REACTORS, absent.len())), ReactorStep::Fault(_)));
        let start = plain(&ReactorStart { name: Echo::NAME, entry: post, config: None });
        hand_in(guest.inbox(start.len()), &start);
        let step = read::<ReactorStep>(guest.start(REACTORS, start.len()));
        assert_eq!(step, ReactorStep::Read(vec![staged(&list).erase()]));
    }

    #[test]
    fn a_view_guest_snapshots_and_restores_across_fresh_instances() {
        // Catches broken snapshot/restore wire framing, unopened views accepting restores, or views without snapshots
        // failing instead of reporting unavailable.
        use crate::samples::Totaled;
        use crate::{Event, ViewEnv};
        use aethereal_mobius_journal::Entry;
        use aethereal_mobius_program::{FaultError, decode};

        #[derive(Default)]
        struct Counter(u32);

        impl View for Counter {
            const NAME: ViewName = ViewName::new("counter");
            type Subscribes = (Event<Note>,);
            type Query = Totals;
            type Answer = Totaled;

            async fn fold(&mut self, entry: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
                let note: Note = decode(&entry.payload).map_err(|_| FaultError::new("bad note"))?;
                self.0 += note.text;
                Ok(())
            }

            fn query(&self, _: &Totals) -> Result<Totaled, FaultError> {
                Ok(Totaled { total: self.0, posts: 1 })
            }

            fn snapshot(&self) -> Option<Vec<u8>> {
                Some(self.0.to_le_bytes().to_vec())
            }

            fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
                let raw: [u8; 4] = bytes.try_into().map_err(|_| FaultError::new("expected 4-byte counter"))?;
                self.0 = u32::from_le_bytes(raw);
                Ok(())
            }
        }

        const SNAP_VIEWS: &[&DeclaredView] = &[&DeclaredView::of::<Counter>(), &DeclaredView::of::<Tally>()];

        // Unopened guest reports unavailable on snapshot and faults on restore.
        let mut guest = ViewGuest::new();
        assert_eq!(read::<ViewSnapshotReply>(guest.snapshot()), ViewSnapshotReply::Unavailable);
        hand_in(guest.inbox(4), &42_u32.to_le_bytes());
        assert!(matches!(read::<ViewRestoreReply>(guest.restore(4)), ViewRestoreReply::Fault(_)));

        // Non-snapshotting view reports unavailable and refuses restore.
        let tally_name = plain(&Tally::NAME);
        hand_in(guest.inbox(tally_name.len()), &tally_name);
        assert_eq!(read::<ViewOpened>(guest.init(SNAP_VIEWS, tally_name.len())), ViewOpened::Ready);
        assert_eq!(read::<ViewSnapshotReply>(guest.snapshot()), ViewSnapshotReply::Unavailable);
        hand_in(guest.inbox(4), &42_u32.to_le_bytes());
        assert!(matches!(read::<ViewRestoreReply>(guest.restore(4)), ViewRestoreReply::Fault(_)));

        // Snapshotting view captures state and restores cleanly into a fresh guest.
        let name = plain(&Counter::NAME);
        hand_in(guest.inbox(name.len()), &name);
        assert_eq!(read::<ViewOpened>(guest.init(SNAP_VIEWS, name.len())), ViewOpened::Ready);
        let entries =
            plain(&vec![entry(1, &Note { text: 17 }, Cause::Seed), entry(2, &Note { text: 25 }, Cause::Seed)]);
        hand_in(guest.inbox(entries.len()), &entries);
        assert_eq!(read::<ViewFoldStep>(guest.fold(entries.len())), ViewFoldStep::Done);
        let ViewSnapshotReply::Snapshot(bytes) = read::<ViewSnapshotReply>(guest.snapshot()) else {
            panic!("counter should produce snapshot bytes");
        };
        assert_eq!(bytes, 42_u32.to_le_bytes());

        let mut restored = ViewGuest::new();
        hand_in(restored.inbox(name.len()), &name);
        assert_eq!(read::<ViewOpened>(restored.init(SNAP_VIEWS, name.len())), ViewOpened::Ready);
        hand_in(restored.inbox(bytes.len()), &bytes);
        assert_eq!(read::<ViewRestoreReply>(restored.restore(bytes.len())), ViewRestoreReply::Restored);

        let totals = plain(&Totals);
        hand_in(restored.inbox(totals.len()), &totals);
        let ViewQueryReply::Answer { payload, .. } = read::<ViewQueryReply>(restored.query(totals.len())) else {
            panic!("restored view answers query");
        };
        assert_eq!(payload, plain(&Totaled { total: 42, posts: 1 }));

        // Corrupt bytes return Fault.
        hand_in(restored.inbox(2), &[1, 2]);
        assert!(matches!(read::<ViewRestoreReply>(restored.restore(2)), ViewRestoreReply::Fault(_)));
    }
}
