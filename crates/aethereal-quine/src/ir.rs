//! Typed Core IR for Quine (ADR-0066 §4).
//!
//! Every accepted Quine module lowers into this small, explicit, fully typed IR before WebAssembly emission. The
//! backend matches every enum here exhaustively (zero `_ => {}` wildcards), ensuring no accepted language construct
//! can silently drop work or diverge from Rust semantics.

use aethereal_actor::section;
use aethereal_data::{KindId, KindName, SchemaNodes};

/// Index of a user-defined struct in [`Module::structs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StructId(pub usize);

/// Index of a user-defined enum in [`Module::enums`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EnumId(pub usize);

/// Index of a compiled function in [`Module::functions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FuncId(pub usize);

/// Index of a local variable inside a [`Func`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalId(pub usize);

/// Identifier for a structured loop (`loop`, `while`, or desugared `for`) inside a [`Func`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoopId(pub usize);

/// Index into [`Module::passive_data`] for an embedded UTF-8 static literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DataBlobId(pub usize);

/// Fixed-width integer types supported in Quine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntType {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
}

impl IntType {
    /// Whether this integer type is signed.
    #[must_use]
    pub const fn is_signed(self) -> bool {
        matches!(self, Self::I8 | Self::I16 | Self::I32 | Self::I64)
    }

    /// Bit width of this integer type (`8`, `16`, `32`, or `64`).
    #[must_use]
    pub const fn bits(self) -> u32 {
        match self {
            Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I32 | Self::U32 => 32,
            Self::I64 | Self::U64 => 64,
        }
    }

    /// Byte size of this integer type (`1`, `2`, `4`, or `8`).
    #[must_use]
    pub const fn bytes(self) -> u32 {
        self.bits() / 8
    }

    /// Inclusive minimum value representable by this integer type.
    #[must_use]
    pub const fn min_value(self) -> i128 {
        match self {
            Self::I8 => i8::MIN as i128,
            Self::I16 => i16::MIN as i128,
            Self::I32 => i32::MIN as i128,
            Self::I64 => i64::MIN as i128,
            Self::U8 | Self::U16 | Self::U32 | Self::U64 => 0,
        }
    }

    /// Inclusive maximum value representable by this integer type.
    #[must_use]
    pub const fn max_value(self) -> i128 {
        match self {
            Self::I8 => i8::MAX as i128,
            Self::U8 => u8::MAX as i128,
            Self::I16 => i16::MAX as i128,
            Self::U16 => u16::MAX as i128,
            Self::I32 => i32::MAX as i128,
            Self::U32 => u32::MAX as i128,
            Self::I64 => i64::MAX as i128,
            Self::U64 => u64::MAX as i128,
        }
    }
}

/// Floating-point types supported in Quine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FloatType {
    F32,
    F64,
}

impl FloatType {
    /// Byte size (`4` or `8`).
    #[must_use]
    pub const fn bytes(self) -> u32 {
        match self {
            Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}

/// Fully resolved Core IR type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Unit,
    Never,
    Bool,
    Char,
    Int(IntType),
    Float(FloatType),
    Struct(StructId),
    Enum(EnumId),
    Tuple(Vec<Self>),
    Option(Box<Self>),
    Result { ok: Box<Self>, err: Box<Self> },
    Time,
    WallTime,
    Level,
    Upgrade,
    Why,
    Fault,
    TakeOverError,
    ActorRef,
    Held(Box<Self>),
    Answered(Box<Self>),
    Ended,
    Portable(StructId),
    Ref { mutable: bool, inner: Box<Self> },
    TurnCtx,
    BeginningCtx,
    EndingCtx,
    StaticStr,
}

/// One field of a user-defined struct or struct-enum variant.
#[derive(Debug, Clone)]
pub struct FieldDef {
    pub name: String,
    pub ty: Type,
}

/// User-defined or catalog-imported struct definition.
#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub is_tuple: bool,
    pub is_copy: bool,
    pub fields: Vec<FieldDef>,
    pub kind_name: Option<KindName>,
    pub kind_id: Option<KindId>,
    pub schema: Option<SchemaNodes>,
}

/// One variant of a user-defined enum.
#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub selector: u32,
    pub is_named: bool,
    pub fields: Vec<FieldDef>,
}

/// User-defined or catalog-imported enum definition.
#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub is_copy: bool,
    pub variants: Vec<VariantDef>,
    pub kind_name: Option<KindName>,
    pub kind_id: Option<KindId>,
    pub schema: Option<SchemaNodes>,
}

/// A local variable slot declared inside a [`Func`].
#[derive(Debug, Clone)]
pub struct LocalDecl {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
    pub addr_taken: bool,
}

/// A compiled user function or inherent method.
#[derive(Debug, Clone)]
pub struct Func {
    pub name: String,
    /// Number of leading entries in `locals` that are function parameters.
    pub param_count: usize,
    pub ret_ty: Type,
    pub locals: Vec<LocalDecl>,
    pub body: Block,
}

/// A lexical block of statements ending in an optional tail expression.
#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub ty: Type,
}

/// Core IR statements.
#[derive(Debug, Clone)]
pub enum Stmt {
    Let { local: LocalId, init: Option<Expr> },
    Assign { place: Place, value: Expr },
    Expr(Expr),
    Return(Option<Expr>),
    Break { label: LoopId, value: Option<Expr> },
    Continue { label: LoopId },
    While { label: LoopId, cond: Expr, body: Block },
    Loop { label: LoopId, body: Block },
}

/// Assignable / addressable storage location.
#[derive(Debug, Clone)]
pub struct Place {
    pub base: LocalId,
    pub projections: Vec<Projection>,
    pub ty: Type,
}

/// One step projecting through a [`Place`].
#[derive(Debug, Clone)]
pub enum Projection {
    Deref { inner_ty: Type },
    Field { index: usize, field_ty: Type },
    TupleIndex { index: usize, elem_ty: Type },
}

/// Unary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

/// Non-short-circuiting binary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Short-circuiting boolean operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicalOp {
    And,
    Or,
}

/// Built-in integer inherent methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntMethod {
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    WrappingNeg,
    WrappingShl,
    WrappingShr,
    SaturatingAdd,
    SaturatingSub,
    SaturatingMul,
    Abs,
    Min,
    Max,
    Clamp,
    CountOnes,
    LeadingZeros,
    TrailingZeros,
}

/// Built-in float inherent methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatMethod {
    Round,
    Min,
    Max,
    Clamp,
    Abs,
    Floor,
    Ceil,
    Trunc,
    Sqrt,
    Sin,
    Cos,
    Hypot,
    Exp,
    Log2,
    MulAdd,
    IsNan,
    IsInfinite,
    IsFinite,
    ToBits,
}

/// How `?` propagates early exit inside the enclosing function.
#[derive(Debug, Clone)]
pub enum TryKind {
    /// Scrutinee is `Option<T>`, enclosing function returns `Option<_>`.
    Option { inner_ty: Type },
    /// Scrutinee is `Result<T, E>`, enclosing function returns `Result<_, E>`.
    ResultSameErr { ok_ty: Type, err_ty: Type },
}

/// Pattern matched in a `match` arm.
#[derive(Debug, Clone)]
pub enum Pattern {
    Wild,
    Binding { local: LocalId, ty: Type },
    Bool(bool),
    Char(char),
    Int { ty: IntType, value: i128 },
    IntRange { ty: IntType, start: i128, end: i128, inclusive: bool },
    OptionNone,
    OptionSome { inner: Box<Self>, inner_ty: Type },
    ResultOk { inner: Box<Self>, ok_ty: Type, err_ty: Type },
    ResultErr { inner: Box<Self>, ok_ty: Type, err_ty: Type },
    AnsweredYes { inner: Box<Self>, inner_ty: Type },
    AnsweredNo,
    EnumVariant { enum_id: EnumId, variant: usize, fields: Vec<(usize, Self)> },
    Struct { struct_id: StructId, fields: Vec<(usize, Self)> },
    Tuple { elems: Vec<Self>, elem_tys: Vec<Type> },
    Or(Vec<Self>),
}

/// One arm of a `match` expression.
#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
}

/// Actor, engine, and runtime helper operations lowered explicitly into `quine_runtime.wasm` calls.
#[derive(Debug, Clone)]
pub enum TurnOp {
    Log {
        level: Box<Expr>,
        msg: Box<Expr>,
    },
    Now,
    WallTime,
    Me,
    Source,
    Close,
    Watch {
        target: Box<Expr>,
    },
    Subscribe {
        stage_kind_id: u64,
    },
    Unsubscribe {
        stage_kind_id: u64,
    },
    Resolve {
        path: Box<Expr>,
    },
    Send {
        target: Box<Expr>,
        kind_id: u64,
        msg: Box<Expr>,
        msg_ty: Type,
    },
    Ask {
        target: Box<Expr>,
        kind_id: u64,
        req: Box<Expr>,
        req_ty: Type,
        answer_kind_id: u64,
        ctx: Box<Expr>,
        ctx_ty: Type,
        due_nanos: Option<Box<Expr>>,
    },
    Hold {
        answer_kind_id: u64,
        answer_ty: Type,
    },
    Answer {
        held: Box<Expr>,
        answer_kind_id: u64,
        reply: Box<Expr>,
        reply_ty: Type,
    },
    FaultBare {
        kind_id: u64,
    },
    FaultOf {
        kind_id: u64,
        payload: Box<Expr>,
        payload_ty: Type,
    },
    TakeOverErrorMissing {
        blob: DataBlobId,
    },
    TakeOverErrorUnwritten,
    OldField {
        struct_id: StructId,
        field_index: usize,
        name_blob: DataBlobId,
        field_ty: Type,
    },
    TimeNanos(Box<Expr>),
    WallTimeMillis(Box<Expr>),
    EndedActor(Box<Expr>),
    EndedIsClosed(Box<Expr>),
    EndedIsFailed(Box<Expr>),
    EndedIsEarlier(Box<Expr>),
    OptionIsSome {
        opt: Box<Expr>,
        inner_ty: Type,
    },
    OptionIsNone {
        opt: Box<Expr>,
        inner_ty: Type,
    },
    OptionUnwrapOr {
        opt: Box<Expr>,
        default: Box<Expr>,
        inner_ty: Type,
    },
    ResultIsOk {
        res: Box<Expr>,
        ok_ty: Type,
        err_ty: Type,
    },
    ResultIsErr {
        res: Box<Expr>,
        ok_ty: Type,
        err_ty: Type,
    },
    ResultUnwrapOr {
        res: Box<Expr>,
        default: Box<Expr>,
        ok_ty: Type,
        err_ty: Type,
    },
    EnumConst {
        value: u32,
        ty: Type,
    },
}

/// Core IR expressions.
#[derive(Debug, Clone)]
pub enum Expr {
    Unit,
    Bool(bool),
    Char(char),
    Int { ty: IntType, value: i128 },
    Float { ty: FloatType, value: f64 },
    StaticStr(DataBlobId),
    Load(Place),
    AddrOf { mutable: bool, place: Place },
    Unary { op: UnOp, expr: Box<Self>, ty: Type },
    Binary { op: BinOp, lhs: Box<Self>, rhs: Box<Self>, operand_ty: Type, rhs_ty: Type, result_ty: Type },
    Logical { op: LogicalOp, lhs: Box<Self>, rhs: Box<Self> },
    Cast { expr: Box<Self>, from: Type, to: Type },
    IntMethod { method: IntMethod, receiver: Box<Self>, args: Vec<Self>, ty: IntType, result_ty: Type },
    FloatMethod { method: FloatMethod, receiver: Box<Self>, args: Vec<Self>, ty: FloatType, result_ty: Type },
    StructLit { struct_id: StructId, fields: Vec<Self> },
    TupleLit { elems: Vec<Self>, ty: Type },
    EnumLit { enum_id: EnumId, variant: usize, fields: Vec<Self> },
    OptionNone { inner_ty: Type },
    OptionSome { value: Box<Self>, inner_ty: Type },
    ResultOk { value: Box<Self>, ok_ty: Type, err_ty: Type },
    ResultErr { error: Box<Self>, ok_ty: Type, err_ty: Type },
    Call { func: FuncId, args: Vec<Self>, ret_ty: Type },
    Block(Block),
    If { cond: Box<Self>, then_branch: Block, else_branch: Option<Block>, ty: Type },
    Match { scrutinee: Box<Self>, scrutinee_ty: Type, arms: Vec<MatchArm>, ty: Type },
    Try { expr: Box<Self>, kind: TryKind, ok_ty: Type },
    LoopExpr { label: LoopId, body: Block, ty: Type },
    TurnCall(TurnOp),
}

/// Dispatch classification for an actor handler method (ADR-0059).
#[derive(Debug, Clone)]
pub enum ActorHandlerKind {
    Request { mail_kind_id: u64, mail_ty: Type, answer_kind_id: u64, answer_ty: Type, returns_later: bool },
    Tell { mail_kind_id: u64, mail_ty: Type },
    Answer { answer_kind_id: u64, answer_ty: Type, ctx_ty: Type },
    On { stage_kind_id: u64, stage_ty: Type },
    Ended,
    Others,
}

/// One lowered handler belonging to an [`ActorIr`].
#[derive(Debug, Clone)]
pub struct ActorHandlerIr {
    pub func: FuncId,
    pub kind: ActorHandlerKind,
    pub takes_turn: bool,
}

/// Lowered actor metadata and entry-point bindings.
#[derive(Debug, Clone)]
pub struct ActorIr {
    pub struct_id: StructId,
    pub declared: section::Made,
    pub config_ty: Type,
    pub begin_func: FuncId,
    pub begin_takes_ctx: bool,
    pub end_func: Option<FuncId>,
    pub end_takes_ctx: bool,
    pub upgrade_func: Option<FuncId>,
    pub take_over_func: Option<FuncId>,
    pub handlers: Vec<ActorHandlerIr>,
}

/// Complete checked and lowered Quine module ready for WebAssembly emission.
#[derive(Debug, Clone)]
pub struct Module {
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub functions: Vec<Func>,
    pub actors: Vec<ActorIr>,
    /// Static byte blobs (UTF-8 string literals, field names) appended as WASM passive data segments.
    pub passive_data: Vec<Vec<u8>>,
}
