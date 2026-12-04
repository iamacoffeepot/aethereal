//! The clipboard's jobs' tests: text a screen copies reaches the host's clipboard as it was put, and a paste hands back
//! what the clipboard holds.

use super::*;
use aethereal_actor::{Answered, Held, Later, Reply, Services, Turn, actor};
use aethereal_data::{Str, text};
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use core::future;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

/// A clipboard held in memory, as a host's holds the text last written to it. The clipboard is the seam under test, so
/// it keeps that text itself.
#[derive(Default)]
struct Memory {
    /// Locked because `Clipboard` is a `Send` and `Sync` service its jobs reach through `&self`, from whichever thread
    /// runs them: no actor's one mail at a time covers it.
    text: Mutex<String>,
}

impl Clipboard for Memory {
    fn read(&self) -> ClipboardReading<'_> {
        let read = self.text.lock().map_or(ClipboardRead::Unavailable, |text| ClipboardRead::Text(text.clone()));

        Box::pin(future::ready(read))
    }

    fn write(&self, text: String) -> ClipboardWriting<'_> {
        let written = self.text.lock().map_or(ClipboardWritten::Unavailable, |mut held| {
            *held = text;
            ClipboardWritten::Written
        });

        Box::pin(future::ready(written))
    }
}

/// Asks the copier to copy `text`, answered with what its copy came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.copy_text")]
struct CopyText {
    text: Str,
}

/// Asks the copier to paste, answered with what its paste came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.paste_text")]
struct PasteText;

/// What a copier's job is run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.clipping")]
struct Clipping;

/// An actor that copies and pastes as a screen does, through the clipboard's jobs, and answers each ask with what its
/// job answered: the asks it holds, each in the order asked, as its jobs answer in that order.
#[derive(Bound)]
#[kind(name = "aether.test.copier")]
struct Copier {
    copying: VecDeque<Held<Copied>>,
    pasting: VecDeque<Held<Pasted>>,
}

#[actor]
impl Copier {
    fn begin(_: Clipping) -> Result<Self, Fault> {
        Ok(Self { copying: VecDeque::new(), pasting: VecDeque::new() })
    }

    /// Puts the text as text, as a screen puts what it copies, and writes it to the clipboard.
    #[request]
    fn copy(&mut self, CopyText { text }: CopyText, turn: &mut Turn<'_, Self>) -> Result<Reply<Copied>, Fault> {
        let text = turn
            .put_utf8_owned(String::from(text.as_str()))
            .map_err(|_| Fault::new(&Unput).unwrap_or_else(Fault::from))?;
        turn.run(&WriteClipboard { text }, &Clipping)?;
        let (held, later): (Held<Copied>, Later<Copied>) = turn.hold();
        self.copying.push_back(held);

        Ok(Reply::Later(later))
    }

    /// Reads the clipboard.
    #[request]
    fn paste(&mut self, _: PasteText, turn: &mut Turn<'_, Self>) -> Result<Reply<Pasted>, Fault> {
        turn.run(&ReadClipboard, &Clipping)?;
        let (held, later): (Held<Pasted>, Later<Pasted>) = turn.hold();
        self.pasting.push_back(held);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn copied(&mut self, (copied, _): (Answered<Copied>, Clipping), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (Some(held), Answered::Yes(copied)) = (self.copying.pop_front(), copied) else {
            return Ok(());
        };
        turn.answer(held, &copied)?;

        Ok(())
    }

    #[answer]
    fn pasted(&mut self, (pasted, _): (Answered<Pasted>, Clipping), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (Some(held), Answered::Yes(pasted)) = (self.pasting.pop_front(), pasted) else {
            return Ok(());
        };
        turn.answer(held, &pasted)?;

        Ok(())
    }
}

/// The copier's text was not put.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.unput")]
struct Unput;

/// A harness over an engine whose jobs reach a clipboard held in memory, with a copier.
fn copier() -> Result<Harness<Bench>, Unheard> {
    let services = Services::none().with::<dyn Clipboard>(Arc::new(Memory::default()));
    let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
    let engine = Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 20, 0)
        .with_jobs(jobs)
        .with_cycle::<()>()
        .add_root::<Copier>(&(), Clipping)?
        .ready();

    Harness::bare(engine)
}

#[test]
fn text_copied_reaches_the_clipboard_as_it_was_put_and_is_pasted_back_whole() -> Result<(), Unheard> {
    // Catches a copy's text read in its job as other than the text the screen put, as a blob of text: empty, cut
    // short, or its characters past ASCII replaced; and a paste that hands back other than what the clipboard holds.
    let mut harness = copier()?;
    let actor = harness.root::<Copier>();
    for text in [text!("w"), text!("past thirty bytes, and past ASCII: 日本語")] {
        let copied = harness.ask(actor, &CopyText { text: text.clone() })?;
        assert_eq!(harness.answer(copied)?, Answered::Yes(Copied::Copied));
        let pasted = harness.ask(actor, &PasteText)?;
        let Answered::Yes(Pasted::Text { text: blob }) = harness.answer(pasted)? else {
            panic!("the clipboard holds the text copied");
        };
        assert_eq!(harness.read(&blob), Some(text.as_bytes()));
    }

    Ok(())
}
