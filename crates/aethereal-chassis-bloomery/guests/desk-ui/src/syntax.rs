//! Lightweight, zero-dependency syntax tokenizer for the Studio Files viewer.
//!
//! Recognizes language by file extension (Rust, TOML, JSON, Markdown, WGSL, Shell/YAML) and splits each source line
//! into coloured [`Run`] spans using the active [`WorkbenchTheme`] palette so code files render with crisp syntax
//! highlighting while preserving per-line X-ray citations.

use crate::styles::{self, WorkbenchTheme};
use aethereal_data::Str;
use aethereal_render::text::{Colour, Run, RunFont, Slant, Weight};
use std::path::Path;

/// Source language recognized for file-viewer syntax highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Toml,
    Json,
    Markdown,
    Wgsl,
    Shell,
    Plain,
}

impl Language {
    /// Infers the syntax language from a workspace file path's extension.
    #[must_use]
    pub fn from_path(path: &str) -> Self {
        let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) else {
            return Self::Plain;
        };
        if ext.eq_ignore_ascii_case("rs") {
            Self::Rust
        } else if ext.eq_ignore_ascii_case("toml") {
            Self::Toml
        } else if ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("jsonl") {
            Self::Json
        } else if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
            Self::Markdown
        } else if ext.eq_ignore_ascii_case("wgsl") {
            Self::Wgsl
        } else if ext.eq_ignore_ascii_case("sh")
            || ext.eq_ignore_ascii_case("zsh")
            || ext.eq_ignore_ascii_case("bash")
            || ext.eq_ignore_ascii_case("yml")
            || ext.eq_ignore_ascii_case("yaml")
        {
            Self::Shell
        } else {
            Self::Plain
        }
    }
}

/// Calibrated per-theme syntax highlighting colours meeting WCAG AA contrast against `chrome(theme).code_bg`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxPalette {
    pub plain: Colour,
    pub keyword: Colour,
    pub ty: Colour,
    pub string: Colour,
    pub number: Colour,
    pub comment: Colour,
    pub attr: Colour,
    pub punct: Colour,
}

/// Resolves the active syntax highlighting colour tokens for `theme`.
#[must_use]
pub fn syntax_palette(theme: WorkbenchTheme) -> SyntaxPalette {
    let ch = styles::chrome(theme);
    match theme {
        WorkbenchTheme::Washi => SyntaxPalette {
            plain: ch.ink_primary,
            keyword: styles::rgb(122, 46, 120),
            ty: styles::rgb(31, 79, 130),
            string: styles::rgb(36, 102, 59),
            number: styles::rgb(146, 66, 16),
            comment: styles::rgb(95, 87, 79),
            attr: styles::rgb(126, 66, 16),
            punct: styles::rgb(82, 74, 67),
        },
        WorkbenchTheme::Kuro => SyntaxPalette {
            plain: ch.ink_primary,
            keyword: styles::rgb(229, 152, 128),
            ty: styles::rgb(164, 206, 212),
            string: styles::rgb(172, 208, 154),
            number: styles::rgb(232, 192, 132),
            comment: ch.ink_muted,
            attr: styles::rgb(218, 184, 124),
            punct: ch.ink_secondary,
        },
        WorkbenchTheme::Sumi => SyntaxPalette {
            plain: ch.ink_primary,
            keyword: styles::rgb(186, 158, 246),
            ty: styles::rgb(138, 198, 240),
            string: styles::rgb(154, 214, 172),
            number: styles::rgb(236, 190, 126),
            comment: ch.ink_muted,
            attr: styles::rgb(228, 200, 134),
            punct: ch.ink_secondary,
        },
        WorkbenchTheme::Obsidian => SyntaxPalette {
            plain: ch.ink_primary,
            keyword: styles::rgb(182, 160, 248),
            ty: styles::rgb(122, 196, 252),
            string: styles::rgb(144, 214, 164),
            number: styles::rgb(238, 190, 122),
            comment: ch.ink_muted,
            attr: styles::rgb(228, 200, 132),
            punct: ch.ink_secondary,
        },
    }
}

fn run(text: &str, colour: Colour, weight: Weight, slant: Slant) -> Run {
    Run { text: Str::copy_str(text), colour, font: RunFont::Inherit, weight, slant }
}

/// Tokenizes a single line of source code into styled [`Run`] spans for `Rich<()>`.
#[must_use]
pub fn highlight_line(line: &str, lang: Language, theme: WorkbenchTheme) -> Vec<Run> {
    let pal = syntax_palette(theme);
    if line.is_empty() {
        return vec![run(" ", pal.plain, Weight::Regular, Slant::Upright)];
    }
    match lang {
        Language::Plain => vec![run(line, pal.plain, Weight::Regular, Slant::Upright)],
        Language::Markdown => highlight_markdown_line(line, pal),
        Language::Toml => highlight_toml_line(line, pal),
        Language::Json => highlight_json_line(line, pal),
        Language::Shell => highlight_shell_line(line, pal),
        Language::Rust | Language::Wgsl => highlight_code_line(line, lang, pal),
    }
}

fn highlight_markdown_line(line: &str, pal: SyntaxPalette) -> Vec<Run> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![run(line, pal.keyword, Weight::Bold, Slant::Upright)];
    }
    if trimmed.starts_with("```") {
        return vec![run(line, pal.attr, Weight::Regular, Slant::Upright)];
    }
    if trimmed.starts_with('>') {
        return vec![run(line, pal.comment, Weight::Regular, Slant::Italic)];
    }
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        let indent_len = line.len() - trimmed.len();
        let split = indent_len + 2;
        return vec![
            run(&line[..split], pal.attr, Weight::Bold, Slant::Upright),
            run(&line[split..], pal.plain, Weight::Regular, Slant::Upright),
        ];
    }
    vec![run(line, pal.plain, Weight::Regular, Slant::Upright)]
}

fn highlight_toml_line(line: &str, pal: SyntaxPalette) -> Vec<Run> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![run(line, pal.comment, Weight::Regular, Slant::Italic)];
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return vec![run(line, pal.keyword, Weight::Bold, Slant::Upright)];
    }
    if let Some(eq) = line.find('=') {
        let mut runs = vec![
            run(&line[..eq], pal.ty, Weight::Regular, Slant::Upright),
            run("=", pal.punct, Weight::Regular, Slant::Upright),
        ];
        runs.extend(highlight_value_tokens(&line[eq + 1..], '#', pal));
        return runs;
    }
    highlight_value_tokens(line, '#', pal)
}

fn highlight_shell_line(line: &str, pal: SyntaxPalette) -> Vec<Run> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![run(line, pal.comment, Weight::Regular, Slant::Italic)];
    }
    highlight_value_tokens(line, '#', pal)
}

fn highlight_json_line(line: &str, pal: SyntaxPalette) -> Vec<Run> {
    let bytes = line.as_bytes();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let start = i;
        if b == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            let after = line[i..].trim_start();
            let col = if after.starts_with(':') {
                pal.ty
            } else {
                pal.string
            };
            runs.push(run(&line[start..i], col, Weight::Regular, Slant::Upright));
        } else if b.is_ascii_digit() || (b == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'+' | b'-')) {
                i += 1;
            }
            runs.push(run(&line[start..i], pal.number, Weight::Regular, Slant::Upright));
        } else if b.is_ascii_alphabetic() {
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let word = &line[start..i];
            let col = if matches!(word, "true" | "false" | "null") {
                pal.keyword
            } else {
                pal.plain
            };
            runs.push(run(word, col, Weight::Regular, Slant::Upright));
        } else {
            let ch = line[i..].chars().next().map_or(1, char::len_utf8);
            i += ch;
            runs.push(run(&line[start..i], pal.punct, Weight::Regular, Slant::Upright));
        }
    }
    coalesce(runs)
}

fn highlight_value_tokens(line: &str, comment_char: char, pal: SyntaxPalette) -> Vec<Run> {
    let bytes = line.as_bytes();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let ch = line[i..].chars().next().unwrap_or(' ');
        if ch == comment_char {
            runs.push(run(&line[i..], pal.comment, Weight::Regular, Slant::Italic));
            break;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch as u8;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && quote == b'"' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            runs.push(run(&line[start..i], pal.string, Weight::Regular, Slant::Upright));
        } else if ch.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_')) {
                i += 1;
            }
            runs.push(run(&line[start..i], pal.number, Weight::Regular, Slant::Upright));
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let col = if matches!(
                word,
                "true" | "false" | "if" | "then" | "else" | "fi" | "for" | "do" | "done" | "export"
            ) {
                pal.keyword
            } else {
                pal.plain
            };
            runs.push(run(word, col, Weight::Regular, Slant::Upright));
        } else {
            let start = i;
            i += ch.len_utf8();
            runs.push(run(&line[start..i], pal.plain, Weight::Regular, Slant::Upright));
        }
    }
    coalesce(runs)
}

fn highlight_code_line(line: &str, lang: Language, pal: SyntaxPalette) -> Vec<Run> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return vec![run(line, pal.comment, Weight::Regular, Slant::Italic)];
    }
    if trimmed.starts_with("#[") || trimmed.starts_with("#![") || trimmed.starts_with('@') {
        return vec![run(line, pal.attr, Weight::Regular, Slant::Upright)];
    }

    let bytes = line.as_bytes();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            runs.push(run(&line[i..], pal.comment, Weight::Regular, Slant::Italic));
            break;
        }
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            runs.push(run(&line[start..i], pal.string, Weight::Regular, Slant::Upright));
            continue;
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_')) {
                i += 1;
            }
            runs.push(run(&line[start..i], pal.number, Weight::Regular, Slant::Upright));
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let is_macro = bytes.get(i) == Some(&b'!');
            if is_macro {
                i += 1;
                runs.push(run(&line[start..i], pal.attr, Weight::Regular, Slant::Upright));
            } else if is_keyword(word, lang) {
                runs.push(run(word, pal.keyword, Weight::Bold, Slant::Upright));
            } else if is_type_name(word, lang) {
                runs.push(run(word, pal.ty, Weight::Regular, Slant::Upright));
            } else {
                runs.push(run(word, pal.plain, Weight::Regular, Slant::Upright));
            }
            continue;
        }
        let ch = line[i..].chars().next().map_or(1, char::len_utf8);
        let start = i;
        i += ch;
        let col = if matches!(bytes[start], b'(' | b')' | b'{' | b'}' | b'[' | b']' | b';' | b',' | b':') {
            pal.punct
        } else {
            pal.plain
        };
        runs.push(run(&line[start..i], col, Weight::Regular, Slant::Upright));
    }
    coalesce(runs)
}

fn is_keyword(word: &str, lang: Language) -> bool {
    match lang {
        Language::Wgsl => matches!(
            word,
            "fn" | "let"
                | "var"
                | "const"
                | "struct"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "loop"
                | "break"
                | "continue"
                | "switch"
                | "case"
                | "default"
                | "true"
                | "false"
                | "uniform"
                | "storage"
        ),
        _ => matches!(
            word,
            "pub"
                | "fn"
                | "let"
                | "mut"
                | "const"
                | "static"
                | "struct"
                | "enum"
                | "impl"
                | "trait"
                | "type"
                | "use"
                | "mod"
                | "crate"
                | "super"
                | "self"
                | "Self"
                | "match"
                | "if"
                | "else"
                | "for"
                | "in"
                | "while"
                | "loop"
                | "break"
                | "continue"
                | "return"
                | "async"
                | "await"
                | "where"
                | "as"
                | "ref"
                | "move"
                | "unsafe"
                | "extern"
                | "true"
                | "false"
        ),
    }
}

fn is_type_name(word: &str, lang: Language) -> bool {
    if matches!(
        word,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
            | "bool"
            | "str"
            | "char"
    ) {
        return true;
    }
    if lang == Language::Wgsl
        && matches!(word, "vec2" | "vec3" | "vec4" | "mat4x4" | "f32" | "u32" | "i32" | "texture_2d" | "sampler")
    {
        return true;
    }
    word.as_bytes().first().is_some_and(u8::is_ascii_uppercase) && word.len() >= 2
}

fn coalesce(runs: Vec<Run>) -> Vec<Run> {
    let mut merged: Vec<Run> = Vec::with_capacity(runs.len());
    for r in runs {
        if let Some(last) = merged.last_mut() {
            let same_style =
                last.colour == r.colour && last.weight == r.weight && last.slant == r.slant && last.font == r.font;
            if same_style {
                let mut joined = String::with_capacity(last.text.len() + r.text.len());
                joined.push_str(last.text.as_str());
                joined.push_str(r.text.as_str());
                last.text = Str::from_owned(joined);
                continue;
            }
        }
        merged.push(r);
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::{Language, highlight_line, syntax_palette};
    use crate::styles::{WorkbenchTheme, chrome};
    use aethereal_ui::contrast_ratio;

    const ALL_THEMES: [WorkbenchTheme; 4] =
        [WorkbenchTheme::Sumi, WorkbenchTheme::Obsidian, WorkbenchTheme::Kuro, WorkbenchTheme::Washi];

    #[test]
    fn all_syntax_palettes_meet_wcag_aa_contrast_on_code_bg() {
        // Catches linear-vs-sRGB colour bugs (such as dark-mode pastels rendered on Washi cream).
        for theme in ALL_THEMES {
            let bg = chrome(theme).code_bg;
            let pal = syntax_palette(theme);
            for (name, fg) in [
                ("plain", pal.plain),
                ("keyword", pal.keyword),
                ("ty", pal.ty),
                ("string", pal.string),
                ("number", pal.number),
                ("comment", pal.comment),
                ("attr", pal.attr),
                ("punct", pal.punct),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= 4.5, "{theme:?}: syntax token `{name}` contrast {ratio:.2} < 4.5 on code_bg");
            }
        }
    }

    #[test]
    fn washi_toml_runs_render_in_deep_wcag_aa_ink() {
        // Catches Cargo.toml sections, keys, strings, and comments losing legibility in Washi Light.
        let bg = chrome(WorkbenchTheme::Washi).code_bg;
        for line in ["[package]", r#"name = "aethereal-desk""#, "edition = 2024 # rust", "workspace = true"] {
            let runs = highlight_line(line, Language::Toml, WorkbenchTheme::Washi);
            assert!(!runs.is_empty());
            for run in runs {
                let ratio = contrast_ratio(run.colour, bg);
                assert!(ratio >= 4.5, "Washi TOML run `{}` contrast {ratio:.2} < 4.5 on code_bg", run.text.as_str());
            }
        }
    }
}
