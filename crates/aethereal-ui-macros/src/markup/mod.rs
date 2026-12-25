//! The markup `view!` and `widget!` share (ADR-0056: Markup): an element is a widget's type and its braces, holding
//! its settings, `name: value`, and its events, `name => call`, separated by commas, then its children and its text.
//!
//! ```text
//! tokens ──parse──> Element ──check (Names: what a reference may name in this macro)──> errors at their tokens
//!                      └──emit (Owner: a screen's view or a composite's tree)──> Node, built by the runtime's own calls
//! ```
//!
//! An event of a screen calls a method, `click => self.select(item.id)`, or runs an inline closure in the screen's
//! place, `click => || self.wide = !self.wide`, or with what the widget hands, `change => |v| self.body = v`, which no
//! method `#[events]` declares.
//!
//! An element that starts with `self` places a part its holder keeps in that field, `self.paint: Paint { palette:
//! self.palette, out => self.painted() }`: its settings are the part's props, and its one event, `out`, takes what the
//! part hands up.
//!
//! A lowercase name is a keyword: the element `child`, and the settings `style`, `show`, `items`, `drag`, and `name`,
//! and the events `drop`, `drop_accepted`, and `drop_outside`, which belong to the node rather than the widget; and
//! `memo`, written alone among the settings, which keeps a composite while what the markup writes into it stands. Every
//! other name is a field of the widget's type.

mod check;
mod emit;
mod parse;
mod reference;
mod text;

pub use check::{Names, Scope, check};
pub use emit::{Emitter, Mounted, Named, Owner, variant};
pub use reference::{Head, Reference};

use crate::style::Property;
use proc_macro2::{Span, TokenStream};
use syn::spanned::Spanned;
use syn::{ExprClosure, Ident, LitStr, Path, Token};
use text::{Text, Wording};

/// One element of markup: a widget, or the slot of a child actor, with what its markup gives it.
pub struct Element {
    pub kind: Kind,
    /// The whole element, for an error about it as a whole.
    pub span: Span,
    /// Its `name: value` settings that are fields of its widget, in order.
    pub fields: Vec<Field>,
    /// Its `name => call` events that are fields of its widget, in order.
    pub events: Vec<Event>,
    pub look: Look,
    pub naming: Naming,
    pub shown: Shown,
    pub repeat: Repeat,
    pub drag: Drag,
    pub drop: Dropping,
    pub accepted: Raising,
    pub outside: Raising,
    pub rest: Rest,
    pub memo: Memo,
    pub children: Vec<Self>,
    /// Its text, the string literal among its children or a choice of two: none for an element whose markup writes
    /// none.
    pub text: Option<Wording>,
}

/// What an element is.
pub enum Kind {
    /// A widget, by the path of its type.
    Widget(Path),
    /// The keyword `child`: the slot of a child actor the screen holds.
    Child(Ident),
    /// A part the screen, or a part, holds in a field: `self.paint: Paint { … }`.
    Part(Embed),
    /// A stateless subview of the same screen mounted in markup: `subview titlebar::Titlebar { … }`.
    Subview(Mount),
}

/// A subview placed in markup: the `subview` keyword and the subview's type path.
pub struct Mount {
    pub keyword: Ident,
    /// The subview's type, by its path.
    pub subview: Path,
}

impl Mount {
    /// Its variant name in the enclosing event and node enums, from the last segment of its type path.
    pub fn variant(&self) -> Ident {
        self.subview.segments.last().map_or_else(|| self.keyword.clone(), |last| last.ident.clone())
    }

    /// Its type path written as a string for docs and error messages.
    pub fn written(&self) -> String {
        self.subview.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>().join("::")
    }
}

/// A part placed in markup: the field of its holder that holds it, `self.paint`, or holds it while it is `Some`,
/// `self.detail?`; and its type, which names its event type and its props, as the macro cannot see the field's.
pub struct Embed {
    pub this: Token![self],
    /// The fields from `self` to the part, outermost first.
    pub fields: Vec<Ident>,
    /// Whether the field is an `Option` of the part, built and taking events only while it is `Some`: `?`.
    pub optional: Option<Token![?]>,
    /// The part's type, by its path.
    pub part: Path,
}

impl Embed {
    /// The field that holds it: `self.paint`, `self.browser.detail`.
    pub fn place(&self) -> TokenStream {
        let this = &self.this;
        let fields = &self.fields;

        quote::quote!(#this #(.#fields)*)
    }

    /// The field that holds it, as the markup writes it: `self.browser.detail`.
    pub fn written(&self) -> String {
        let fields: Vec<String> = self.fields.iter().map(Ident::to_string).collect();

        format!("self.{}", fields.join("."))
    }

    /// Its variant in its holder's event enum, from the fields that hold it: `self.paint` is `Paint`, and
    /// `self.browser.detail` is `BrowserDetail`.
    pub fn variant(&self) -> Ident {
        let joined = self.fields.iter().map(Ident::to_string).collect::<Vec<_>>().join("_");
        let span = self.fields.last().map_or_else(|| self.this.span, Ident::span);

        variant(&Ident::new(&joined, span))
    }

    /// The path of its props' type, `{Part}Props` beside the part's: `paint::Paint` is `paint::PaintProps`.
    pub fn props(&self) -> Path {
        let mut props = self.part.clone();
        if let Some(last) = props.segments.last_mut() {
            last.ident = quote::format_ident!("{}Props", last.ident, span = last.ident.span());
        }

        props
    }
}

/// A setting that is a field of the widget: `name: value`.
pub struct Field {
    pub name: Ident,
    pub value: Value,
}

/// A setting's value: a literal, parsed by the field's type, a reference, a pure helper, or a choice of two.
pub enum Value {
    /// A string literal, turned into the field's type as it is set.
    Text(LitStr),
    /// A string literal with holes, `"Tab {index}"`, formatted into the field's type, a `Str` or a `String`, as it is
    /// set.
    Template(Text),
    /// Any other literal, a number or a flag, written as it is.
    Literal(TokenStream),
    Reference(Reference),
    /// An associated function of a Rust type, called with conditions: `Tone::raised_if(self.wide)`. It computes from
    /// what it is handed alone, so the view's logic stays in Rust and the markup names it.
    Helper(Helper),
    /// One of two values, as a condition holds: `if self.wide { Tone::Raised } else { Tone::Neutral }`.
    Choice(Box<Choice<Self>>),
}

/// An associated function of a Rust type and the conditions it is called with: `Tone::when(self.paused, Tone::Mark,
/// Tone::Neutral)`. Each argument is copied, as an event's are.
pub struct Helper {
    /// Its path, of more than one segment: the type, then the function.
    pub path: Path,
    pub arguments: Vec<Condition>,
}

/// One of two things, as a condition holds: `if condition { then } else { otherwise }`.
pub struct Choice<T> {
    pub condition: Condition,
    pub then: T,
    pub otherwise: T,
}

/// An event that is a field of the widget: `name => call`.
pub struct Event {
    pub name: Ident,
    pub call: Call,
}

/// One copied argument passed in an event binding: a literal (`0`, `true`) or a reference (`item.id`, `Tool::Pen`).
pub enum CallArg {
    Literal(TokenStream),
    Reference(Reference),
}

/// What an event names.
pub enum Call {
    /// A method of the screen, and the arguments the view copies: `self.select(item.id)` or `self.pick_size(0)`.
    Method { this: Token![self], method: Ident, arguments: Vec<CallArg> },
    /// One of a composite's `raises`, passed on: `click`.
    Raise(Ident),
    /// An inline closure, run in the screen's place when the event is taken: `|| self.wide = !self.wide`, or with what
    /// the widget hands, `|v| self.body = v`.
    Closure(ExprClosure),
}

/// The style an element names.
pub enum Look {
    /// None: the default style.
    Unstyled,
    /// A style function, called: `style: title`, `style: kit::btn(&self.palette)`.
    Named(Styled),
    /// A style function, called and extended for this element alone: `style: grid { columns: 6 }`,
    /// `style: kit::sheet(&self.palette) { width: self.preview_width() }`.
    Extended(Styled, Vec<Property>),
}

/// A style function, by its path, and the arguments it is called with, none for a style that takes nothing.
pub struct Styled {
    pub path: Path,
    pub arguments: Vec<StyleArg>,
}

/// One argument a style is called with, written as it is: the style takes what its function declares.
pub enum StyleArg {
    /// `0`, `true`.
    Literal(TokenStream),
    /// `self.palette()`, or a composite's param, `tint`.
    Reference(Reference),
    /// `&self.palette`, `&palette`.
    Borrowed(Token![&], Reference),
}

impl StyleArg {
    /// The reference it reads, if it reads one.
    pub const fn reference(&self) -> Option<&Reference> {
        match self {
            Self::Literal(_) => None,
            Self::Reference(read) | Self::Borrowed(_, read) => Some(read),
        }
    }
}

/// Whether a screen's code finds an element by a name.
pub enum Naming {
    Unnamed,
    /// It is, by this name: `name: prompt`, the variant `Prompt` of the screen's node enum.
    Named(Ident),
}

/// A boolean condition in `show:`, an inline `if`, or a helper's argument: a reference, its negation, or
/// equality/inequality against a value.
pub enum Condition {
    /// `show: self.unlocked()`
    True(Reference),
    /// `show: !self.expanded`
    Not(Token![!], Reference),
    /// `show: self.tab == BarTab::New`
    Equal(Reference, Value),
    /// `show: self.tab != BarTab::New`
    NotEqual(Reference, Value),
}

impl Condition {
    /// Where this condition starts, for spans on generated `if` statements.
    pub fn span(&self) -> Span {
        match self {
            Self::True(reference) | Self::Equal(reference, ..) | Self::NotEqual(reference, ..) => reference.span(),
            Self::Not(bang, _) => bang.span,
        }
    }

    /// The `bool` it computes, its references written as they are.
    pub fn expression(&self) -> TokenStream {
        match self {
            Self::True(read) => quote::quote!(#read),
            Self::Not(_, read) => quote::quote!(!(#read)),
            Self::Equal(lhs, rhs) => {
                let rhs = emit::compared(rhs);
                quote::quote!(#lhs == #rhs)
            }
            Self::NotEqual(lhs, rhs) => {
                let rhs = emit::compared(rhs);
                quote::quote!(#lhs != #rhs)
            }
        }
    }
}

/// When an element is in the tree.
pub enum Shown {
    Always,
    /// While a condition holds: `show: self.unlocked()`, `show: !self.expanded`, or `show: self.tab == Tab::New`.
    While(Condition),
    /// While an `Option` is `Some`, its value named by a local: `show: self.selected_item() as item`.
    Bound(Reference, Ident),
}

/// How many times an element's one child is built.
pub enum Repeat {
    /// Each child once, at its place in the markup.
    Once,
    /// Its one child once for each item of `list`, named `local`, told apart by `key`.
    Items { list: Reference, local: Ident, key: Reference },
}

/// Whether an element is dragged.
pub enum Drag {
    Fixed,
    /// It is, carrying this payload, copied as the view builds: `drag: item.id`.
    Carries(Reference),
}

/// Whether an element takes drops.
pub enum Dropping {
    Refuses,
    /// It does, raising this event with the payload: `drop => self.place(item.slot)`.
    Takes(Call),
}

/// What a drag from an element raises at one of its ends: when a target takes it, its `drop_accepted`, or when nothing
/// does, its `drop_outside`.
pub enum Raising {
    Nothing,
    /// This event, with the payload: `drop_accepted => self.let_go()`, `drop_outside => self.discard()`.
    Raises(Call),
}

impl Raising {
    /// The call it raises, when it raises one.
    pub const fn call(&self) -> Option<&Call> {
        match self {
            Self::Nothing => None,
            Self::Raises(call) => Some(call),
        }
    }
}

/// Whether an element is built at every view, or kept while what its markup writes into it stands.
pub enum Memo {
    Built,
    /// `memo`, written here: a composite in a screen's view, kept by the screen while its inputs stand.
    Kept(Span),
}

/// Whether the fields the markup leaves out take the widget's defaults.
pub enum Rest {
    /// None is left out: the markup writes every field, as a struct literal does.
    Written,
    /// `..`: the rest are its type's `Default`, as a struct literal's `..Default::default()`.
    Defaulted(Span),
}

impl Element {
    /// An element of `kind` at `span` whose markup gives it nothing yet.
    fn bare(kind: Kind, span: Span) -> Self {
        Self {
            kind,
            span,
            fields: Vec::new(),
            events: Vec::new(),
            look: Look::Unstyled,
            naming: Naming::Unnamed,
            shown: Shown::Always,
            repeat: Repeat::Once,
            drag: Drag::Fixed,
            drop: Dropping::Refuses,
            accepted: Raising::Nothing,
            outside: Raising::Nothing,
            rest: Rest::Written,
            memo: Memo::Built,
            children: Vec::new(),
            text: None,
        }
    }

    /// Whether it is the stock widget named `name`, by the last segment of its type's path.
    pub fn is(&self, name: &str) -> bool {
        match &self.kind {
            Kind::Widget(path) => path.segments.last().is_some_and(|last| last.ident == name),
            Kind::Child(_) | Kind::Part(_) | Kind::Subview(_) => false,
        }
    }

    /// The field it sets named `name`, if it sets one.
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// Whether `name` was written either as a field (`name: value`) or as an event (`name => call`).
    pub fn has_setting(&self, name: &str) -> bool {
        self.field(name).is_some() || self.events.iter().any(|event| event.name == name)
    }
}

impl Call {
    /// Where it is written.
    pub fn span(&self) -> Span {
        match self {
            Self::Method { method, .. } => method.span(),
            Self::Raise(name) => name.span(),
            Self::Closure(closure) => closure.span(),
        }
    }
}
