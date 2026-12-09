//! What a module may be handed as its arguments and environment: what preview 1 hands it as NUL-ended strings, each
//! variable as `name=value`, which it can read back only when no string holds a NUL, no name is empty or holds `=`,
//! and no name is given twice (ADR-0071).

use crate::Variable;
use aethereal_data::{Str, text};
use std::collections::BTreeSet;

/// Whether `args` and `env` are what a module can be handed.
///
/// # Errors
///
/// What is wrong with the first argument or variable a module could not read back as it was given.
pub fn checked(args: &[Str], env: &[Variable]) -> Result<(), Str> {
    if let Some(argument) = args.iter().position(|argument| argument.contains('\0')) {
        return Err(text!("argument {argument} holds a NUL"));
    }
    let mut named = BTreeSet::new();
    for Variable { name, value } in env {
        // A NUL ends the string a module reads, and the first `=` ends the name it reads, so either would hand it a
        // variable other than the one given.
        let unnamed = name.is_empty();
        let cut = name.contains(['=', '\0']) || value.contains('\0');
        if unnamed || cut {
            return Err(text!("the variable {name:?} is no name and value a module reads back as given"));
        }
        if !named.insert(name) {
            return Err(text!("the variable {name:?} is given twice"));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variable(name: &'static str, value: &'static str) -> Variable {
        Variable { name: Str::from_static(name), value: Str::from_static(value) }
    }

    #[test]
    fn what_a_module_cannot_read_back_is_refused() {
        // Catches an argument or variable let through that the module would read as something else: cut at a NUL,
        // split at an `=` in its name, read with no name, or shadowed by a second of its name.
        let args = [text!("rustfmt"), text!("--edition=2024")];
        assert!(checked(&args, &[variable("RUST_LOG", "a=b"), variable("HOME", "")]).is_ok());
        assert!(checked(&[], &[]).is_ok());
        assert!(checked(&[text!("a\0b")], &[]).is_err());
        assert!(checked(&[], &[variable("", "value")]).is_err());
        assert!(checked(&[], &[variable("A=B", "value")]).is_err());
        assert!(checked(&[], &[variable("NAME", "a\0b")]).is_err());
        assert!(checked(&[], &[variable("NAME", "one"), variable("NAME", "two")]).is_err());
    }
}
