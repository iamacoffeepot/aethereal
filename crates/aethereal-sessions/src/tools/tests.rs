//! The sessions' tools' tests: every sheet they offer is one a holder takes, and what `new_session` is called with is
//! what the capability is asked.

use super::{NEW_SESSION, Order, SessionsTools, order};
use crate::{Effort, NewSession};
use aethereal_data::{Budget, text};
use aethereal_tools::{CommandLine, Tool, ToolSheet, unfit_sheets};
use core::error::Error;

/// The sheet of `new_session`.
fn new_session_sheet() -> Result<ToolSheet, Box<dyn Error>> {
    let sheets = SessionsTools::sheets();
    let sheet = sheets.into_iter().find(|sheet| sheet.name == NEW_SESSION).ok_or("no `new_session` sheet")?;

    Ok(sheet)
}

/// What the capability is asked by a call of `new_session` whose input is the JSON `json`, as the hub reads it.
fn asked(json: &str) -> Result<NewSession, Box<dyn Error>> {
    let sheet = new_session_sheet()?;
    let input = sheet.input.bytes_of(json, &mut Budget::new(1 << 16))?;
    let Ok(Order::New(new)) = order(NEW_SESSION, &input) else {
        return Err("`new_session` does not ask for a new session".into());
    };

    Ok(new)
}

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
    // `list_sessions` is bounded by the hub's `most_sessions` setting (`read_session` is checked directly).
    assert_eq!(unfit_sheets(&SessionsTools::sheets(), &["list_sessions"]), []);
}

#[test]
fn new_session_asks_for_the_effort_it_is_called_with_and_none_when_it_names_none() -> Result<(), Box<dyn Error>> {
    // Catches an effort left out of what the capability is asked, so the session spends the settings'; a call that
    // names none refused, so every caller must name one; and a level Claude Code does not take let through to it.
    let named = |effort| NewSession { name: text!("a"), effort };
    assert_eq!(asked(r#"{"name":"a"}"#)?, named(None));
    assert_eq!(asked(r#"{"name":"a","effort":"Xhigh"}"#)?, named(Some(Effort::Xhigh)));
    assert!(asked(r#"{"name":"a","effort":"Highest"}"#).is_err());

    Ok(())
}

#[test]
fn new_session_s_command_line_names_the_effort_as_claude_code_spells_it() -> Result<(), Box<dyn Error>> {
    // Catches a command line that spells a level otherwise than Claude Code does, `x-high` for `xhigh`, and one that
    // lets a level through that Claude Code does not take.
    let sheet = new_session_sheet()?;
    let line = CommandLine::of(&sheet)?;
    let words = |typed: &[&str]| -> Vec<String> { typed.iter().copied().map(String::from).collect() };
    let json = line.read(&words(&["a", "--effort", "xhigh"]))?;
    assert_eq!(asked(json.as_str())?, NewSession { name: text!("a"), effort: Some(Effort::Xhigh) });
    assert!(line.read(&words(&["a", "--effort", "highest"])).is_err());

    Ok(())
}
