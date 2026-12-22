//! Code highlighted: each language's tokens in their roles, every language's runs joining back into its code, tokens
//! set alike joined into one run, unknown languages left whole, and arbitrary or half-streamed code never panicking.

use super::languages::profiles;
use super::{Role, Tint, Tokens};
use crate::markdown::{Inks, Syntax};
use aethereal_data::{Str, text};
use aethereal_render::text::{Colour, Run, Slant, Weight};
use core::cmp::Ordering;

/// Every role, each told apart in [`telling`] by its place here.
const ROLES: [Role; 17] = [
    Role::Plain,
    Role::Keyword,
    Role::TypeName,
    Role::Function,
    Role::Macro,
    Role::Attribute,
    Role::String,
    Role::Number,
    Role::Constant,
    Role::Comment,
    Role::Operator,
    Role::Variable,
    Role::Property,
    Role::Tag,
    Role::Heading,
    Role::Added,
    Role::Removed,
];

/// Every language name the highlighter knows, and one it does not.
const LANGUAGES: [&str; 31] = [
    "rust", "ts", "tsx", "js", "jsx", "python", "json", "jsonc", "toml", "yaml", "sh", "bash", "zsh", "sql", "c", "h",
    "cpp", "cc", "cxx", "hpp", "java", "go", "wgsl", "glsl", "html", "xml", "svg", "css", "diff", "patch", "brainfog",
];

/// The tint `role` is set in by [`telling`]: a red of its own.
fn tint(role: Role) -> Tint {
    let place = ROLES.iter().position(|listed| *listed == role).unwrap_or_default();
    let place = u8::try_from(place).unwrap_or_default();

    Tint::new(Colour::opaque(f32::from(place) / 32.0, 0.25, 0.5))
}

/// A style set whose syntax sets each role in a tint of its own, so a run's tint names its role.
fn telling() -> Inks {
    let syntax = Syntax {
        plain: tint(Role::Plain),
        keyword: tint(Role::Keyword),
        type_name: tint(Role::TypeName),
        function: tint(Role::Function),
        macro_name: tint(Role::Macro),
        attribute: tint(Role::Attribute),
        string: tint(Role::String),
        number: tint(Role::Number),
        constant: tint(Role::Constant),
        comment: tint(Role::Comment),
        operator: tint(Role::Operator),
        variable: tint(Role::Variable),
        property: tint(Role::Property),
        tag: tint(Role::Tag),
        heading: tint(Role::Heading),
        diff_add: tint(Role::Added),
        diff_del: tint(Role::Removed),
    };

    Inks { syntax, ..Inks::default() }
}

/// The runs `code` is drawn in, in a block whose fence names `language`, as a block read and built sets them.
fn highlighted(language: &str, code: &Str, inks: &Inks) -> Vec<Run> {
    Tokens::read(language, code).runs(code, inks)
}

/// The runs of `code` in `language`, each with the role its tint names.
fn read(language: &str, code: &str) -> Vec<(String, Role)> {
    highlighted(language, &Str::copy_str(code), &telling())
        .into_iter()
        .map(|run| {
            let set = Tint { colour: run.colour, weight: run.weight, slant: run.slant };
            let role = ROLES.iter().copied().find(|role| tint(*role) == set);
            let Some(role) = role else {
                panic!("the run {run:?} is set in no role's tint");
            };
            (String::from(run.text.as_str()), role)
        })
        .collect()
}

/// The role of the first `token` in `code` read in `language`, which one run holds whole.
fn role(language: &str, code: &str, token: &str) -> Role {
    let Some(start) = code.find(token) else {
        panic!("{token:?} is not in {code:?}");
    };
    let mut at = 0;
    for (text, role) in read(language, code) {
        let end = at + text.len();
        if (at..end).contains(&start) {
            assert!(start + token.len() <= end, "{token:?} is split across runs in {language}");
            return role;
        }
        at = end;
    }
    panic!("{token:?} is past the runs of {code:?}");
}

/// Asserts each token of `expected` is read in `language` from `code` in its role.
fn assert_roles(language: &str, code: &str, expected: &[(&str, Role)]) {
    for (token, expected) in expected {
        assert_eq!(role(language, code, token), *expected, "{token:?} in {language}: {:?}", read(language, code));
    }
}

#[test]
fn rust_reads_its_keywords_lifetimes_attributes_macros_strings_comments_numbers_and_types() {
    // Catches a lifetime read as an open character, a raw string ended at its first quote, a nested comment ended at
    // its first close, a macro or a call missed, and a declared name left plain.
    let code = concat!(
        "#[derive(Debug)]\n",
        "pub struct Holder<'a> { name: &'a str, count: u32 }\n",
        "/* outer /* inner */ still */\n",
        "fn shown(x: Option<u8>) -> String {\n",
        "    let raw = r#\"a \"quoted\" one\"#;\n",
        "    let c = '\\n'; let d = 'z';\n",
        "    // a comment\n",
        "    println!(\"{} {}\", 0x1F + 1_000 + 2.5e3);\n",
        "    if c != d { return helper(MAX_LEN); }\n",
        "}\n",
    );
    assert_roles(
        "rust",
        code,
        &[
            ("#[derive(Debug)]", Role::Attribute),
            ("pub", Role::Keyword),
            ("Holder", Role::TypeName),
            ("'a", Role::Variable),
            ("u32", Role::TypeName),
            ("/* outer /* inner */ still */", Role::Comment),
            ("shown", Role::Function),
            ("Option", Role::TypeName),
            ("r#\"a \"quoted\" one\"#", Role::String),
            ("'\\n'", Role::String),
            ("'z'", Role::String),
            ("// a comment", Role::Comment),
            ("println!", Role::Macro),
            ("\"{} {}\"", Role::String),
            ("0x1F", Role::Number),
            ("1_000", Role::Number),
            ("2.5e3", Role::Number),
            ("!=", Role::Operator),
            ("helper", Role::Function),
            ("MAX_LEN", Role::Constant),
        ],
    );
}

#[test]
fn script_reads_templates_decorators_declarations_and_constants() {
    // Catches a template string ended at a line's end, a class's name left plain, and `$` cut from a name.
    let code = "@Component\nexport class View {\n  render($el) { return `a\nb`; } // done\n}\nconst x = null ?? 42;\n";
    for language in ["ts", "TypeScript", "jsx"] {
        assert_roles(
            language,
            code,
            &[
                ("@Component", Role::Attribute),
                ("export", Role::Keyword),
                ("View", Role::TypeName),
                ("render", Role::Function),
                ("$el", Role::Plain),
                ("`a\nb`", Role::String),
                ("// done", Role::Comment),
                ("null", Role::Constant),
                ("??", Role::Operator),
                ("42", Role::Number),
            ],
        );
    }
}

#[test]
fn python_reads_decorators_triple_and_prefixed_strings_and_definitions() {
    // Catches a triple-quoted string ended at its first quote, a prefix read as a name, and `def`'s name left plain.
    let code = "@app.route\ndef handler(req):\n    \"\"\"Doc \"quoted\" here.\"\"\"\n    s = rf'raw {req}'  # note\n    return None\n";
    assert_roles(
        "py",
        code,
        &[
            ("@app.route", Role::Attribute),
            ("def", Role::Keyword),
            ("handler", Role::Function),
            ("\"\"\"Doc \"quoted\" here.\"\"\"", Role::String),
            ("rf'raw {req}'", Role::String),
            ("# note", Role::Comment),
            ("None", Role::Constant),
        ],
    );
}

#[test]
fn json_tells_keys_from_string_values() {
    // Catches every string read alike, so a key is not told from its value, and a comment in JSONC unread.
    let code = "{\n  \"name\" : \"value\",\n  \"on\": true, // why\n  \"n\": -1.5\n}";
    assert_roles(
        "jsonc",
        code,
        &[
            ("\"name\"", Role::Property),
            ("\"value\"", Role::String),
            ("true", Role::Constant),
            ("// why", Role::Comment),
            ("1.5", Role::Number),
        ],
    );
}

#[test]
fn toml_and_yaml_read_headers_keys_values_and_comments() {
    // Catches a table read as an array, a dashed key cut at its dash, and a YAML URL's fragment read as a comment.
    let toml = "[package]\nname = \"aethereal\"\nopt-level = 3 # fast\n[[bin]]\nlist = [1, 2]\n";
    assert_roles(
        "toml",
        toml,
        &[
            ("[package]", Role::Heading),
            ("name", Role::Property),
            ("\"aethereal\"", Role::String),
            ("opt-level", Role::Property),
            ("3", Role::Number),
            ("# fast", Role::Comment),
            ("[[bin]]", Role::Heading),
        ],
    );
    let yaml = "---\nkey: 'value'\nurl: http://a#b # real\nflag: yes\nbase: &base\n";
    assert_roles(
        "YML",
        yaml,
        &[
            ("---", Role::Heading),
            ("key", Role::Property),
            ("'value'", Role::String),
            ("http", Role::Property),
            ("a#b", Role::Plain),
            ("# real", Role::Comment),
            ("yes", Role::Constant),
            ("&base", Role::Variable),
        ],
    );
}

#[test]
fn shell_reads_commands_flags_variables_strings_and_comments() {
    // Catches an argument read as a command, a flag left plain, a variable within its word missed, and a word's `#`
    // read as a comment.
    let code = "# compile it\nFOO=1 cargo build --release -p ui \"$HOME\"\nif [ -n \"$x\" ]; then echo ${NAME} a#b | grep -v x; fi\n";
    assert_roles(
        "bash",
        code,
        &[
            ("# compile it", Role::Comment),
            ("FOO", Role::Variable),
            ("cargo", Role::Function),
            ("build", Role::Plain),
            ("--release", Role::Attribute),
            ("\"$HOME\"", Role::String),
            ("if", Role::Keyword),
            ("then", Role::Keyword),
            ("echo", Role::Function),
            ("${NAME}", Role::Variable),
            ("a#b", Role::Plain),
            ("|", Role::Operator),
            ("grep", Role::Function),
            ("-v", Role::Attribute),
        ],
    );
}

#[test]
fn sql_reads_its_keywords_whatever_their_case() {
    // Catches SQL's keywords matched only in one case, and its `--` comment unread.
    let code = "SELECT name, count(*) FROM users where age > 21 AND note = 'it''s' -- adults\n";
    assert_roles(
        "sql",
        code,
        &[
            ("SELECT", Role::Keyword),
            ("where", Role::Keyword),
            ("count", Role::Function),
            ("21", Role::Number),
            ("'it''s'", Role::String),
            ("-- adults", Role::Comment),
        ],
    );
}

#[test]
fn c_family_languages_read_their_own_keyword_tables_directives_and_annotations() {
    // Catches one table standing for every C-like language, a directive's header unread, and an annotation missed.
    let cpp = "#include <vector>\nnamespace app { class Mesh {}; auto v = nullptr; }\n";
    assert_roles(
        "cpp",
        cpp,
        &[
            ("#include", Role::Macro),
            ("<vector>", Role::String),
            ("namespace", Role::Keyword),
            ("Mesh", Role::TypeName),
            ("nullptr", Role::Constant),
        ],
    );
    assert_eq!(role("c", cpp, "namespace"), Role::Plain);
    assert_roles(
        "java",
        "@Override\npublic void run() {}",
        &[("@Override", Role::Attribute), ("void", Role::TypeName)],
    );
    assert_roles(
        "go",
        "func Serve(w io.Writer) error { return nil }",
        &[("func", Role::Keyword), ("Serve", Role::Function), ("Writer", Role::Plain), ("nil", Role::Constant)],
    );
    assert_roles(
        "wgsl",
        "@vertex fn main(@location(0) p: vec4f) -> vec4f { return p; }",
        &[("@vertex", Role::Attribute), ("main", Role::Function), ("vec4f", Role::TypeName)],
    );
    assert_roles("glsl", "#version 450\nuniform vec3 tint;", &[("#version", Role::Macro), ("uniform", Role::Keyword)]);
}

#[test]
fn markup_and_style_sheets_read_tags_attributes_selectors_and_properties() {
    // Catches a tag's name read as text, an attribute's value as its name, an entity missed, and a style sheet's
    // property told from a selector's pseudo-class.
    let html = "<!-- note --><a href=\"/x\" hidden>Tom &amp; Jerry</a>";
    assert_roles(
        "html",
        html,
        &[
            ("<!-- note -->", Role::Comment),
            ("a", Role::Tag),
            ("href", Role::Property),
            ("\"/x\"", Role::String),
            ("&amp;", Role::Constant),
            ("Tom", Role::Plain),
        ],
    );
    let css = "@media screen { a:hover, .card #id { color: #fff; margin: 0 4px !important; } }";
    assert_roles(
        "css",
        css,
        &[
            ("@media", Role::Keyword),
            (":hover", Role::Attribute),
            (".card", Role::TypeName),
            ("color", Role::Property),
            ("#fff", Role::Number),
            ("4px", Role::Number),
            ("!important", Role::Keyword),
        ],
    );
}

#[test]
fn a_diff_reads_its_headers_and_added_and_removed_lines_whole() {
    // Catches a file header read as a removed or added line, and a changed line cut into tokens.
    let code = "--- a/lib.rs\n+++ b/lib.rs\n@@ -1,2 +1,2 @@\n-let x = 1;\n+let x = 2;\n same\n";
    assert_eq!(
        read("patch", code),
        vec![
            (String::from("--- a/lib.rs\n+++ b/lib.rs\n@@ -1,2 +1,2 @@\n"), Role::Heading),
            (String::from("-let x = 1;\n"), Role::Removed),
            (String::from("+let x = 2;\n"), Role::Added),
            (String::from(" same\n"), Role::Plain),
        ]
    );
}

#[test]
fn an_unknown_or_empty_language_or_empty_code_is_one_run_in_the_code_colour() {
    // Catches ASCII art or plain text in a fence of no language cut into tokens, or set in a syntax role's tint.
    let inks = telling();
    let art = "  /\\_/\\  'quote\n ( o.o ) #1 fn \"x";
    for language in ["", "text", "brainfog"] {
        assert_eq!(
            highlighted(language, &Str::from_static(art), &inks),
            vec![Run::new(Str::from_static(art), inks.code.colour)],
            "{language:?}"
        );
    }
    assert_eq!(highlighted("rust", &Str::empty(), &inks), vec![Run::new(text!(""), inks.code.colour)]);
}

#[test]
fn tokens_set_alike_and_the_blanks_between_them_are_one_run() {
    // Catches a run for every token or blank, which a long block would make thousands of.
    assert_eq!(
        read("rust", "fn main() {}"),
        vec![
            (String::from("fn "), Role::Keyword),
            (String::from("main"), Role::Function),
            (String::from("() {}"), Role::Plain),
        ]
    );
    assert_eq!(read("json", "[1, 2, 3]").len(), 7);
}

#[test]
fn the_default_syntax_sets_keywords_bold_and_comments_italic() {
    // Catches a run that keeps a token's colour but drops the weight or slant its role is set in.
    let runs = highlighted("rust", &text!("struct Point; // origin"), &Inks::default());
    let faces: Vec<(&str, Weight, Slant)> = runs.iter().map(|run| (run.text.as_str(), run.weight, run.slant)).collect();

    assert_eq!(
        faces,
        vec![
            ("struct ", Weight::Bold, Slant::Upright),
            ("Point", Weight::Regular, Slant::Upright),
            ("; ", Weight::Regular, Slant::Upright),
            ("// origin", Weight::Regular, Slant::Italic),
        ]
    );
}

/// Pieces arbitrary code is made of: every language's openers left unclosed, and characters past ASCII.
const PIECES: [&str; 34] = [
    "\"",
    "'",
    "`",
    "r#\"",
    "\"\"\"",
    "/*",
    "*/",
    "//",
    "#",
    "#[",
    "<!--",
    "<",
    ">",
    "</",
    "&",
    "$",
    "${",
    "@",
    "@@",
    "\n",
    " ",
    "\t",
    "--- ",
    "+",
    "-",
    "[",
    "]",
    "{",
    "}",
    "0x",
    "1.5e",
    "\u{e9}",
    "\u{1f980}",
    "\u{0}",
];

/// A small deterministic generator, so the arbitrary code is the same on every run.
struct Numbers {
    state: u64,
}

impl Numbers {
    /// A number below `below`.
    fn below(&mut self, below: usize) -> usize {
        self.state = self.state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.state >> 33).unwrap_or_default() % below
    }
}

#[test]
fn arbitrary_and_partial_code_in_every_language_is_read_whole_without_panicking() {
    // Catches a panic on a string or comment left open as a block streams in, a token cut within a character, and a
    // token lost or read twice, so the runs no longer join back into the code.
    let mut numbers = Numbers { state: 0xc0de };
    let inks = Inks::default();
    for _ in 0..200 {
        let count = 1 + numbers.below(40);
        let code: String = (0..count).map(|_| PIECES[numbers.below(PIECES.len())]).collect();
        for language in LANGUAGES {
            let cuts = (0..=code.len()).filter(|end| code.is_char_boundary(*end));
            for end in cuts {
                let partial = &code[..end];
                let joined: String =
                    highlighted(language, &Str::copy_str(partial), &inks).iter().map(|run| run.text.as_str()).collect();
                assert_eq!(joined, partial, "{language}: {partial:?}");
            }
        }
    }
}

#[test]
fn every_word_table_is_written_in_the_order_its_language_searches() {
    // Catches a word written out of order or twice in a table, which the binary search would then miss, so that
    // keyword, type, or constant would be read as a plain name.
    for profile in profiles() {
        let tables = [profile.keywords, profile.types, profile.constants, profile.functions, profile.declares];
        for table in tables {
            let words: Vec<&str> = table.iter().collect();
            for pair in words.windows(2) {
                assert_eq!(profile.order(pair[0], pair[1]), Ordering::Less, "{pair:?} in {words:?}");
            }
        }
    }
}
