//! What the markup refuses before anything is written (ADR-0056: Expanded by a macro): the shapes no element may take,
//! here, and what a reference or an event may name, which is each macro's own ([`Names`]): a screen's view reads
//! `self` and calls its methods, and a composite reads its params and passes on its `raises`.
//!
//! Each refusal is an error at the token that caused it; every one found is reported, not only the first.

use super::reference::{Head, Reference};
use super::text::Wording;
use super::{
    Call, CallArg, Condition, Dropping, Element, Embed, Kind, Look, Memo, Mount, Naming, Raising, Repeat, Rest, Shown,
    StyleArg, TooltipSettings, Value,
};
use crate::style;
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::ToTokens;
use syn::{ExprClosure, Ident, Pat};

/// What one macro allows its markup to name.
pub trait Names {
    /// Refuses a reference whose head is not one this macro reads, with the locals in `scope` around it.
    fn head(&self, head: &Head, scope: &Scope) -> syn::Result<()>;

    /// Refuses an event that does not call what this macro's events call.
    fn event(&self, call: &Call) -> syn::Result<()>;

    /// Refuses a drop this macro cannot take.
    fn drop(&self, call: &Call) -> syn::Result<()>;

    /// Refuses `memo`, written at `span`, where this macro cannot keep a composite.
    fn memo(&self, span: Span) -> syn::Result<()>;

    /// Refuses `name`, a node's name, where this macro cannot name a node.
    fn name(&self, name: &Ident) -> syn::Result<()>;

    /// Refuses a `child` slot, its keyword `keyword`, where this macro cannot place a child actor.
    fn child(&self, keyword: &Ident) -> syn::Result<()> {
        let _ = keyword;

        Ok(())
    }

    /// Refuses a `children` slot, its keyword `keyword`, outside `widget!`.
    fn children_slot(&self, keyword: &Ident) -> syn::Result<()> {
        let message = "`children` places a composite's children and is only valid inside `widget!`";
        Err(syn::Error::new(keyword.span(), message))
    }

    /// Refuses `drag`, its payload `payload`, where this macro cannot carry a drag to its end.
    fn drag(&self, payload: &Reference) -> syn::Result<()> {
        let _ = payload;

        Ok(())
    }

    /// Refuses a part placed by `embed`, where this macro has no `self` to hold one.
    fn part(&self, embed: &Embed) -> syn::Result<()> {
        let _ = embed;

        Ok(())
    }

    /// Refuses a subview mounted by `mount`, where this macro has no screen to pass to one.
    fn subview(&self, mount: &Mount) -> syn::Result<()> {
        let _ = mount;

        Ok(())
    }
}

/// The names in scope where a reference is read: the locals each `as` around it made, and a composite's params.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    names: Vec<Ident>,
}

impl Scope {
    /// The scope of a composite's params, `params`.
    pub fn of(params: &[Ident]) -> Self {
        Self { names: params.to_vec() }
    }

    /// Whether no local bindings are in scope.
    pub const fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Whether `name` is in it.
    pub fn holds(&self, name: &Ident) -> bool {
        self.names.contains(name)
    }

    /// It, and `local` within it.
    pub fn with(&self, local: &Ident) -> Self {
        let mut names = self.names.clone();
        names.push(local.clone());

        Self { names }
    }
}

/// The errors a check found, every one of them.
#[derive(Default)]
struct Found {
    errors: Vec<syn::Error>,
}

impl Found {
    /// Keeps the error of `checked`, if it is one.
    fn keep(&mut self, checked: syn::Result<()>) {
        if let Err(error) = checked {
            self.errors.push(error);
        }
    }

    /// Every error found, as one.
    fn finish(self) -> syn::Result<()> {
        let mut errors = self.errors.into_iter();
        let Some(mut first) = errors.next() else {
            return Ok(());
        };
        for error in errors {
            first.combine(error);
        }

        Err(first)
    }
}

/// Checks the markup whose root is `root`, its references and events as `names` allows them, from `scope`.
///
/// # Errors
///
/// Every refusal found, each at its token.
pub fn check(root: &Element, names: &impl Names, scope: &Scope) -> syn::Result<()> {
    let mut found = Found::default();
    let hidden = !matches!(root.shown, Shown::Always);
    if hidden {
        found.keep(Err(syn::Error::new(root.span, "the root is always shown: `show` belongs to an element within it")));
    }
    match &root.kind {
        Kind::Child(keyword) => {
            found.keep(Err(syn::Error::new(keyword.span(), "the root is a widget: a `child` slot stands within one")));
        }
        Kind::Part(embed) => {
            found.keep(Err(syn::Error::new(embed.this.span, "the root is a widget: a part stands within one")));
        }
        Kind::Subview(mount) => {
            found.keep(Err(syn::Error::new(
                mount.keyword.span(),
                "the root is a widget: a `subview` stands within one",
            )));
        }
        Kind::Children(keyword) => {
            found.keep(Err(syn::Error::new(keyword.span(), "the root is a widget: `children` stands within one")));
        }
        Kind::Widget(_) => {}
    }
    element(root, names, scope, &mut found);

    found.finish()
}

/// Checks `element` and what it holds, read in `scope`.
fn element(element: &Element, names: &impl Names, scope: &Scope, found: &mut Found) {
    let own = match &element.shown {
        Shown::Always => scope.clone(),
        Shown::While(holds) => {
            condition(holds, names, scope, found);
            scope.clone()
        }
        Shown::Bound(option, local) => {
            reference(option, names, scope, found);
            scope.with(local)
        }
    };
    if let Naming::Named(name) = &element.naming {
        found.keep(names.name(name));
    }
    match &element.kind {
        Kind::Child(keyword) => {
            found.keep(names.child(keyword));
            slot(element, names, &own, found);
        }
        Kind::Part(embed) => {
            found.keep(names.part(embed));
            part(element, names, &own, found);
        }
        Kind::Subview(mount) => {
            found.keep(names.subview(mount));
            subview(element, found);
        }
        Kind::Children(keyword) => {
            found.keep(names.children_slot(keyword));
        }
        Kind::Widget(_) => widget(element, names, &own, found),
    }
}

/// Checks a part's element: its settings are its props, and `show`; its one event is `out`, which takes what the part
/// hands up; and it holds nothing, as the part builds its own tree.
fn part(element: &Element, names: &impl Names, scope: &Scope, found: &mut Found) {
    for field in &element.fields {
        value(&field.value, names, scope, found);
    }
    for (at, event) in element.events.iter().enumerate() {
        if event.name != "out" {
            let message = "a part raises one event to its holder, `out => …`, which takes what it hands up";
            found.keep(Err(syn::Error::new(event.name.span(), message)));
        }
        if at > 0 {
            found.keep(Err(syn::Error::new(event.name.span(), "`out` is given twice")));
        }
        call(&event.call, names, scope, found);
    }
    let message = "a part builds its own tree from its props: its element takes its props, `show`, `..`, and `out`";
    let refuse = |span: Span, found: &mut Found| found.keep(Err(syn::Error::new(span, message)));
    if let Memo::Kept(span) = element.memo {
        refuse(span, found);
    }
    if let Naming::Named(name) = &element.naming {
        refuse(name.span(), found);
    }
    if let Some(span) = element.tooltip.first_span() {
        refuse(span, found);
    }
    let styled = !matches!(element.look, Look::Unstyled);
    let repeated = matches!(element.repeat, Repeat::Items { .. });
    let dragged = matches!(element.drag, super::Drag::Carries(_));
    let dropped = matches!(element.drop, Dropping::Takes(_));
    let still = matches!(element.accepted, Raising::Nothing) && matches!(element.outside, Raising::Nothing);
    let holds = !element.children.is_empty() || element.text.is_some();
    let more = styled || repeated || dragged || dropped || !still || holds;
    if more {
        refuse(element.span, found);
    }
}

/// Checks a subview's mount element: it reads its screen directly, so it accepts only a boolean `show:` condition
/// and no fields, events, style, name, items, drag, drop, `..`, children, or text.
fn subview(element: &Element, found: &mut Found) {
    if let Shown::Bound(_, local) = &element.shown {
        let message = "a subview reads its screen directly and takes no `as` binding: use a boolean `show:` condition";
        found.keep(Err(syn::Error::new(local.span(), message)));
    }
    let message = "a subview builds its own tree from the screen: its mount takes only `show`";
    let refuse = |span: Span, found: &mut Found| found.keep(Err(syn::Error::new(span, message)));
    if let Memo::Kept(span) = element.memo {
        refuse(span, found);
    }
    if let Naming::Named(name) = &element.naming {
        refuse(name.span(), found);
    }
    if let Rest::Defaulted(span) = element.rest {
        refuse(span, found);
    }
    if let Some(span) = element.tooltip.first_span() {
        refuse(span, found);
    }
    let fields = !element.fields.is_empty() || !element.events.is_empty();
    let styled = !matches!(element.look, Look::Unstyled);
    let repeated = matches!(element.repeat, Repeat::Items { .. });
    let dragged = matches!(element.drag, super::Drag::Carries(_));
    let dropped = matches!(element.drop, Dropping::Takes(_));
    let still = matches!(element.accepted, Raising::Nothing) && matches!(element.outside, Raising::Nothing);
    let holds = !element.children.is_empty() || element.text.is_some();
    if fields || styled || repeated || dragged || dropped || !still || holds {
        refuse(element.span, found);
    }
}

/// Checks `memo` on `element`, written at `span`: a composite placed in a screen's view, built from what its markup
/// writes into it alone, so it holds no children, takes no items, and is neither dragged nor dropped on, whose values
/// read more than its fields.
fn memo(element: &Element, span: Span, names: &impl Names, found: &mut Found) {
    found.keep(names.memo(span));
    let alone = element.children.is_empty();
    if !alone {
        let message =
            "`memo` keeps a composite built from its fields alone: children read the screen, so it holds none";
        found.keep(Err(syn::Error::new(span, message)));
    }
    let fixed = matches!(element.drag, super::Drag::Fixed);
    let refuses = matches!(element.drop, Dropping::Refuses);
    let unanswered = matches!(element.accepted, Raising::Nothing);
    let still = matches!(element.outside, Raising::Nothing);
    let placed = fixed && refuses && unanswered && still;
    if !placed {
        let message =
            "`memo` keeps a composite built from its fields alone: `drag` and `drop` go on an element around it";
        found.keep(Err(syn::Error::new(span, message)));
    }
    let tabs = element.is("Tabs");
    if tabs {
        found.keep(Err(syn::Error::new(span, "`memo` keeps a composite, and `Tabs` is a primitive")));
    }
}

/// Checks a widget's element, read in `scope`.
fn widget(element: &Element, names: &impl Names, scope: &Scope, found: &mut Found) {
    if let Memo::Kept(span) = element.memo {
        memo(element, span, names, found);
    }
    look(&element.look, names, scope, found);
    tooltip(&element.tooltip, names, scope, found);
    for field in &element.fields {
        value(&field.value, names, scope, found);
    }
    for event in &element.events {
        call(&event.call, names, scope, found);
    }
    if let super::Drag::Carries(payload) = &element.drag {
        found.keep(names.drag(payload));
        reference(payload, names, scope, found);
    }
    if let Dropping::Takes(taken) = &element.drop {
        found.keep(names.drop(taken));
        arguments(taken, names, scope, found);
    }
    let ends = [("drop_accepted", &element.accepted), ("drop_outside", &element.outside)];
    for (name, raised) in ends {
        let Raising::Raises(raised) = raised else {
            continue;
        };
        let fixed = matches!(element.drag, super::Drag::Fixed);
        if fixed {
            let message = format!("`{name}` belongs to an element with `drag`");
            found.keep(Err(syn::Error::new(raised.span(), message)));
        }
        call(raised, names, scope, found);
    }
    if let Some(wording) = &element.text {
        if let Wording::Chosen(choice) = wording {
            condition(&choice.condition, names, scope, found);
        }
        for hole in wording.holes() {
            reference(hole, names, scope, found);
        }
    }
    let within = match &element.repeat {
        Repeat::Once => scope.clone(),
        Repeat::Items { list, local, key } => {
            reference(list, names, scope, found);
            let within = scope.with(local);
            reference(key, names, &within, found);
            let one = element.children.len() == 1 && element.text.is_none();
            if !one {
                let message = "`items` repeats one child, its template, once for each item: a header above the list \
                               is a sibling in an outer element";
                found.keep(Err(syn::Error::new(element.span, message)));
            }
            within
        }
    };
    if element.is("Tabs") {
        tabs(element, found);
    }
    for child in &element.children {
        self::element(child, names, &within, found);
    }
}

/// Checks optional `tooltip:` shorthand settings on a widget element.
fn tooltip(settings: &TooltipSettings, names: &impl Names, scope: &Scope, found: &mut Found) {
    if settings.is_empty() {
        return;
    }
    if let Some((_, tip)) = &settings.tip {
        value(tip, names, scope, found);
    } else {
        let extras = [
            ("tooltip_side", settings.side.as_ref().map(|(span, _)| *span)),
            ("tooltip_delay", settings.delay.as_ref().map(|(span, _)| *span)),
            ("tooltip_style", settings.box_style.as_ref().map(|(span, _)| *span)),
            ("tooltip_text_style", settings.text_style.as_ref().map(|(span, _)| *span)),
        ];
        for (name, span) in extras {
            if let Some(span) = span {
                let message = format!("`{name}` belongs to an element with `tooltip`");
                found.keep(Err(syn::Error::new(span, message)));
            }
        }
    }
    if let Some((_, side)) = &settings.side {
        value(side, names, scope, found);
    }
    if let Some((_, delay)) = &settings.delay {
        value(delay, names, scope, found);
    }
    if let Some((_, box_style)) = &settings.box_style {
        look(box_style, names, scope, found);
    }
    if let Some((_, text_style)) = &settings.text_style {
        look(text_style, names, scope, found);
    }
}

/// Checks a `Tabs`: it takes its open tab as `selected`, and holds a `Tab` for each, written rather than repeated,
/// whose `title` its headers show.
fn tabs(element: &Element, found: &mut Found) {
    let open = element.field("selected").is_some();
    if !open {
        found.keep(Err(syn::Error::new(element.span, "`Tabs` takes the open tab, `selected: …`")));
    }
    let repeated = matches!(element.repeat, Repeat::Items { .. });
    let empty = element.children.is_empty();
    if repeated || empty {
        let message = "`Tabs` holds a `Tab` for each tab, each written, its panel the `Tab`'s children";
        found.keep(Err(syn::Error::new(element.span, message)));
    }
    for tab in &element.children {
        let named = tab.is("Tab") && tab.field("title").is_some();
        if !named {
            found.keep(Err(syn::Error::new(tab.span, "each child of `Tabs` is a `Tab { title: …, … }`")));
        }
        let hidden = !matches!(tab.shown, Shown::Always);
        if hidden {
            found.keep(Err(syn::Error::new(
                tab.span,
                "a `Tab` is shown as its `Tabs`' `selected` says, never by `show`",
            )));
        }
    }
}

/// Checks a child actor's slot: it takes its `actor` and its `area`, and a `style` and a `show`, and holds nothing.
fn slot(element: &Element, names: &impl Names, scope: &Scope, found: &mut Found) {
    if let Memo::Kept(span) = element.memo {
        found.keep(Err(syn::Error::new(span, "`memo` keeps a composite, and a `child` slot places an actor")));
    }
    look(&element.look, names, scope, found);
    for field in &element.fields {
        let known = field.name == "actor" || field.name == "area";
        if !known {
            let message = "a `child` slot takes `actor`, `area`, `style`, and `show`";
            found.keep(Err(syn::Error::new(field.name.span(), message)));
        }
        value(&field.value, names, scope, found);
    }
    for needed in ["actor", "area"] {
        let given = element.field(needed).is_some();
        if !given {
            let message = format!("a `child` slot takes `{needed}: …`");
            found.keep(Err(syn::Error::new(element.span, message)));
        }
    }
    if let Some(event) = element.events.first() {
        let message = "a `child` slot raises nothing: its actor talks to the screen by mail";
        found.keep(Err(syn::Error::new(event.name.span(), message)));
    }
    let repeated = matches!(element.repeat, Repeat::Items { .. });
    let dragged = matches!(element.drag, super::Drag::Carries(_));
    let dropped = matches!(element.drop, Dropping::Takes(_));
    let defaulted = matches!(element.rest, Rest::Defaulted(_));
    let tipped = !element.tooltip.is_empty();
    let holds = !element.children.is_empty() || element.text.is_some();
    let more = repeated || dragged || dropped || defaulted || tipped || holds;
    if more {
        let message = "a `child` slot holds nothing, and takes only `actor`, `area`, `style`, and `show`";
        found.keep(Err(syn::Error::new(element.span, message)));
    }
}

/// Checks the arguments a style is called with, and the properties of a style an element extends for itself.
fn look(look: &Look, names: &impl Names, scope: &Scope, found: &mut Found) {
    let (styled, properties) = match look {
        Look::Unstyled => return,
        Look::Named(styled) => (styled, [].as_slice()),
        Look::Extended(styled, properties) => (styled, properties.as_slice()),
    };
    for argument in &styled.arguments {
        style_arg(argument, names, scope, found);
    }
    found.keep(style::properties(properties));
}

/// Checks one argument passed to a style function.
fn style_arg(argument: &StyleArg, names: &impl Names, scope: &Scope, found: &mut Found) {
    match argument {
        StyleArg::Literal(_) => {}
        StyleArg::Reference(read) | StyleArg::Borrowed(_, read) => reference(read, names, scope, found),
        StyleArg::Condition(cond) => condition(cond, names, scope, found),
        StyleArg::Choice(choice) => {
            condition(&choice.condition, names, scope, found);
            style_arg(&choice.then, names, scope, found);
            style_arg(&choice.otherwise, names, scope, found);
        }
    }
}

/// Checks a setting's value: its references, conditions, helper arguments, and both branches of a choice.
fn value(value: &Value, names: &impl Names, scope: &Scope, found: &mut Found) {
    match value {
        Value::Text(_) | Value::Literal(_) => {}
        Value::Template(text) => {
            for hole in text.holes() {
                reference(hole, names, scope, found);
            }
        }
        Value::Reference(read) => reference(read, names, scope, found),
        Value::Condition(cond) => condition(cond, names, scope, found),
        Value::Helper(helper) => {
            for argument in &helper.arguments {
                self::value(argument, names, scope, found);
            }
        }
        Value::Choice(choice) => {
            condition(&choice.condition, names, scope, found);
            self::value(&choice.then, names, scope, found);
            self::value(&choice.otherwise, names, scope, found);
        }
    }
}

/// Checks a condition's references, nested boolean operations, and compared values.
fn condition(cond: &Condition, names: &impl Names, scope: &Scope, found: &mut Found) {
    match cond {
        Condition::True(read) => reference(read, names, scope, found),
        Condition::Not(_, inner) | Condition::Group(_, inner) => condition(inner, names, scope, found),
        Condition::And(lhs, rhs) | Condition::Or(lhs, rhs) => {
            condition(lhs, names, scope, found);
            condition(rhs, names, scope, found);
        }
        Condition::Equal(lhs, rhs) | Condition::NotEqual(lhs, rhs) => {
            reference(lhs, names, scope, found);
            if let Value::Template(text) = rhs {
                let message = "a comparison is with a literal or a reference: a string with holes is a field's value";
                found.keep(Err(syn::Error::new(text.literal.span(), message)));
            }
            value(rhs, names, scope, found);
        }
    }
}

/// Checks an event's call, and its arguments or its closure.
fn call(called: &Call, names: &impl Names, scope: &Scope, found: &mut Found) {
    found.keep(names.event(called));
    arguments(called, names, scope, found);
    if let Call::Closure(closure) = called {
        found.keep(closure_shape(closure));
        found.keep(closure_locals(closure, scope));
    }
}

/// Refuses a closure an event cannot run: one that is `async`, or that takes more than the one hand a widget hands.
fn closure_shape(closure: &ExprClosure) -> syn::Result<()> {
    if let Some(word) = &closure.asyncness {
        let message = "an event's closure runs in the screen's turn, which awaits nothing: it is not `async`";
        return Err(syn::Error::new(word.span, message));
    }
    if let Some(second) = closure.inputs.iter().nth(1) {
        let message = "an event's closure takes no parameter, `|| self.wide = !self.wide`, or the one its widget \
                       hands, `|v| self.body = v`";
        return Err(syn::Error::new_spanned(second, message));
    }

    Ok(())
}

/// Refuses a closure that reads a local of the view: it runs when the event is taken, not as the view is built, where
/// no local stands. A value the view reads is a method's argument, copied into the event.
fn closure_locals(closure: &ExprClosure, scope: &Scope) -> syn::Result<()> {
    let mut stack: Vec<TokenStream> = vec![closure.body.to_token_stream()];
    while let Some(tokens) = stack.pop() {
        // A name after `.` is a field or a method, and after `::` an item's segment, never a local.
        let mut after_step = false;
        let mut colon = false;
        for tree in tokens {
            match &tree {
                TokenTree::Group(group) => stack.push(group.stream()),
                TokenTree::Ident(name) => {
                    let read = !after_step && scope.holds(name) && !parameter(closure, name);
                    if read {
                        let message = format!(
                            "an event's closure runs when the event is taken, where the view's local `{name}` does \
                             not stand: a value the view reads is a method's argument, `click => self.pick({name})`"
                        );
                        return Err(syn::Error::new(name.span(), message));
                    }
                }
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
            let (dot, colon_now) = match &tree {
                TokenTree::Punct(punct) => (punct.as_char() == '.', punct.as_char() == ':'),
                _ => (false, false),
            };
            after_step = dot || (colon && colon_now);
            colon = colon_now;
        }
    }

    Ok(())
}

/// Whether `name` is one of `closure`'s parameters, which shadows a local of the same name.
fn parameter(closure: &ExprClosure, name: &Ident) -> bool {
    closure.inputs.iter().any(|input| pattern_names(input, name))
}

/// Whether `pattern` binds `name`.
fn pattern_names(pattern: &Pat, name: &Ident) -> bool {
    pattern.to_token_stream().into_iter().any(|tree| matches!(tree, TokenTree::Ident(bound) if bound == *name))
}

/// Checks the arguments a call copies or passes as a composite raise payload.
fn arguments(called: &Call, names: &impl Names, scope: &Scope, found: &mut Found) {
    match called {
        Call::Method { arguments, .. } => {
            for argument in arguments {
                match argument {
                    CallArg::Literal(_) => {}
                    CallArg::Reference(read) => reference(read, names, scope, found),
                    CallArg::Helper(helper) => {
                        for arg in &helper.arguments {
                            value(arg, names, scope, found);
                        }
                    }
                }
            }
        }
        Call::Raise { argument: Some(arg), .. } => value(arg, names, scope, found),
        Call::Raise { argument: None, .. } | Call::Closure(_) => {}
    }
}

/// Checks a reference, and each argument of its calls.
fn reference(read: &Reference, names: &impl Names, scope: &Scope, found: &mut Found) {
    found.keep(names.head(&read.head, scope));
    for argument in read.arguments() {
        reference(argument, names, scope, found);
    }
}
