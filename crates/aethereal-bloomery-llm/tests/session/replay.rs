//! The session view rebuilt from the log alone, as a host restarting replays it.

use crate::harness::{Engine, replayed};
use crate::programs::{Editor, Scribe};
use crate::{Opening, completions, prompt, session_id};
use aethereal_bloomery_journal::{Batch, Cause};
use aethereal_bloomery_llm::SessionQuery;
use aethereal_substrate::harness::Unheard;

#[test]
fn concurrent_sessions_complete_and_a_view_replayed_from_the_log_answers_the_same() -> Result<(), Unheard> {
    // Catches a request bound to another session's call when two sessions dispatch at once, and a fold that depends on
    // anything but the log, so a restarted host answers other than the live view did.
    let mut engine = Engine::new()?;
    let mut batch = Batch::new();
    let (editor, _) = Opening::of(&[("notes.txt", "draft")]).stage::<Editor>("editor", &mut batch);
    let (scribe, _) = Opening::of(&[]).stage::<Scribe>("scribe", &mut batch);
    for event in [editor, scribe] {
        assert_eq!(batch.event(&event, Cause::Seed), Ok(()));
    }
    for event in [prompt("editor", "Rewrite the notes."), prompt("scribe", "hello")] {
        assert_eq!(batch.event(&event, Cause::Seed), Ok(()));
    }
    engine.commit(&batch)?;

    let edited = completions(&mut engine, "editor")?;
    let scribed = completions(&mut engine, "scribe")?;
    let [edited] = edited.as_slice() else {
        panic!("the editor's prompt ends once, not {edited:?}");
    };
    let [scribed] = scribed.as_slice() else {
        panic!("the scribe's prompt ends once, not {scribed:?}");
    };
    assert!(edited.assistant_text.ends_with(r#"{"path":"notes.txt","text":"rewritten"}"#));
    assert_eq!(scribed.assistant_text.as_str(), "3 messages");

    let log = engine.log()?;
    for name in ["editor", "scribe"] {
        for query in [SessionQuery::BySession(session_id(name)), SessionQuery::Metrics(session_id(name))] {
            assert_eq!(replayed(&log, &query), engine.ask_bytes(&query)?, "{query:?}");
        }
    }

    Ok(())
}
