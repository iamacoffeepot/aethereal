//! Whether a manifest's `[target.<spec>]` table applies to a guest: a build for `wasm32-unknown-unknown`, as Cargo
//! decides it, so the planner takes a guest's dependencies and leaves its host's.

use aethereal_data::{Str, text};

/// The triple every guest is built for.
pub const GUEST_TRIPLE: &str = "wasm32-unknown-unknown";

/// How deeply `all`, `any`, and `not` nest at most in one spec.
const MOST_NESTING: usize = 16;

/// Whether the table `[target.<spec>]` applies to a build for [`GUEST_TRIPLE`]: `spec` is a triple, which must be it,
/// or `cfg(…)` of the target's own keys (`target_arch`, `target_os`, `target_family`, `target_vendor`, `target_env`,
/// `target_pointer_width`, `target_endian`, `panic`, and the bare `unix` and `windows`). A key or name it does not know
/// holds for no guest, as no flag a guest is built with sets it.
///
/// # Errors
///
/// Why `spec` does not read as a `cfg(…)` predicate.
pub fn holds(spec: &str) -> Result<bool, Str> {
    let Some(predicate) = spec.strip_prefix("cfg(").and_then(|rest| rest.strip_suffix(')')) else {
        return Ok(spec == GUEST_TRIPLE);
    };
    let mut reader = Reader { tokens: tokens(predicate)?, at: 0 };
    let holds = reader.predicate(0)?;
    if reader.at != reader.tokens.len() {
        return Err(text!("`{spec}` holds more after its predicate"));
    }

    Ok(holds)
}

/// The value the guest's target gives `key`, when it gives it one.
fn value(key: &str) -> Option<&'static str> {
    match key {
        "target_arch" => Some("wasm32"),
        "target_os" | "target_vendor" => Some("unknown"),
        "target_family" => Some("wasm"),
        "target_env" => Some(""),
        "target_pointer_width" => Some("32"),
        "target_endian" => Some("little"),
        "panic" => Some("abort"),
        _ => None,
    }
}

/// One token of a predicate.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A name: a key, or `all`, `any`, or `not`.
    Name(String),
    /// A quoted value.
    Quoted(String),
    Equals,
    Open,
    Close,
    Comma,
}

/// The tokens of `text`.
fn tokens(text: &str) -> Result<Vec<Token>, Str> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((at, char)) = chars.next() {
        match char {
            '=' => tokens.push(Token::Equals),
            '(' => tokens.push(Token::Open),
            ')' => tokens.push(Token::Close),
            ',' => tokens.push(Token::Comma),
            '"' => {
                let mut quoted = String::new();
                loop {
                    match chars.next() {
                        Some((_, '"')) => break,
                        Some((_, char)) => quoted.push(char),
                        None => return Err(text!("`{text}` leaves a quote open at {at}")),
                    }
                }
                tokens.push(Token::Quoted(quoted));
            }
            char if char.is_whitespace() => {}
            char if char.is_ascii_alphanumeric() || char == '_' => {
                let mut name = String::from(char);
                while let Some(&(_, next)) = chars.peek() {
                    if !next.is_ascii_alphanumeric() && next != '_' {
                        break;
                    }
                    name.push(next);
                    chars.next();
                }
                tokens.push(Token::Name(name));
            }
            other => return Err(text!("`{text}` holds `{other}` at {at}, which no cfg predicate does")),
        }
    }

    Ok(tokens)
}

/// Reads a predicate from its tokens.
struct Reader {
    tokens: Vec<Token>,
    at: usize,
}

impl Reader {
    /// The next token, taken.
    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;

        token
    }

    /// Takes `expected`, or says what stood in its place.
    fn expect(&mut self, expected: &Token) -> Result<(), Str> {
        match self.next() {
            Some(token) if token == *expected => Ok(()),
            other => Err(text!("a cfg predicate wants {expected:?} where it holds {other:?}")),
        }
    }

    /// Whether the predicate at the reader holds, `depth` deep in `all`, `any`, and `not`.
    fn predicate(&mut self, depth: usize) -> Result<bool, Str> {
        if depth > MOST_NESTING {
            return Err(text!("a cfg predicate nests deeper than {MOST_NESTING}"));
        }
        let Some(Token::Name(name)) = self.next() else {
            return Err(text!("a cfg predicate wants a name"));
        };

        match name.as_str() {
            "all" => Ok(self.list(depth)?.iter().all(|holds| *holds)),
            "any" => Ok(self.list(depth)?.iter().any(|holds| *holds)),
            "not" => {
                self.expect(&Token::Open)?;
                let holds = self.predicate(depth + 1)?;
                self.expect(&Token::Close)?;
                Ok(!holds)
            }
            key if self.tokens.get(self.at) == Some(&Token::Equals) => {
                self.at += 1;
                let Some(Token::Quoted(wanted)) = self.next() else {
                    return Err(text!("`{key} =` wants a quoted value"));
                };
                Ok(value(key) == Some(wanted.as_str()))
            }
            // No bare name is set for a guest: neither `unix` nor `windows`, nor a cfg only a flag would set.
            _ => Ok(false),
        }
    }

    /// Whether each predicate of a parenthesised list, `depth` deep, holds.
    fn list(&mut self, depth: usize) -> Result<Vec<bool>, Str> {
        self.expect(&Token::Open)?;
        let mut holds = Vec::new();
        if self.tokens.get(self.at) == Some(&Token::Close) {
            self.at += 1;
            return Ok(holds);
        }
        loop {
            holds.push(self.predicate(depth + 1)?);
            match self.next() {
                Some(Token::Comma) if self.tokens.get(self.at) == Some(&Token::Close) => {
                    self.at += 1;
                    return Ok(holds);
                }
                Some(Token::Comma) => {}
                Some(Token::Close) => return Ok(holds),
                other => return Err(text!("a cfg list wants `,` or `)` where it holds {other:?}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::holds;

    #[test]
    fn a_guest_takes_wasm32_tables_and_leaves_its_host_s() {
        // Catches a guest planned with a native chassis's dependencies (`cfg(not(target_arch = "wasm32"))`, as
        // Bloomery's own manifest has), or without those a table keeps for wasm32 alone.
        let cases = [
            ("cfg(not(target_arch = \"wasm32\"))", false),
            ("cfg(target_arch = \"wasm32\")", true),
            ("cfg(all(target_family = \"wasm\", target_os = \"unknown\"))", true),
            ("cfg(any(unix, windows))", false),
            ("cfg(any(unix, target_pointer_width = \"32\",))", true),
            ("cfg(all())", true),
            ("wasm32-unknown-unknown", true),
            ("x86_64-unknown-linux-gnu", false),
        ];
        for (spec, expected) in cases {
            assert_eq!(holds(spec), Ok(expected), "{spec}");
        }
    }

    #[test]
    fn a_spec_that_does_not_read_is_refused_rather_than_guessed() {
        // Catches a malformed spec read as holding or not, which would take or leave dependencies silently.
        for spec in ["cfg(target_arch = wasm32)", "cfg(not(unix)", "cfg(all(unix) windows)", "cfg(\"x\")"] {
            assert!(holds(spec).is_err(), "{spec}");
        }
        let deep = format!("cfg({}unix{})", "not(".repeat(40), ")".repeat(40));
        assert!(holds(&deep).is_err_and(|why| why.contains("deeper")), "a nesting past the cap is refused");
    }
}
