//! Path glob matching for [`ListTree`](super::ListTree) and [`SearchTree`](super::SearchTree).
//!
//! Supports `*` (any run of non-`/` characters), `**` (any run of characters including `/`, with `**/` matching zero or
//! more directories), `?` (any single non-`/` character), and `[abc]` / `[!abc]` / `[a-z]` character classes. A pattern
//! without `/` matches against the entry's basename; a pattern containing `/` matches against the full path.

use alloc::vec;
use alloc::vec::Vec;

/// One compiled token of a glob pattern.
#[derive(Debug, Clone)]
enum Token {
    /// Matches a literal character.
    Literal(char),
    /// Matches any single character other than `/`.
    AnySingle,
    /// Matches any run of characters other than `/`.
    AnySegment,
    /// Matches any run of characters including `/`.
    AnyPath,
    /// Matches either nothing or any prefix ending with `/` (compiled from `**/`).
    AnyDirs,
    /// Matches a single character other than `/` in (or, when `negated`, outside) `ranges`.
    Class { negated: bool, ranges: Vec<(char, char)> },
}

/// Whether `path` matches the glob `pattern`.
///
/// Patterns without `/` match the basename of `path`; patterns containing `/` match the whole `path`.
#[must_use]
pub(super) fn matches_glob(pattern: &str, path: &str) -> bool {
    let target = if pattern.contains('/') {
        path
    } else {
        path.rsplit('/').next().unwrap_or(path)
    };
    let tokens = compile(pattern);
    let chars: Vec<char> = target.chars().collect();
    let mut prev = vec![false; chars.len() + 1];
    prev[0] = true;

    for token in &tokens {
        let mut next = vec![false; chars.len() + 1];
        match token {
            Token::Literal(expected) => {
                for (index, &ch) in chars.iter().enumerate() {
                    if prev[index] && ch == *expected {
                        next[index + 1] = true;
                    }
                }
            }
            Token::AnySingle => {
                for (index, &ch) in chars.iter().enumerate() {
                    if prev[index] && ch != '/' {
                        next[index + 1] = true;
                    }
                }
            }
            Token::AnySegment => {
                for index in 0..=chars.len() {
                    if prev[index] {
                        next[index] = true;
                    }
                    if index < chars.len() && next[index] && chars[index] != '/' {
                        next[index + 1] = true;
                    }
                }
            }
            Token::AnyPath => {
                let mut reachable = false;
                for index in 0..=chars.len() {
                    reachable |= prev[index];
                    next[index] = reachable;
                }
            }
            Token::AnyDirs => {
                // `**/` matches zero characters (staying at the same index) or any span ending in `/`.
                let mut seen_start = false;
                for index in 0..=chars.len() {
                    if prev[index] {
                        next[index] = true;
                        seen_start = true;
                    }
                    if seen_start && index < chars.len() && chars[index] == '/' {
                        next[index + 1] = true;
                    }
                }
            }
            Token::Class { negated, ranges } => {
                for (index, &ch) in chars.iter().enumerate() {
                    if prev[index] && ch != '/' && in_class(ch, *negated, ranges) {
                        next[index + 1] = true;
                    }
                }
            }
        }
        prev = next;
    }

    prev[chars.len()]
}

/// Compiles `pattern` into a linear slice of [`Token`]s.
fn compile(pattern: &str) -> Vec<Token> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::with_capacity(chars.len());
    let mut index = 0;

    while index < chars.len() {
        match chars[index] {
            '*' if index + 1 < chars.len() && chars[index + 1] == '*' => {
                index += 2;
                while index < chars.len() && chars[index] == '*' {
                    index += 1;
                }
                if index < chars.len() && chars[index] == '/' {
                    index += 1;
                    tokens.push(Token::AnyDirs);
                } else {
                    tokens.push(Token::AnyPath);
                }
            }
            '*' => {
                index += 1;
                tokens.push(Token::AnySegment);
            }
            '?' => {
                index += 1;
                tokens.push(Token::AnySingle);
            }
            '[' => {
                if let Some((token, after)) = parse_class(&chars, index) {
                    tokens.push(token);
                    index = after;
                } else {
                    tokens.push(Token::Literal('['));
                    index += 1;
                }
            }
            ch => {
                tokens.push(Token::Literal(ch));
                index += 1;
            }
        }
    }

    tokens
}

/// Parses a `[...]` character class starting at `start`, returning the token and index after `]`, or `None` if unclosed.
fn parse_class(chars: &[char], start: usize) -> Option<(Token, usize)> {
    let mut index = start + 1;
    if index >= chars.len() {
        return None;
    }
    let negated = matches!(chars[index], '!' | '^');
    if negated {
        index += 1;
    }
    let mut ranges = Vec::new();
    let body_start = index;
    while index < chars.len() {
        if chars[index] == ']' && index > body_start {
            return Some((Token::Class { negated, ranges }, index + 1));
        }
        let first = chars[index];
        if index + 2 < chars.len() && chars[index + 1] == '-' && chars[index + 2] != ']' {
            let last = chars[index + 2];
            ranges.push(if first <= last {
                (first, last)
            } else {
                (last, first)
            });
            index += 3;
        } else {
            ranges.push((first, first));
            index += 1;
        }
    }

    None
}

/// Whether `ch` matches a compiled character class.
fn in_class(ch: char, negated: bool, ranges: &[(char, char)]) -> bool {
    let hit = ranges.iter().any(|&(low, high)| ch >= low && ch <= high);

    if negated {
        !hit
    } else {
        hit
    }
}
