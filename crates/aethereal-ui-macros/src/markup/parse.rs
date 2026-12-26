//! Markup read from tokens (ADR-0056: Markup): `Type { settings, events, children, text }`, its settings and events
//! separated by commas and before its children and text.
//!
//! ```text
//! Grid { style: slots, items: self.items as item key item.id,     settings: name: value, keywords first-class
//!     Text { "{item.name}" }                                       a child: an element; or a text: a string literal
//! }
//! ```

use super::reference::{Reference, SUBSET};
use super::text::{Text, Wording};
use super::{
    Call, CallArg, Choice, Condition, Drag, Dropping, Element, Embed, Event, Field, Helper, Kind, Look, Memo, Mount,
    Naming, Raising, Repeat, Rest, Shown, StyleArg, Styled, Value,
};
use crate::style::Property;
use proc_macro2::Span;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Ident, Lit, LitStr, Path, Token, braced, parenthesized, token};

impl Parse for Element {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let kind = kind(input)?;
        let content;
        let braces = braced!(content in input);
        let mut element = Self::bare(kind, braces.span.join());
        contents(&content, &mut element)?;

        Ok(element)
    }
}

/// What an element is: the keyword `child`, `subview`, a part its holder keeps in a field, or a widget's type,
/// capitalized.
fn kind(input: ParseStream<'_>) -> syn::Result<Kind> {
    if input.peek(Token![self]) {
        return embed(input).map(Kind::Part);
    }
    let fork = input.fork();
    let child_keyword = fork.parse::<Ident>().is_ok_and(|name| name == "child") && fork.peek(token::Brace);
    if child_keyword {
        return input.parse().map(Kind::Child);
    }
    let fork = input.fork();
    let subview_keyword = fork.parse::<Ident>().is_ok_and(|name| name == "subview") && !fork.peek(token::Brace);
    if subview_keyword {
        return mount(input).map(Kind::Subview);
    }
    let text = input.peek(LitStr);
    if text {
        return Err(input.error("a text comes after an element's settings, within its braces"));
    }
    let path: Path = input
        .parse()
        .map_err(|error| syn::Error::new(error.span(), "an element is a widget's type and its braces: `Text { … }`"))?;
    let capital = path.segments.last().is_some_and(|last| last.ident.to_string().starts_with(char::is_uppercase));
    if !capital {
        let message = "an element is named by its widget's type, which is capitalized; the lowercase elements are \
                       `child` and `subview`";
        return Err(syn::Error::new_spanned(&path, message));
    }
    let braced = input.peek(token::Brace);
    if !braced {
        return Err(input.error("an element's settings, children, and text are in its braces: `Text { … }`"));
    }

    Ok(Kind::Widget(path))
}

/// What a subview's element names: `subview path::Name` before its braces.
fn mount(input: ParseStream<'_>) -> syn::Result<Mount> {
    const MOUNTED: &str = "a subview is mounted by its type path: `subview titlebar::Titlebar { … }`";
    let keyword: Ident = input.parse()?;
    let subview = Path::parse_mod_style(input).map_err(|error| syn::Error::new(error.span(), MOUNTED))?;
    let capital = subview.segments.last().is_some_and(|last| last.ident.to_string().starts_with(char::is_uppercase));
    if !capital {
        return Err(syn::Error::new_spanned(&subview, MOUNTED));
    }
    if !input.peek(token::Brace) {
        return Err(input.error(MOUNTED));
    }

    Ok(Mount { keyword, subview })
}

/// What a part's element names: the field that holds it, `self.paint` or, for an `Option`, `self.detail?`, then its
/// type, `: Paint`, before its braces.
fn embed(input: ParseStream<'_>) -> syn::Result<Embed> {
    const PLACED: &str = "a part is placed by the field that holds it and its type: `self.paint: Paint { … }`, or \
                          `self.detail?: Detail { … }` for an `Option`";
    let this = input.parse()?;
    let mut fields = Vec::new();
    while input.peek(Token![.]) {
        input.parse::<Token![.]>()?;
        fields.push(input.parse::<Ident>().map_err(|error| syn::Error::new(error.span(), PLACED))?);
    }
    if fields.is_empty() {
        return Err(input.error(PLACED));
    }
    let optional = input.parse()?;
    input.parse::<Token![:]>().map_err(|error| syn::Error::new(error.span(), PLACED))?;
    let part = Path::parse_mod_style(input).map_err(|error| syn::Error::new(error.span(), PLACED))?;
    let braced = input.peek(token::Brace);
    if !braced {
        return Err(input.error(PLACED));
    }

    Ok(Embed { this, fields, optional, part })
}

/// Where in an element's braces the next item stands: its settings come first, then its children and text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Settings,
    Content,
}

/// The contents of `element`'s braces, read into it.
fn contents(input: ParseStream<'_>, element: &mut Element) -> syn::Result<()> {
    let mut stage = Stage::Settings;
    while !input.is_empty() {
        let rest = input.peek(Token![..]);
        let named = input.peek(Ident) && !input.peek2(Token![::]);
        let setting = named && input.peek2(Token![:]);
        let event = named && input.peek2(Token![=>]);
        let text = input.peek(LitStr) || input.peek(Token![if]);
        let kept = memo_alone(input);
        let children_slot = children_alone(input);
        let braced_children = input.peek(kw::children) && input.peek2(token::Brace);
        if braced_children {
            return Err(input.error("`children` takes no braces: write `children` where the composite's children go"));
        }
        if kept {
            settled(stage, input.span())?;
            let keyword: kw::memo = input.parse()?;
            let twice = matches!(element.memo, Memo::Kept(_));
            if twice {
                return Err(syn::Error::new(keyword.span, "`memo` is given twice"));
            }
            element.memo = Memo::Kept(keyword.span);
            separated(input)?;
        } else if rest {
            settled(stage, input.span())?;
            let dots: Token![..] = input.parse()?;
            element.rest = Rest::Defaulted(dots.spans[0]);
            separated(input)?;
        } else if setting {
            settled(stage, input.span())?;
            let name: Ident = input.parse()?;
            input.parse::<Token![:]>()?;
            set(input, name, element)?;
            separated(input)?;
        } else if event {
            settled(stage, input.span())?;
            let name: Ident = input.parse()?;
            input.parse::<Token![=>]>()?;
            raise(input, name, element)?;
            separated(input)?;
        } else if children_slot {
            stage = Stage::Content;
            let keyword: kw::children = input.parse()?;
            let ident = Ident::new("children", keyword.span);
            element.children.push(Element::bare(Kind::Children(ident), keyword.span));
            input.parse::<Option<Token![,]>>()?;
        } else if text {
            stage = Stage::Content;
            let wording: Wording = input.parse()?;
            let span = wording.span();
            let twice = element.text.replace(wording).is_some();
            if twice {
                return Err(syn::Error::new(span, "an element has one text"));
            }
            input.parse::<Option<Token![,]>>()?;
        } else {
            stage = Stage::Content;
            element.children.push(input.parse()?);
            input.parse::<Option<Token![,]>>()?;
        }
    }

    Ok(())
}

/// The keywords markup writes alone, with no value.
mod kw {
    syn::custom_keyword!(memo);
    syn::custom_keyword!(children);
}

/// Whether the next setting is `memo` written alone: the keyword, then a comma or the end of the braces.
fn memo_alone(input: ParseStream<'_>) -> bool {
    let ahead = input.fork();
    let keyword = ahead.parse::<kw::memo>().is_ok();

    keyword && (ahead.is_empty() || ahead.peek(Token![,]))
}

/// Whether the next content item is the bare `children` slot keyword (not a `children:` field, `children =>` event,
/// or braced `children { ... }`).
fn children_alone(input: ParseStream<'_>) -> bool {
    let ahead = input.fork();
    let keyword = ahead.parse::<kw::children>().is_ok();
    let follow = !ahead.peek(Token![:]) && !ahead.peek(Token![=>]) && !ahead.peek(token::Brace);

    keyword && follow
}

/// Refuses a setting, an event, or a rest after an element's children or text.
fn settled(stage: Stage, span: Span) -> syn::Result<()> {
    match stage {
        Stage::Settings => Ok(()),
        Stage::Content => Err(syn::Error::new(span, "settings and events come before an element's children and text")),
    }
}

/// The comma after a setting or an event, unless it ends the braces.
fn separated(input: ParseStream<'_>) -> syn::Result<()> {
    if input.is_empty() {
        return Ok(());
    }
    let comma = input.peek(Token![,]);
    if !comma {
        let message = format!("a setting or an event ends at a comma; {SUBSET}");
        return Err(input.error(message));
    }
    input.parse::<Token![,]>()?;

    Ok(())
}

/// The setting `name`'s value, read into `element`: one of the keywords, or a field of its widget.
fn set(input: ParseStream<'_>, name: Ident, element: &mut Element) -> syn::Result<()> {
    let twice = || syn::Error::new(name.span(), format!("`{name}` is given twice"));
    match name.to_string().as_str() {
        "style" => {
            let unset = matches!(element.look, Look::Unstyled);
            if !unset {
                return Err(twice());
            }
            element.look = look(input)?;
        }
        "show" => {
            let unset = matches!(element.shown, Shown::Always);
            if !unset {
                return Err(twice());
            }
            element.shown = shown(input)?;
        }
        "items" => {
            let unset = matches!(element.repeat, Repeat::Once);
            if !unset {
                return Err(twice());
            }
            element.repeat = repeat(input)?;
        }
        "drag" => {
            let unset = matches!(element.drag, Drag::Fixed);
            if !unset {
                return Err(twice());
            }
            element.drag = Drag::Carries(input.parse()?);
        }
        "name" => {
            let unset = matches!(element.naming, Naming::Unnamed);
            if !unset {
                return Err(twice());
            }
            let named = input.parse().map_err(|error| syn::Error::new(error.span(), NAME))?;
            element.naming = Naming::Named(named);
        }
        "tooltip" => {
            if element.tooltip.tip.is_some() {
                return Err(twice());
            }
            element.tooltip.tip = Some((name.span(), input.parse()?));
        }
        "tooltip_side" => {
            if element.tooltip.side.is_some() {
                return Err(twice());
            }
            element.tooltip.side = Some((name.span(), input.parse()?));
        }
        "tooltip_delay" => {
            if element.tooltip.delay.is_some() {
                return Err(twice());
            }
            element.tooltip.delay = Some((name.span(), input.parse()?));
        }
        "tooltip_style" => {
            if element.tooltip.box_style.is_some() {
                return Err(twice());
            }
            element.tooltip.box_style = Some((name.span(), look(input)?));
        }
        "tooltip_text_style" => {
            if element.tooltip.text_style.is_some() {
                return Err(twice());
            }
            element.tooltip.text_style = Some((name.span(), look(input)?));
        }
        _ => element.fields.push(Field { name, value: input.parse()? }),
    }

    Ok(())
}

/// The event `name`'s call, read into `element`: a drop, a drag's `drop_accepted` or `drop_outside`, or a field of its
/// widget.
fn raise(input: ParseStream<'_>, name: Ident, element: &mut Element) -> syn::Result<()> {
    let twice = || syn::Error::new(name.span(), format!("`{name}` is given twice"));
    match name.to_string().as_str() {
        "drop" => {
            let unset = matches!(element.drop, Dropping::Refuses);
            if !unset {
                return Err(twice());
            }
            element.drop = Dropping::Takes(input.parse()?);
        }
        "drop_accepted" => {
            let unset = matches!(element.accepted, Raising::Nothing);
            if !unset {
                return Err(twice());
            }
            element.accepted = Raising::Raises(input.parse()?);
        }
        "drop_outside" => {
            let unset = matches!(element.outside, Raising::Nothing);
            if !unset {
                return Err(twice());
            }
            element.outside = Raising::Raises(input.parse()?);
        }
        _ => element.events.push(Event { name, call: input.parse()? }),
    }

    Ok(())
}

impl Parse for Wording {
    /// A text, or `if condition { "…" } else { "…" }`.
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let chosen = input.peek(Token![if]);
        if !chosen {
            return Text::parse(input.parse()?).map(Self::Fixed);
        }
        let choice = choice(input, |branch| {
            let literal = branch
                .parse::<LitStr>()
                .map_err(|error| syn::Error::new(error.span(), "each branch of a text's `if` is a string literal"))?;
            Text::parse(literal)
        })?;

        Ok(Self::Chosen(Box::new(choice)))
    }
}

/// `if condition { then } else { otherwise }`, each branch read by `branch` and alone in its braces.
fn choice<T>(input: ParseStream<'_>, branch: impl Fn(ParseStream<'_>) -> syn::Result<T>) -> syn::Result<Choice<T>> {
    input.parse::<Token![if]>()?;
    let condition = input.parse()?;
    let braced = |input: ParseStream<'_>| {
        let content;
        braced!(content in input);
        let read = branch(&content)?;
        if !content.is_empty() {
            return Err(content.error("a branch of an `if` holds one value"));
        }
        Ok(read)
    };
    let then = braced(input)?;
    input
        .parse::<Token![else]>()
        .map_err(|error| syn::Error::new(error.span(), "an `if` in markup has its `else { … }`: it is a value"))?;
    let otherwise = braced(input)?;

    Ok(Choice { condition, then, otherwise })
}

impl Parse for Condition {
    /// Boolean expression with `||`, `&&`, `!`, parentheses, `==`, `!=`, and references.
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let first = parse_and(input)?;

        parse_or_tail(input, first)
    }
}

/// Continues an `||` chain after `first`.
fn parse_or_tail(input: ParseStream<'_>, mut current: Condition) -> syn::Result<Condition> {
    while input.peek(Token![||]) {
        input.parse::<Token![||]>()?;
        let right = parse_and(input)?;
        current = Condition::Or(Box::new(current), Box::new(right));
    }

    Ok(current)
}

/// Parses an `&&` chain.
fn parse_and(input: ParseStream<'_>) -> syn::Result<Condition> {
    let first = parse_unary(input)?;

    parse_and_tail(input, first)
}

/// Continues an `&&` chain after `first`.
fn parse_and_tail(input: ParseStream<'_>, mut current: Condition) -> syn::Result<Condition> {
    while input.peek(Token![&&]) {
        input.parse::<Token![&&]>()?;
        let right = parse_unary(input)?;
        current = Condition::And(Box::new(current), Box::new(right));
    }

    Ok(current)
}

/// Parses `!cond`, `(cond)`, or `reference [== | != operand]`.
fn parse_unary(input: ParseStream<'_>) -> syn::Result<Condition> {
    if input.peek(Token![!]) {
        let bang = input.parse()?;
        let inner = parse_unary(input)?;
        return Ok(Condition::Not(bang, Box::new(inner)));
    }
    if input.peek(token::Paren) {
        let content;
        let parens = parenthesized!(content in input);
        let inner: Condition = content.parse()?;
        if !content.is_empty() {
            return Err(content.error("unexpected tokens inside parenthesized condition"));
        }
        return Ok(Condition::Group(parens.span.join(), Box::new(inner)));
    }
    let reference = input.parse()?;

    compared(input, reference)
}

/// Finishes parsing a condition that began with `reference` (optional `==`/`!=`, then `&&`, then `||`).
fn condition_from(input: ParseStream<'_>, reference: Reference) -> syn::Result<Condition> {
    let primary = compared(input, reference)?;
    let anded = parse_and_tail(input, primary)?;

    parse_or_tail(input, anded)
}

/// Whether the next token continues a condition (`==`, `!=`, `&&`, or `||`).
fn condition_follows(input: ParseStream<'_>) -> bool {
    input.peek(Token![==]) || input.peek(Token![!=]) || input.peek(Token![&&]) || input.peek(Token![||])
}

/// The condition `reference` starts: compared with an operand after `==` or `!=`, or the reference alone.
fn compared(input: ParseStream<'_>, reference: Reference) -> syn::Result<Condition> {
    if input.peek(Token![==]) {
        input.parse::<Token![==]>()?;
        return Ok(Condition::Equal(reference, Value::parse_operand(input)?));
    }
    if input.peek(Token![!=]) {
        input.parse::<Token![!=]>()?;
        return Ok(Condition::NotEqual(reference, Value::parse_operand(input)?));
    }

    Ok(Condition::True(reference))
}

/// Whether a helper or tuple-struct constructor follows: `Type::func(…)` or `TupleStruct(…)`.
fn helper_ahead(input: ParseStream<'_>) -> bool {
    let ahead = input.fork();
    let path = Path::parse_mod_style(&ahead);

    path.is_ok_and(|path| {
        let multi = path.segments.len() > 1;
        let ctor = path.segments.last().is_some_and(|last| last.ident.to_string().starts_with(char::is_uppercase));
        (multi || ctor) && ahead.peek(token::Paren)
    })
}

impl Parse for Helper {
    /// `Type::function(value, …)` or `TupleCtor(value, …)`.
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let path = Path::parse_mod_style(input)?;
        let content;
        parenthesized!(content in input);
        let arguments = Punctuated::<Value, Token![,]>::parse_terminated(&content)?;

        Ok(Self { path, arguments: arguments.into_iter().collect() })
    }
}

impl Value {
    /// Parses a single value operand without consuming trailing `&&` / `||` / `==` / `!=` operators (used on the
    /// right-hand side of `==` and `!=`).
    fn parse_operand(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.peek(Token![if]) {
            return choice(input, Self::parse).map(|choice| Self::Choice(Box::new(choice)));
        }
        if helper_ahead(input) {
            return input.parse().map(Self::Helper);
        }
        if input.peek(LitStr) {
            let text = Text::parse(input.parse()?)?;
            let value = if text.holes().next().is_none() {
                Self::Text(text.unescaped())
            } else {
                Self::Template(text)
            };
            return Ok(value);
        }
        if literal_ahead(input) {
            return signed(input).map(Self::Literal);
        }

        input.parse().map(Self::Reference)
    }
}

impl Parse for Value {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.peek(Token![if]) {
            return choice(input, Self::parse).map(|choice| Self::Choice(Box::new(choice)));
        }
        if helper_ahead(input) {
            return input.parse().map(Self::Helper);
        }
        if input.peek(LitStr) {
            // A field's literal reads its braces as a widget's text does: holes, or a doubled brace for one.
            let text = Text::parse(input.parse()?)?;
            let value = if text.holes().next().is_none() {
                Self::Text(text.unescaped())
            } else {
                Self::Template(text)
            };
            return Ok(value);
        }
        if literal_ahead(input) {
            return signed(input).map(Self::Literal);
        }
        if input.peek(Token![!]) || input.peek(token::Paren) {
            return input.parse::<Condition>().map(|cond| Self::Condition(Box::new(cond)));
        }
        let reference: Reference = input.parse()?;
        if condition_follows(input) {
            return condition_from(input, reference).map(|cond| Self::Condition(Box::new(cond)));
        }

        Ok(Self::Reference(reference))
    }
}

impl Parse for Call {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        // A closure opens with its parameters' bars, or with a word that comes before them: `move`, `async`, `static`.
        let barred = input.peek(Token![|]) || input.peek(Token![||]);
        let worded = input.peek(Token![move]) || input.peek(Token![async]) || input.peek(Token![static]);
        if barred || worded {
            return input.parse().map(Self::Closure);
        }
        let this = input.peek(Token![self]);
        if this {
            let this = input.parse()?;
            input.parse::<Token![.]>()?;
            let method = input.parse()?;
            let content;
            parenthesized!(content in input);
            let arguments = Punctuated::<CallArg, Token![,]>::parse_terminated_with(&content, call_argument)?;
            return Ok(Self::Method { this, method, arguments: arguments.into_iter().collect() });
        }
        let raise = input.peek(Ident);
        if !raise {
            let message = "an event calls a method of the screen, `click => self.select(item.id)`, runs a closure in its \
                           place, `change => |v| self.body = v`, or in a composite passes on one of its `raises`, \
                           `click => click`";
            return Err(input.error(message));
        }
        let name: Ident = input.parse()?;
        let argument = if input.peek(token::Paren) {
            let content;
            parenthesized!(content in input);
            let args = Punctuated::<Value, Token![,]>::parse_terminated(&content)?;
            let mut iter = args.into_iter();
            let first = iter.next();
            let second = iter.next();
            match (first, second) {
                (None, _) => {
                    let message = format!("`{name}()` needs a payload value, or write `{name}` with no parentheses");
                    return Err(syn::Error::new(name.span(), message));
                }
                (Some(value), None) => Some(Box::new(value)),
                (Some(_), Some(_)) => {
                    let message = format!("`{name}` takes at most one payload value");
                    return Err(syn::Error::new(name.span(), message));
                }
            }
        } else {
            None
        };

        Ok(Self::Raise { name, argument })
    }
}

/// A `style` setting: a style's path, called with arguments in parentheses when it takes them, extended in braces for
/// this element alone.
fn look(input: ParseStream<'_>) -> syn::Result<Look> {
    let path = Path::parse_mod_style(input)?;
    let arguments = if input.peek(token::Paren) {
        let content;
        parenthesized!(content in input);
        Punctuated::<StyleArg, Token![,]>::parse_terminated_with(&content, style_argument)?.into_iter().collect()
    } else {
        Vec::new()
    };
    let styled = Styled { path, arguments };
    let extended = input.peek(token::Brace);
    if !extended {
        return Ok(Look::Named(styled));
    }
    let content;
    braced!(content in input);
    let properties = Punctuated::<Property, Token![,]>::parse_terminated(&content)?;

    Ok(Look::Extended(styled, properties.into_iter().collect()))
}

/// One argument of a style's call: `if cond { a } else { b }`, a literal (`0`, `true`), a borrowed reference
/// (`&self.palette`), a boolean condition (`self.theme == WorkbenchTheme::Sumi`, `!open`, `a && b`), or a reference.
fn style_argument(input: ParseStream<'_>) -> syn::Result<StyleArg> {
    if input.peek(Token![if]) {
        return choice(input, style_argument).map(|chosen| StyleArg::Choice(Box::new(chosen)));
    }
    if literal_ahead(input) {
        return signed(input).map(StyleArg::Literal);
    }
    if input.peek(Token![&]) {
        let and = input.parse()?;
        return Ok(StyleArg::Borrowed(and, input.parse()?));
    }
    if input.peek(Token![!]) || input.peek(token::Paren) {
        return input.parse::<Condition>().map(|cond| StyleArg::Condition(Box::new(cond)));
    }
    let reference: Reference = input.parse()?;
    if condition_follows(input) {
        return condition_from(input, reference).map(|cond| StyleArg::Condition(Box::new(cond)));
    }

    Ok(StyleArg::Reference(reference))
}

/// One argument of an event call: a literal (`0`, `-1`, `true`), a tuple constructor (`Some(0)`), or a path/field
/// reference (`item.id`, `Tool::Pen`).
fn call_argument(input: ParseStream<'_>) -> syn::Result<CallArg> {
    let is_lit = literal_ahead(input) && !input.peek(LitStr);
    if is_lit {
        return signed(input).map(CallArg::Literal);
    }
    if helper_ahead(input) {
        return input.parse().map(CallArg::Helper);
    }

    Reference::argument(input).map(CallArg::Reference)
}

/// Whether a literal follows, signed or not.
fn literal_ahead(input: ParseStream<'_>) -> bool {
    let negative = input.peek(Token![-]) && input.peek2(Lit);

    input.peek(Lit) || negative
}

/// A literal, signed or not: `0`, `-1`, `true`.
fn signed(input: ParseStream<'_>) -> syn::Result<proc_macro2::TokenStream> {
    let sign = input.parse::<Option<Token![-]>>()?;
    let literal: Lit = input.parse()?;

    Ok(quote::quote!(#sign #literal))
}

/// A `show` setting: a boolean condition (`self.flag`, `!self.flag`, `self.tab == Tab::New && self.ready`, etc.), or
/// an `Option` and the local `as` names its value.
fn shown(input: ParseStream<'_>) -> syn::Result<Shown> {
    if input.peek(Token![!]) || input.peek(token::Paren) {
        return input.parse().map(Shown::While);
    }
    let reference = input.parse()?;
    if input.peek(Token![as]) {
        input.parse::<Token![as]>()?;
        return Ok(Shown::Bound(reference, input.parse()?));
    }

    condition_from(input, reference).map(Shown::While)
}

/// What a `name` setting names.
const NAME: &str = "`name` names its node for the screen's code with a word: `name: prompt`";

/// What an `items` setting names.
const ITEMS: &str =
    "`items` names its list, the local for each item, and its key: `items: self.items as item key item.id`";

/// An `items` setting: `list as local key reference`.
fn repeat(input: ParseStream<'_>) -> syn::Result<Repeat> {
    let list = input.parse()?;
    input.parse::<Token![as]>().map_err(|error| syn::Error::new(error.span(), ITEMS))?;
    let local = input.parse()?;
    let key: Ident = input.parse()?;
    if key != "key" {
        return Err(syn::Error::new(key.span(), "`items` names the key that tells its items apart: `key item.id`"));
    }

    Ok(Repeat::Items { list, local, key: input.parse()? })
}
