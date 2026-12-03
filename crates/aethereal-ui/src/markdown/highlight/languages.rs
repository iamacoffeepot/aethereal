//! The languages the highlighter knows, by every name a fence gives them, and the profile of each the shared scanner
//! reads: its words, its comments, its strings, and the dialect that adds what is its own.

/// A language known, and how it is scanned.
#[derive(Debug, Clone, Copy)]
pub(super) enum Language {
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
pub(super) enum Dialect {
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
pub(super) enum Case {
    Sensitive,
    Insensitive,
}

/// Which block comments a language has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Blocks {
    None,
    /// `/* .. */`, ending at the first close.
    Flat,
    /// `/* .. */`, each open closed in turn.
    Nested,
}

/// Whether a name or string the language follows with a mark is a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keyed {
    No,
    /// A key when this byte follows it, past blanks on its line.
    By(u8),
}

/// A table of words, written apart by spaces, as a language's keywords are listed.
#[derive(Debug, Clone, Copy)]
pub(super) struct Words(&'static str);

/// What the shared scanner needs to know of a language.
#[derive(Debug)]
pub(super) struct Profile {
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
    keywords: Words(""),
    types: Words(""),
    constants: Words(""),
    functions: Words(""),
    declares: Words(""),
    line_comments: Words(""),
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
    keywords: Words(
        "as async await break const continue crate dyn else enum extern fn for if impl in let loop \
        match mod move mut pub ref return self Self static struct super trait type union unsafe use \
        where while yield",
    ),
    types: Words("bool char str u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 isize f32 f64"),
    constants: Words("true false"),
    functions: Words("fn"),
    declares: Words("struct enum trait type union"),
    line_comments: Words("//"),
    block_comments: Blocks::Nested,
    multiline: b"\"",
    capitals: true,
    ..BARE
};

static SCRIPT: Profile = Profile {
    dialect: Dialect::Script,
    keywords: Words(
        "abstract as async await break case catch class const continue debugger declare default delete \
        do else enum export extends finally for from function get if implements import in instanceof \
        interface is keyof let new of private protected public readonly return satisfies set static \
        super switch this throw try type typeof var void while with yield",
    ),
    types: Words("any bigint boolean never number object string symbol unknown"),
    constants: Words("true false null undefined NaN Infinity"),
    functions: Words("function"),
    declares: Words("class interface type enum"),
    line_comments: Words("//"),
    block_comments: Blocks::Flat,
    quotes: b"\"'`",
    multiline: b"`",
    word: b"$",
    capitals: true,
    ..BARE
};

static PYTHON: Profile = Profile {
    dialect: Dialect::Python,
    keywords: Words(
        "and as assert async await break case class continue def del elif else except finally for from \
        global if import in is lambda match nonlocal not or pass raise return try while with yield",
    ),
    types: Words("bool bytes complex dict float frozenset int list object set str tuple"),
    constants: Words("True False None"),
    functions: Words("def"),
    declares: Words("class"),
    line_comments: Words("#"),
    quotes: b"\"'",
    triple: true,
    capitals: true,
    ..BARE
};

static JSON: Profile = Profile {
    constants: Words("true false null"),
    line_comments: Words("//"),
    block_comments: Blocks::Flat,
    keyed: Keyed::By(b':'),
    ..BARE
};

static TOML: Profile = Profile {
    dialect: Dialect::Toml,
    constants: Words("true false inf nan"),
    line_comments: Words("#"),
    quotes: b"\"'",
    triple: true,
    word: b"-",
    keyed: Keyed::By(b'='),
    ..BARE
};

static YAML: Profile = Profile {
    dialect: Dialect::Yaml,
    constants: Words("true false yes no on off null True False Yes No On Off Null TRUE FALSE YES NO ON OFF NULL"),
    line_comments: Words("#"),
    quotes: b"\"'",
    multiline: b"\"'",
    word: b"-",
    keyed: Keyed::By(b':'),
    ..BARE
};

static SQL: Profile = Profile {
    case: Case::Insensitive,
    keywords: Words(
        "add all alter and as asc begin between by cascade case check column commit constraint create \
        cross database declare default delete desc distinct drop else end exists foreign from full \
        function grant group having if in index inner insert into is join key left like limit not \
        offset on or order outer primary procedure references returning returns revoke right rollback \
        schema select set table then transaction trigger union unique update using values view when \
        where with",
    ),
    types: Words(
        "bigint bigserial blob bool boolean bytea char date decimal double float int integer interval \
        json jsonb numeric real serial smallint text time timestamp timestamptz tinyint uuid varchar",
    ),
    constants: Words("null true false"),
    line_comments: Words("--"),
    block_comments: Blocks::Flat,
    quotes: b"'\"`",
    multiline: b"'",
    ..BARE
};

/// What every C-like language shares: `//` and `/* */` comments, strings and characters, and capitalised types.
const C_LIKE: Profile = Profile {
    dialect: Dialect::Preprocessed,
    line_comments: Words("//"),
    block_comments: Blocks::Flat,
    quotes: b"\"'",
    capitals: true,
    ..BARE
};

static C: Profile = Profile {
    keywords: Words(
        "auto break case const continue default do else enum extern for goto if inline register \
        restrict return sizeof static struct switch typedef union unsigned volatile while",
    ),
    types: Words(
        "void char short int long float double signed bool size_t ptrdiff_t int8_t int16_t int32_t \
        int64_t uint8_t uint16_t uint32_t uint64_t",
    ),
    constants: Words("NULL true false"),
    declares: Words("struct enum union"),
    ..C_LIKE
};

static CPP: Profile = Profile {
    keywords: Words(
        "auto break case const continue default do else enum extern for goto if inline register \
        restrict return sizeof static struct switch typedef union unsigned volatile while alignas \
        alignof catch class concept consteval constexpr constinit const_cast co_await co_return \
        co_yield decltype delete dynamic_cast explicit export final friend mutable namespace new \
        noexcept operator override private protected public reinterpret_cast requires static_assert \
        static_cast template this throw try typeid typename using virtual",
    ),
    types: Words(
        "void char short int long float double signed bool size_t ptrdiff_t int8_t int16_t int32_t \
        int64_t uint8_t uint16_t uint32_t uint64_t wchar_t char8_t char16_t char32_t",
    ),
    constants: Words("nullptr NULL true false"),
    declares: Words("struct class enum union namespace"),
    ..C_LIKE
};

static JAVA: Profile = Profile {
    dialect: Dialect::Annotated,
    keywords: Words(
        "abstract assert break case catch class const continue default do else enum extends final \
        finally for goto if implements import instanceof interface native new package permits private \
        protected public record return sealed static strictfp super switch synchronized this throw \
        throws transient try var volatile while yield",
    ),
    types: Words("boolean byte char double float int long short void"),
    constants: Words("true false null"),
    declares: Words("class interface enum record"),
    ..C_LIKE
};

static GO: Profile = Profile {
    dialect: Dialect::Plain,
    keywords: Words(
        "break case chan const continue default defer else fallthrough for func go goto if import \
        interface map package range return select struct switch type var",
    ),
    types: Words(
        "any bool byte complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune \
        string uint uint8 uint16 uint32 uint64 uintptr",
    ),
    constants: Words("true false nil iota"),
    functions: Words("func"),
    declares: Words("type"),
    quotes: b"\"'`",
    multiline: b"`",
    // An exported name is capitalised, so a capital says nothing of a type.
    capitals: false,
    ..C_LIKE
};

static WGSL: Profile = Profile {
    dialect: Dialect::Annotated,
    keywords: Words(
        "alias break case const const_assert continue continuing default diagnostic discard else enable \
        fn for if let loop override requires return struct switch var while function private workgroup \
        uniform storage read write read_write",
    ),
    types: Words(
        "bool f16 f32 i32 u32 vec2 vec3 vec4 vec2f vec3f vec4f vec2i vec3i vec4i vec2u vec3u vec4u \
        vec2h vec3h vec4h mat2x2 mat2x3 mat2x4 mat3x2 mat3x3 mat3x4 mat4x2 mat4x3 mat4x4 mat2x2f \
        mat3x3f mat4x4f array atomic ptr sampler sampler_comparison texture_1d texture_2d \
        texture_2d_array texture_3d texture_cube texture_multisampled_2d texture_depth_2d \
        texture_storage_2d",
    ),
    constants: Words("true false"),
    functions: Words("fn"),
    declares: Words("struct alias"),
    quotes: b"\"",
    ..C_LIKE
};

static GLSL: Profile = Profile {
    keywords: Words(
        "attribute break buffer case centroid coherent const continue default discard do else flat for \
        highp if in inout invariant layout lowp mediump noperspective out patch precise precision \
        readonly restrict return sample shared smooth struct subroutine switch uniform varying \
        volatile while writeonly",
    ),
    types: Words(
        "void bool int uint float double vec2 vec3 vec4 dvec2 dvec3 dvec4 bvec2 bvec3 bvec4 ivec2 ivec3 \
        ivec4 uvec2 uvec3 uvec4 mat2 mat3 mat4 mat2x2 mat2x3 mat2x4 mat3x2 mat3x3 mat3x4 mat4x2 mat4x3 \
        mat4x4 sampler1D sampler2D sampler3D samplerCube sampler2DShadow sampler2DArray image2D \
        image3D",
    ),
    constants: Words("true false"),
    declares: Words("struct"),
    quotes: b"\"",
    ..C_LIKE
};

static CSS: Profile = Profile {
    dialect: Dialect::Css,
    keywords: Words("and not only from to"),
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
pub(super) fn named(name: &str) -> Option<Language> {
    NAMES.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, language)| *language)
}

impl Profile {
    /// Whether `word` is one of `words`, as the language tells case.
    pub(super) fn lists(&self, words: Words, word: &str) -> bool {
        match self.case {
            Case::Sensitive => words.iter().any(|listed| listed == word),
            Case::Insensitive => words.iter().any(|listed| listed.eq_ignore_ascii_case(word)),
        }
    }
}

impl Words {
    /// Each of its words.
    pub(super) fn iter(self) -> impl Iterator<Item = &'static str> {
        self.0.split_ascii_whitespace()
    }
}
