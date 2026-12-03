use super::{Effort, Uneffortful};
use crate::sessions::settings::SessionsSettings;
use aethereal_data::Budget;
use aethereal_data::config::{Overlay, Parts};
use core::error::Error;

/// The sessions' settings as a layer setting each of `sets`, `sessions.effort=high`, leaves them.
fn configured(sets: &[&str]) -> Result<SessionsSettings, Box<dyn Error>> {
    let parts = Parts::new().with::<SessionsSettings>("sessions")?;
    let mut overlay = Overlay::new("command-line");
    for text in sets {
        overlay.set(&parts, text)?;
    }
    let mut configuration = parts.configure(&[overlay], &mut Budget::new(1 << 20))?;

    Ok(configuration.take::<SessionsSettings>("sessions")?)
}

#[test]
fn each_level_reads_back_as_claude_code_spells_it() {
    // Catches a level spelled apart from the one Claude Code's `--effort` takes, or two levels read as one.
    for effort in Effort::ALL {
        assert_eq!(effort.as_str().parse::<Effort>(), Ok(effort));
    }
    let refused = "highest".parse::<Effort>();
    assert_eq!(refused, Err(Uneffortful { text: String::from("highest") }));
}

#[test]
fn the_setting_reads_each_level_as_claude_code_spells_it_and_refuses_any_other() -> Result<(), Box<dyn Error>> {
    // Catches a level a flag names otherwise than Claude Code does, `x-high` for `xhigh`, so the word the owner reads
    // in Claude Code's help is refused; a level it does not take passed on to it; and a hub that gives an effort when
    // the owner set none, overriding Claude Code's own default.
    assert_eq!(configured(&[])?.effort, None);
    for effort in Effort::ALL {
        let set = format!("sessions.effort={}", effort.as_str());
        assert_eq!(configured(&[&set])?.effort, Some(effort), "{set}");
    }
    assert!(configured(&["sessions.effort=highest"]).is_err());

    Ok(())
}
