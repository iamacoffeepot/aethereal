//! The languages the highlighter knows, by every name a fence gives them, and the profile of each the shared scanner
//! reads: its words, its comments, its strings, and the dialect that adds what is its own.

use std::cmp::Ordering;

/// A language known, and how it is scanned.
#[derive(Debug, Clone, Copy)]
pub enum Language {
    /// By the shared scanner, as the profile says.
    Code(&'static Profile),
    /// A shell's commands, by a scanner of its own.
    Shell,
    /// HTML, XML, or SVG: tags and their attributes.
    Markup,
    /// A diff, line by line.
    Diff,
}

/// What the shared scanner reads in a language beyond its tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// Nothing more.
    Plain,
    /// Attributes (`#[..]`), lifetimes (`'a`), characters, raw and byte strings, and macros (`name!`).
    Rust,
    /// Decorators (`@name`) and prefixed strings (`r"..."`, `f'...'`).
    Python,
    /// Decorators (`@name`) and `$` in names.
    Script,
    /// Annotations and attributes (`@Override`, `@vertex`).
    Annotated,
    /// Preprocessor directives at the start of a line (`#include <..>`).
    Preprocessed,
    /// Tables (`[name]`) at the start of a line.
    Toml,
    /// Document markers (`---`), anchors and aliases (`&a`, `*a`), tags (`!!str`), and comments only after a blank.
    Yaml,
    /// At-rules, selectors outside braces, and properties and their values within them.
    Css,
}

/// Whether a language's words are told apart by case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Sensitive,
    Insensitive,
}

/// Which block comments a language has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocks {
    None,
    /// `/* .. */`, ending at the first close.
    Flat,
    /// `/* .. */`, each open closed in turn.
    Nested,
}

/// Whether a name or string the language follows with a mark is a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyed {
    No,
    /// A key when this byte follows it, past blanks on its line.
    By(u8),
}

/// A table of words, as a language's keywords are listed: written in the order its language's case sorts them, each
/// once, so a word is found by a binary search rather than a walk of the whole table.
#[derive(Debug, Clone, Copy)]
pub struct Words(&'static [&'static str]);

/// What the shared scanner needs to know of a language.
#[derive(Debug)]
pub struct Profile {
    pub dialect: Dialect,
    pub case: Case,
    pub keywords: Words,
    pub types: Words,
    pub constants: Words,
    /// Keywords whose next name is a function's.
    pub functions: Words,
    /// Keywords whose next name is a type's.
    pub declares: Words,
    pub line_comments: Words,
    pub block_comments: Blocks,
    /// The bytes that open a string, each closing it.
    pub quotes: &'static [u8],
    /// Those of them whose strings run past a line's end.
    pub multiline: &'static [u8],
    /// Whether a quote three times over opens a string that runs to the same three.
    pub triple: bool,
    /// Bytes a name holds besides letters, digits, and `_`.
    pub word: &'static [u8],
    pub keyed: Keyed,
    /// Whether a capitalised name is a type's and a name all in capitals a constant's.
    pub capitals: bool,
}

/// What every profile starts from: no words, comments, strings, or keys.
const BARE: Profile = Profile {
    dialect: Dialect::Plain,
    case: Case::Sensitive,
    keywords: Words(&[]),
    types: Words(&[]),
    constants: Words(&[]),
    functions: Words(&[]),
    declares: Words(&[]),
    line_comments: Words(&[]),
    block_comments: Blocks::None,
    quotes: b"\"",
    multiline: b"",
    triple: false,
    word: b"",
    keyed: Keyed::No,
    capitals: false,
};

static RUST: Profile = Profile {
    dialect: Dialect::Rust,
    keywords: Words(&[
        "Self", "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "fn",
        "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self",
        "static", "struct", "super", "trait", "type", "union", "unsafe", "use", "where", "while", "yield",
    ]),
    types: Words(&[
        "bool", "char", "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "str", "u128", "u16", "u32", "u64",
        "u8", "usize",
    ]),
    constants: Words(&["false", "true"]),
    functions: Words(&["fn"]),
    declares: Words(&["enum", "struct", "trait", "type", "union"]),
    line_comments: Words(&["//"]),
    block_comments: Blocks::Nested,
    multiline: b"\"",
    capitals: true,
    ..BARE
};

static SCRIPT: Profile = Profile {
    dialect: Dialect::Script,
    keywords: Words(&[
        "abstract",
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "declare",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "get",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "is",
        "keyof",
        "let",
        "new",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
        "satisfies",
        "set",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ]),
    types: Words(&["any", "bigint", "boolean", "never", "number", "object", "string", "symbol", "unknown"]),
    constants: Words(&["Infinity", "NaN", "false", "null", "true", "undefined"]),
    functions: Words(&["function"]),
    declares: Words(&["class", "enum", "interface", "type"]),
    line_comments: Words(&["//"]),
    block_comments: Blocks::Flat,
    quotes: b"\"'`",
    multiline: b"`",
    word: b"$",
    capitals: true,
    ..BARE
};

static PYTHON: Profile = Profile {
    dialect: Dialect::Python,
    keywords: Words(&[
        "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else",
        "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not",
        "or", "pass", "raise", "return", "try", "while", "with", "yield",
    ]),
    types: Words(&[
        "bool",
        "bytes",
        "complex",
        "dict",
        "float",
        "frozenset",
        "int",
        "list",
        "object",
        "set",
        "str",
        "tuple",
    ]),
    constants: Words(&["False", "None", "True"]),
    functions: Words(&["def"]),
    declares: Words(&["class"]),
    line_comments: Words(&["#"]),
    quotes: b"\"'",
    triple: true,
    capitals: true,
    ..BARE
};

static JSON: Profile = Profile {
    constants: Words(&["false", "null", "true"]),
    line_comments: Words(&["//"]),
    block_comments: Blocks::Flat,
    keyed: Keyed::By(b':'),
    ..BARE
};

static TOML: Profile = Profile {
    dialect: Dialect::Toml,
    constants: Words(&["false", "inf", "nan", "true"]),
    line_comments: Words(&["#"]),
    quotes: b"\"'",
    triple: true,
    word: b"-",
    keyed: Keyed::By(b'='),
    ..BARE
};

static YAML: Profile = Profile {
    dialect: Dialect::Yaml,
    constants: Words(&[
        "FALSE", "False", "NO", "NULL", "No", "Null", "OFF", "ON", "Off", "On", "TRUE", "True", "YES", "Yes", "false",
        "no", "null", "off", "on", "true", "yes",
    ]),
    line_comments: Words(&["#"]),
    quotes: b"\"'",
    multiline: b"\"'",
    word: b"-",
    keyed: Keyed::By(b':'),
    ..BARE
};

static SQL: Profile = Profile {
    case: Case::Insensitive,
    keywords: Words(&[
        "add",
        "all",
        "alter",
        "and",
        "as",
        "asc",
        "begin",
        "between",
        "by",
        "cascade",
        "case",
        "check",
        "column",
        "commit",
        "constraint",
        "create",
        "cross",
        "database",
        "declare",
        "default",
        "delete",
        "desc",
        "distinct",
        "drop",
        "else",
        "end",
        "exists",
        "foreign",
        "from",
        "full",
        "function",
        "grant",
        "group",
        "having",
        "if",
        "in",
        "index",
        "inner",
        "insert",
        "into",
        "is",
        "join",
        "key",
        "left",
        "like",
        "limit",
        "not",
        "offset",
        "on",
        "or",
        "order",
        "outer",
        "primary",
        "procedure",
        "references",
        "returning",
        "returns",
        "revoke",
        "right",
        "rollback",
        "schema",
        "select",
        "set",
        "table",
        "then",
        "transaction",
        "trigger",
        "union",
        "unique",
        "update",
        "using",
        "values",
        "view",
        "when",
        "where",
        "with",
    ]),
    types: Words(&[
        "bigint",
        "bigserial",
        "blob",
        "bool",
        "boolean",
        "bytea",
        "char",
        "date",
        "decimal",
        "double",
        "float",
        "int",
        "integer",
        "interval",
        "json",
        "jsonb",
        "numeric",
        "real",
        "serial",
        "smallint",
        "text",
        "time",
        "timestamp",
        "timestamptz",
        "tinyint",
        "uuid",
        "varchar",
    ]),
    constants: Words(&["false", "null", "true"]),
    line_comments: Words(&["--"]),
    block_comments: Blocks::Flat,
    quotes: b"'\"`",
    multiline: b"'",
    ..BARE
};

/// What every C-like language shares: `//` and `/* */` comments, strings and characters, and capitalised types.
const C_LIKE: Profile = Profile {
    dialect: Dialect::Preprocessed,
    line_comments: Words(&["//"]),
    block_comments: Blocks::Flat,
    quotes: b"\"'",
    capitals: true,
    ..BARE
};

static C: Profile = Profile {
    keywords: Words(&[
        "auto", "break", "case", "const", "continue", "default", "do", "else", "enum", "extern", "for", "goto", "if",
        "inline", "register", "restrict", "return", "sizeof", "static", "struct", "switch", "typedef", "union",
        "unsigned", "volatile", "while",
    ]),
    types: Words(&[
        "bool",
        "char",
        "double",
        "float",
        "int",
        "int16_t",
        "int32_t",
        "int64_t",
        "int8_t",
        "long",
        "ptrdiff_t",
        "short",
        "signed",
        "size_t",
        "uint16_t",
        "uint32_t",
        "uint64_t",
        "uint8_t",
        "void",
    ]),
    constants: Words(&["NULL", "false", "true"]),
    declares: Words(&["enum", "struct", "union"]),
    ..C_LIKE
};

static CPP: Profile = Profile {
    keywords: Words(&[
        "alignas",
        "alignof",
        "auto",
        "break",
        "case",
        "catch",
        "class",
        "co_await",
        "co_return",
        "co_yield",
        "concept",
        "const",
        "const_cast",
        "consteval",
        "constexpr",
        "constinit",
        "continue",
        "decltype",
        "default",
        "delete",
        "do",
        "dynamic_cast",
        "else",
        "enum",
        "explicit",
        "export",
        "extern",
        "final",
        "for",
        "friend",
        "goto",
        "if",
        "inline",
        "mutable",
        "namespace",
        "new",
        "noexcept",
        "operator",
        "override",
        "private",
        "protected",
        "public",
        "register",
        "reinterpret_cast",
        "requires",
        "restrict",
        "return",
        "sizeof",
        "static",
        "static_assert",
        "static_cast",
        "struct",
        "switch",
        "template",
        "this",
        "throw",
        "try",
        "typedef",
        "typeid",
        "typename",
        "union",
        "unsigned",
        "using",
        "virtual",
        "volatile",
        "while",
    ]),
    types: Words(&[
        "bool",
        "char",
        "char16_t",
        "char32_t",
        "char8_t",
        "double",
        "float",
        "int",
        "int16_t",
        "int32_t",
        "int64_t",
        "int8_t",
        "long",
        "ptrdiff_t",
        "short",
        "signed",
        "size_t",
        "uint16_t",
        "uint32_t",
        "uint64_t",
        "uint8_t",
        "void",
        "wchar_t",
    ]),
    constants: Words(&["NULL", "false", "nullptr", "true"]),
    declares: Words(&["class", "enum", "namespace", "struct", "union"]),
    ..C_LIKE
};

static JAVA: Profile = Profile {
    dialect: Dialect::Annotated,
    keywords: Words(&[
        "abstract",
        "assert",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "do",
        "else",
        "enum",
        "extends",
        "final",
        "finally",
        "for",
        "goto",
        "if",
        "implements",
        "import",
        "instanceof",
        "interface",
        "native",
        "new",
        "package",
        "permits",
        "private",
        "protected",
        "public",
        "record",
        "return",
        "sealed",
        "static",
        "strictfp",
        "super",
        "switch",
        "synchronized",
        "this",
        "throw",
        "throws",
        "transient",
        "try",
        "var",
        "volatile",
        "while",
        "yield",
    ]),
    types: Words(&["boolean", "byte", "char", "double", "float", "int", "long", "short", "void"]),
    constants: Words(&["false", "null", "true"]),
    declares: Words(&["class", "enum", "interface", "record"]),
    ..C_LIKE
};

static GO: Profile = Profile {
    dialect: Dialect::Plain,
    keywords: Words(&[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
    ]),
    types: Words(&[
        "any",
        "bool",
        "byte",
        "complex128",
        "complex64",
        "error",
        "float32",
        "float64",
        "int",
        "int16",
        "int32",
        "int64",
        "int8",
        "rune",
        "string",
        "uint",
        "uint16",
        "uint32",
        "uint64",
        "uint8",
        "uintptr",
    ]),
    constants: Words(&["false", "iota", "nil", "true"]),
    functions: Words(&["func"]),
    declares: Words(&["type"]),
    quotes: b"\"'`",
    multiline: b"`",
    // An exported name is capitalised, so a capital says nothing of a type.
    capitals: false,
    ..C_LIKE
};

static WGSL: Profile = Profile {
    dialect: Dialect::Annotated,
    keywords: Words(&[
        "alias",
        "break",
        "case",
        "const",
        "const_assert",
        "continue",
        "continuing",
        "default",
        "diagnostic",
        "discard",
        "else",
        "enable",
        "fn",
        "for",
        "function",
        "if",
        "let",
        "loop",
        "override",
        "private",
        "read",
        "read_write",
        "requires",
        "return",
        "storage",
        "struct",
        "switch",
        "uniform",
        "var",
        "while",
        "workgroup",
        "write",
    ]),
    types: Words(&[
        "array",
        "atomic",
        "bool",
        "f16",
        "f32",
        "i32",
        "mat2x2",
        "mat2x2f",
        "mat2x3",
        "mat2x4",
        "mat3x2",
        "mat3x3",
        "mat3x3f",
        "mat3x4",
        "mat4x2",
        "mat4x3",
        "mat4x4",
        "mat4x4f",
        "ptr",
        "sampler",
        "sampler_comparison",
        "texture_1d",
        "texture_2d",
        "texture_2d_array",
        "texture_3d",
        "texture_cube",
        "texture_depth_2d",
        "texture_multisampled_2d",
        "texture_storage_2d",
        "u32",
        "vec2",
        "vec2f",
        "vec2h",
        "vec2i",
        "vec2u",
        "vec3",
        "vec3f",
        "vec3h",
        "vec3i",
        "vec3u",
        "vec4",
        "vec4f",
        "vec4h",
        "vec4i",
        "vec4u",
    ]),
    constants: Words(&["false", "true"]),
    functions: Words(&["fn"]),
    declares: Words(&["alias", "struct"]),
    quotes: b"\"",
    ..C_LIKE
};

static GLSL: Profile = Profile {
    keywords: Words(&[
        "attribute",
        "break",
        "buffer",
        "case",
        "centroid",
        "coherent",
        "const",
        "continue",
        "default",
        "discard",
        "do",
        "else",
        "flat",
        "for",
        "highp",
        "if",
        "in",
        "inout",
        "invariant",
        "layout",
        "lowp",
        "mediump",
        "noperspective",
        "out",
        "patch",
        "precise",
        "precision",
        "readonly",
        "restrict",
        "return",
        "sample",
        "shared",
        "smooth",
        "struct",
        "subroutine",
        "switch",
        "uniform",
        "varying",
        "volatile",
        "while",
        "writeonly",
    ]),
    types: Words(&[
        "bool",
        "bvec2",
        "bvec3",
        "bvec4",
        "double",
        "dvec2",
        "dvec3",
        "dvec4",
        "float",
        "image2D",
        "image3D",
        "int",
        "ivec2",
        "ivec3",
        "ivec4",
        "mat2",
        "mat2x2",
        "mat2x3",
        "mat2x4",
        "mat3",
        "mat3x2",
        "mat3x3",
        "mat3x4",
        "mat4",
        "mat4x2",
        "mat4x3",
        "mat4x4",
        "sampler1D",
        "sampler2D",
        "sampler2DArray",
        "sampler2DShadow",
        "sampler3D",
        "samplerCube",
        "uint",
        "uvec2",
        "uvec3",
        "uvec4",
        "vec2",
        "vec3",
        "vec4",
        "void",
    ]),
    constants: Words(&["false", "true"]),
    declares: Words(&["struct"]),
    quotes: b"\"",
    ..C_LIKE
};

static CSS: Profile = Profile {
    dialect: Dialect::Css,
    keywords: Words(&["and", "from", "not", "only", "to"]),
    block_comments: Blocks::Flat,
    quotes: b"\"'",
    word: b"-",
    ..BARE
};

/// Every language known, by each name a fence gives it.
static NAMES: &[(&str, Language)] = &[
    ("rust", Language::Code(&RUST)),
    ("rs", Language::Code(&RUST)),
    ("typescript", Language::Code(&SCRIPT)),
    ("ts", Language::Code(&SCRIPT)),
    ("tsx", Language::Code(&SCRIPT)),
    ("javascript", Language::Code(&SCRIPT)),
    ("js", Language::Code(&SCRIPT)),
    ("jsx", Language::Code(&SCRIPT)),
    ("mjs", Language::Code(&SCRIPT)),
    ("python", Language::Code(&PYTHON)),
    ("py", Language::Code(&PYTHON)),
    ("json", Language::Code(&JSON)),
    ("jsonc", Language::Code(&JSON)),
    ("toml", Language::Code(&TOML)),
    ("yaml", Language::Code(&YAML)),
    ("yml", Language::Code(&YAML)),
    ("sql", Language::Code(&SQL)),
    ("c", Language::Code(&C)),
    ("h", Language::Code(&C)),
    ("cpp", Language::Code(&CPP)),
    ("c++", Language::Code(&CPP)),
    ("cc", Language::Code(&CPP)),
    ("cxx", Language::Code(&CPP)),
    ("hpp", Language::Code(&CPP)),
    ("java", Language::Code(&JAVA)),
    ("go", Language::Code(&GO)),
    ("golang", Language::Code(&GO)),
    ("wgsl", Language::Code(&WGSL)),
    ("glsl", Language::Code(&GLSL)),
    ("css", Language::Code(&CSS)),
    ("sh", Language::Shell),
    ("bash", Language::Shell),
    ("zsh", Language::Shell),
    ("shell", Language::Shell),
    ("console", Language::Shell),
    ("html", Language::Markup),
    ("xml", Language::Markup),
    ("svg", Language::Markup),
    ("diff", Language::Diff),
    ("patch", Language::Diff),
];

/// The language a fence names `name`, whatever its case, if it is one known.
pub fn named(name: &str) -> Option<Language> {
    NAMES.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, language)| *language)
}

/// Every profile the shared scanner reads, once each.
#[cfg(test)]
pub fn profiles() -> impl Iterator<Item = &'static Profile> {
    [&RUST, &SCRIPT, &PYTHON, &JSON, &TOML, &YAML, &SQL, &C, &CPP, &JAVA, &GO, &WGSL, &GLSL, &CSS].into_iter()
}

impl Profile {
    /// Whether `word` is one of `words`, as the language tells case.
    pub fn lists(&self, words: Words, word: &str) -> bool {
        words.0.binary_search_by(|listed| self.order(listed, word)).is_ok()
    }

    /// How `listed` sorts against `word`, as the language tells case: the order its tables are written in.
    pub fn order(&self, listed: &str, word: &str) -> Ordering {
        match self.case {
            Case::Sensitive => listed.cmp(word),
            Case::Insensitive => {
                let listed = listed.bytes().map(|byte| byte.to_ascii_lowercase());

                listed.cmp(word.bytes().map(|byte| byte.to_ascii_lowercase()))
            }
        }
    }
}

impl Words {
    /// Each of its words, in the order they are written.
    pub fn iter(self) -> impl Iterator<Item = &'static str> {
        self.0.iter().copied()
    }
}
