//! What crosses between a holder and a tool's worker (ADR-0037), and the command line a tool's sheet carries
//! (ADR-0053).

use crate::{Output, ToolInput, ToolOutput, ToolScope, ToolSpec};
use aethereal_actor::{Anyone, Bytes, ProtocolRef, Turn, protocol};
use aethereal_data::config::{Declared, Flagged, Suggested};
use aethereal_data::{Bound, Json, Plain, Schema, SchemaNodes, Str, text};

/// What a tool's worker speaks: each [`Call`], asked of it and answered with [`Called`].
#[protocol(Call(answers = Called))]
pub struct Tooling;

/// A call of `tool`, named as one worker may serve many, with `input` a value of the tool's input schema, as its bytes
/// in a blob (ADR-0042), and who called, as its holder knows it (ADR-0037).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.tools.call")]
pub struct Call {
    pub tool: Str,
    pub input: Bytes,
    pub caller: Caller,
}

/// Who a call came from, as the holder that forwards it knows it (ADR-0037). Its holder says it, never the caller: a
/// tool's input names no caller, so none can claim to be another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "aether.tools.caller")]
pub enum Caller {
    /// The holder's own side: a call on the hub's own port, which stays on the loopback, or one an engine's `Tools`
    /// forwards from its link or an actor of its own.
    Owner,
    /// The session numbered `session`, as a stack's layer names it by the credential it bears. It is not the owner, so
    /// a tool kept to the owner refuses it.
    Session { session: u32 },
    /// A caller a stack's layers placed in `scope`, a table apart from the global one, minted by the actor that
    /// offers to it ([`ToolScope::of`]): it sees and calls only the tools offered with [`OfferScoped`] to that scope,
    /// and is neither the owner nor a session, so a tool kept to either refuses it.
    Scoped { scope: ToolScope },
}

/// What a call came to.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.tools.called")]
pub enum Called {
    /// A value of the tool's output schema, as its bytes in a blob (ADR-0042).
    Output(Bytes),
    /// A PNG, in a blob, and `text` for the agent to read beside it: what it cannot read off the pixels (ADR-0043).
    Image { png: Bytes, text: Str },
    /// The tool could not do it, and says why, for the agent to read.
    Refused(Str),
}

impl Called {
    /// The output whose bytes, a value of the tool's output schema, are `bytes`, put in `turn`: refused, for the agent
    /// to read, when the engine has no room to hold it (ADR-0014). A buffer the turn handed out is put without a copy.
    /// The turn is of either color, as a tool's blocking child may answer the call its tool forwards it (ADR-0072).
    pub fn output<A, M>(turn: &mut Turn<'_, A, Anyone, M>, bytes: Vec<u8>) -> Self {
        turn.put(bytes).map_or_else(|_| Self::Refused(text!("the engine had no room to hold the output")), Self::Output)
    }

    /// The image whose PNG is `png`, put in `turn`, with `text` beside it: refused, for the agent to read, when the
    /// engine has no room to hold it (ADR-0014).
    pub fn image<A>(turn: &mut Turn<'_, A>, png: Vec<u8>, text: Str) -> Self {
        turn.put(png).map_or_else(
            |_| Self::Refused(text!("the engine had no room to hold the image")),
            |png| Self::Image { png, text },
        )
    }
}

/// One tool as a worker offers it: its name, what it does, what it takes and the flags its command line is typed
/// with (ADR-0053), and what it answers with.
///
/// A tool with no flags takes its input as one JSON word, or none for an input of no fields. A holder refuses an offer
/// whose flags do not fit the input, so a tool's command line never drifts from its input ([`Offered::BadFlags`]).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.tool_sheet")]
pub struct ToolSheet {
    pub name: Str,
    pub description: Str,
    pub input: ToolInput,
    /// The input's fields a command line fills, in declared order, as its `#[flag]`s mark them.
    pub flags: Vec<ToolFlag>,
    pub output: Output,
}

impl ToolSheet {
    /// The sheet of the tool `name`, doing what `description` says, whose input is `I`, typed with the flags `I`'s
    /// fields mark (ADR-0053), and answering with `output`.
    #[must_use]
    pub fn of<I: Flagged>(name: Str, description: Str, output: Output) -> Self {
        let flags = I::FIELDS.iter().filter_map(ToolFlag::of).collect();

        Self { flags, ..Self::json::<I>(name, description, output) }
    }

    /// The sheet of the tool `name`, doing what `description` says, whose input is `I`, typed as one JSON word, or
    /// none for an input of no fields; and answering with `output`.
    #[must_use]
    pub fn json<I: Schema>(name: Str, description: Str, output: Output) -> Self {
        Self { name, description, input: ToolInput::Schema(SchemaNodes::of(&I::SHAPE)), flags: Vec::new(), output }
    }

    /// The sheet of the tool `name`, doing what `description` says, whose input is JSON that `input_schema`, a JSON
    /// Schema of an object, describes, typed as one JSON word, or none for `{}`; and answering with `output`. For a
    /// worker whose tools are known only as it runs, with no type of its own to name.
    #[must_use]
    pub const fn raw_json(name: Str, description: Str, input_schema: Json, output: Output) -> Self {
        Self { name, description, input: ToolInput::JsonSchema(input_schema), flags: Vec::new(), output }
    }

    /// The sheet of the tool `T`, from its [`ToolSpec`], typed with the flags its input's fields mark (ADR-0053).
    #[must_use]
    pub fn of_spec<T: ToolSpec<Input: Flagged>>() -> Self {
        Self::of::<T::Input>(Str::from_static(T::NAME), Str::from_static(T::DOC), T::Output::output())
    }

    /// The sheet of the tool `T`, from its [`ToolSpec`], its input typed as one JSON word, or none for an input of no
    /// fields.
    #[must_use]
    pub fn json_spec<T: ToolSpec>() -> Self {
        Self::json::<T::Input>(Str::from_static(T::NAME), Str::from_static(T::DOC), T::Output::output())
    }
}

/// One flag of a tool's command line: the input's field it fills, how it is typed, and the field's doc comment, its
/// help (ADR-0053). Plain data, so it crosses the link with the sheet.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.tool_flag")]
pub struct ToolFlag {
    /// The name of the input's field.
    pub field: Str,
    /// How the flag is typed.
    pub typed: Typed,
    /// The field's doc comment.
    pub doc: Str,
}

impl ToolFlag {
    /// The flag `declared` suggests: none for a field with no `#[flag]`.
    fn of(declared: &Declared) -> Option<Self> {
        let typed = match declared.flag {
            Suggested::NoFlag => return None,
            Suggested::Position => Typed::Position,
            Suggested::Long { long } => Typed::Long { long: Str::from_static(long) },
            Suggested::LongAndShort { long, short } => Typed::LongAndShort { long: Str::from_static(long), short },
        };

        Some(Self { field: Str::from_static(declared.name), typed, doc: Str::from_static(declared.doc) })
    }
}

/// How a tool's flag is typed (ADR-0053).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.typed")]
pub enum Typed {
    /// As the next bare word, in declared order.
    Position,
    /// As `--long value`, or `--long=value`; a switch alone, or `--no-long`.
    Long { long: Str },
    /// As `--long`, or as `-short value`.
    LongAndShort { long: Str, short: char },
}

/// Tools to hold, all or none, and the worker each call of them is asked of.
#[derive(Debug, Bound)]
#[kind(name = "aether.tools.offer")]
pub struct Offer {
    pub tools: Vec<ToolSheet>,
    pub worker: ProtocolRef<Tooling>,
}

/// What an offer came to. Anything but `Yes` holds none of its tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.offered")]
pub enum Offered {
    /// Held.
    Yes,
    /// A name is already held, or is in the offer twice.
    Taken,
    /// It would take the holder past its most tools.
    Full,
    /// An input's JSON form is not an object, as a call's arguments are; or a JSON Schema given as an input describes
    /// no object.
    NotAnObject,
    /// A name is outside what MCP asks of one: 1 to 128 of ASCII letters, digits, `_`, `-`, and `.`.
    BadName,
    /// A schema it lists has no JSON Schema: it is too deep or too large, or a map's key is not a key shape; or a
    /// JSON Schema given takes more than its budget to read.
    Unwritable,
    /// A tool's flags do not fit its input (ADR-0053): a flag names a field the input lacks, two flags share a name
    /// or a field, a field read by position is a switch or must be given after one that may be left out, or a field
    /// that must be given has no flag.
    BadFlags,
}

/// A tool to stop holding, when `worker` is the worker that holds it: another's of the same name stays.
#[derive(Debug, Clone, Bound)]
#[kind(name = "aether.tools.withdraw")]
pub struct Withdraw {
    pub tool: Str,
    pub worker: ProtocolRef<Tooling>,
}

/// Tools to hold in `scope`, all or none, and the worker each call of them is asked of: seen and called only by a
/// caller of that scope, [`Caller::Scoped`]. A name is taken in one scope apart from every other and from the global
/// table.
#[derive(Debug, Bound)]
#[kind(name = "aether.tools.offer_scoped")]
pub struct OfferScoped {
    pub scope: ToolScope,
    pub tools: Vec<ToolSheet>,
    pub worker: ProtocolRef<Tooling>,
}

/// A tool to stop holding in `scope`, when `worker` is the worker that holds it there.
#[derive(Debug, Clone, Bound)]
#[kind(name = "aether.tools.withdraw_scoped")]
pub struct WithdrawScoped {
    pub scope: ToolScope,
    pub tool: Str,
    pub worker: ProtocolRef<Tooling>,
}

/// Tools to replace every tool `worker` currently holds, all or none, and the worker each call of them is asked of.
/// On refusal, every tool `worker` held before stays; an empty `tools` withdraws every tool `worker` holds.
#[derive(Debug, Bound)]
#[kind(name = "aether.tools.replace_offer")]
pub struct ReplaceOffer {
    pub tools: Vec<ToolSheet>,
    pub worker: ProtocolRef<Tooling>,
}

/// Tools to replace every tool `worker` currently holds in `scope`, all or none, and the worker each call of them is
/// asked of. On refusal, every tool `worker` held in `scope` before stays; an empty `tools` withdraws every tool
/// `worker` holds in `scope` and drops `scope` when none remain.
#[derive(Debug, Bound)]
#[kind(name = "aether.tools.replace_offer_scoped")]
pub struct ReplaceOfferScoped {
    pub scope: ToolScope,
    pub tools: Vec<ToolSheet>,
    pub worker: ProtocolRef<Tooling>,
}
