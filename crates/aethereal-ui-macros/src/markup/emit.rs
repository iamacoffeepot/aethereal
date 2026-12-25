//! Markup written out as the runtime's own calls (ADR-0056: Lists and conditions are settings; Child actors; Drag and
//! drop is one path; Stock widgets): each element a `Node`, built by `Element`, which places a primitive as itself and
//! a composite as the tree its own markup builds.
//!
//! ```text
//! Grid { style: slots, items: self.items as item key item.id, ItemSlot { item: item } }
//!     ──> Element::styled(Grid {}, Segment::Place(1), slots(), {
//!             let mut children = Vec::new();
//!             for item in &self.items {
//!                 let key = ItemKey::from(item.id);
//!                 children.push(Element::node(ItemSlot { item: item.clone() }, Segment::Item(key), Vec::new()));
//!             }
//!             children
//!         })
//! ```
//!
//! A node's segment is its place among its siblings in the markup, counted from zero, whether or not a sibling before
//! it is shown, or the key of its item; the root's is `Segment::Place(0)`. A `Tabs` builds the open tab's panel alone,
//! at that tab's place.
//!
//! An element with `items` asks its type whether it windows them (`Element::WINDOWS`, which a primitive declares as
//! `Widget::WINDOWS`), so the choice is the type's, never its name's. In a screen both ways are written, and the
//! compiler folds the one the type's constant leaves out: a type that windows asks its screen which items to build by
//! its own key path, written here from its place in the markup and the keys of the items around it, and builds only
//! those, each by its place, so the list is indexed (`len` and `[usize]`, as a `Vec`, a slice, or a `VecDeque` is) and
//! never walked whole; any other builds every item. A composite has no screen to ask, so it builds every item, and
//! one whose type windows them is refused as the composite is built.
//!
//! ```text
//! Scroll { .., items: self.items as item key item.id, Text { "{item.name}" } }
//!     ──> let (widget, items) = {
//!             let widget = Scroll { ..Default::default() };
//!             if windows(&widget) {
//!                 let (lines, rows) = { self.ui.rows(&KeyPath::of(&[…]), &widget, len, key of item at) …
//!                                       for at in rows.places() { push(at, item at) } … rows.finish() };
//!                 (Element::window(widget, lines), rows)
//!             } else {
//!                 (widget, { every item })
//!             }
//!         };
//!         Element::node(widget, Segment::Place(2), items)
//! ```
//!
//! An element the markup names, `name: prompt`, is kept as it is written out, with the segments of its path and the
//! locals of the keys of the items it stands within, so the screen's node enum names the path this expansion builds
//! it at, never one counted again apart from it.
//!
//! Each event is set through `Into`, so a field the widget must raise, `E`, and one it may, `Raises<E>`, are written
//! alike, and the widget is named as raising the screen's event type, or a composite's `E`, through `raising`, which
//! tells a generic widget the type `Into` converts to.

use super::check::Scope;
use super::reference::{Head, Reference};
use super::{
    Call, CallArg, Condition, Drag, Dropping, Element, Embed, Helper, Kind, Look, Memo, Mount, Naming, Raising, Repeat,
    Rest, Shown, StyleArg, Styled, Value,
};
use crate::spans;
use crate::style;
use core::cell::RefCell;
use core::ptr;
use proc_macro2::{Literal, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{ExprClosure, Ident, Path};

/// Whose markup is written: what its events compile into, and whom its lists ask which rows they show.
pub enum Owner<'markup> {
    /// A screen's view: its event enum, each event a variant of it, and the field that holds its `Screen`.
    /// Each inline closure's variant, by the closure the markup holds.
    Screen {
        events: &'markup Ident,
        field: &'markup Ident,
        closures: &'markup [(&'markup ExprClosure, &'markup Ident)],
    },
    /// A composite's tree, built from its params: each event one of its `raises`, passed on.
    Composite,
    /// A part's tree, built from the part and its props: its event enum, each event a variant of it wrapped by the
    /// function in `wrap` into its holder's event type; each inline closure's variant; the `&Screen` in `screen`, which
    /// its lists ask which rows they show and which keeps its composites marked `memo`; and the segments in `prefix`
    /// of the path of the node its root stands within, which every path it asks by starts with.
    Part {
        events: &'markup Ident,
        closures: &'markup [(&'markup ExprClosure, &'markup Ident)],
        wrap: &'markup Ident,
        screen: &'markup Ident,
        prefix: &'markup Ident,
    },
    /// A stateless subview of a screen: `self` is the screen, its `Screen` stands at `self.#field`, its events are
    /// wrapped by `wrap` into the enclosing view's event type `E`, and its paths stand beneath `prefix`.
    Subview {
        events: &'markup Ident,
        field: &'markup Ident,
        closures: &'markup [(&'markup ExprClosure, &'markup Ident)],
        wrap: &'markup Ident,
        prefix: &'markup Ident,
    },
}

impl Owner<'_> {
    /// Its event enum, which a screen, a part, and a subview have and a composite has not.
    const fn events(&self) -> Option<&Ident> {
        match self {
            Self::Screen { events, .. } | Self::Part { events, .. } | Self::Subview { events, .. } => Some(events),
            Self::Composite => None,
        }
    }

    /// The `Screen` its lists ask which rows they show and which keeps its composites marked `memo`, as a place: a
    /// screen's own field, or the one a part is handed; none for a composite, which has none to ask.
    fn screen(&self) -> Option<TokenStream> {
        match self {
            Self::Screen { field, .. } | Self::Subview { field, .. } => Some(quote!(self.#field)),
            Self::Part { screen, .. } => Some(quote!((*#screen))),
            Self::Composite => None,
        }
    }

    /// The key path of a node whose segments from this markup's root are `segments`, as a `&[Segment]`: a part's or
    /// subview's after the path of the node it stands within.
    fn segments(&self, segments: &[TokenStream]) -> TokenStream {
        match self {
            Self::Part { prefix, .. } | Self::Subview { prefix, .. } if segments.is_empty() => quote!(#prefix),
            Self::Part { prefix, .. } | Self::Subview { prefix, .. } => {
                quote!(&[#prefix, &[#(#segments),*]].concat())
            }
            Self::Screen { .. } | Self::Composite => quote!(&[#(#segments),*]),
        }
    }

    /// `event`, a value of its event enum, as the type its widgets raise: a part's or subview's wrapped into its
    /// holder's.
    fn wrapped(&self, event: TokenStream) -> TokenStream {
        match self {
            Self::Part { wrap, .. } | Self::Subview { wrap, .. } => quote!(#wrap(#event)),
            Self::Screen { .. } | Self::Composite => event,
        }
    }
}

/// Minimum descendant element count for outlining a screen subtree into its own `#[inline(never)]` chunk method so
/// unoptimized debug and Sabi builds keep every view stack frame well under the 1 MiB WebAssembly shadow stack.
const OUTLINE_MIN_ELEMENTS: usize = 6;

/// Writes out markup as `owner`'s, keeping each node it names as it writes it.
pub struct Emitter<'markup> {
    owner: Owner<'markup>,
    /// Each named node written, in markup order: filled as the expansion is written, which reads the emitter shared
    /// through its many `&self` steps, so a cell rather than a value threaded through every one of them.
    named: RefCell<Vec<Named>>,
    /// Each mounted subview written, in markup order, for nested `{Screen}Node` / `{Subview}Node` path generation.
    mounted: RefCell<Vec<Mounted>>,
    /// Outlined `#[inline(never)]` helper methods emitted for large static screen subtrees.
    chunks: RefCell<Vec<(Ident, TokenStream)>>,
}

/// A node the markup names: its name, the segments from the root to it, and the locals of the keys of the items it
/// stands within, which its segments read, outermost first.
pub struct Named {
    pub name: Ident,
    pub path: Vec<TokenStream>,
    pub keys: Vec<Ident>,
}

/// A subview mounted in markup: its variant name, type path, segments from the enclosing root to the mount, and the
/// locals of any enclosing `items:` keys, outermost first.
pub struct Mounted {
    pub variant: Ident,
    pub subview: Path,
    pub path: Vec<TokenStream>,
    pub keys: Vec<Ident>,
}

/// Where a node stands: its segment among its siblings, the segments from the root to it, the root's first, and the
/// locals of the keys of the items it stands within, outermost first.
struct Place {
    segment: TokenStream,
    path: Vec<TokenStream>,
    keys: Vec<Ident>,
}

/// The style a node is built with.
enum Styling {
    /// The style its markup names.
    Own,
    /// The style its caller hands it: a composite's root, styled where the composite is placed.
    Given(TokenStream),
}

/// What follows a node's own children.
enum Appended {
    Nothing,
    /// The children a composite's caller hands it, after its root's own.
    After(TokenStream),
}

impl Place {
    /// The place of a node at `segment` within this one.
    fn within(&self, segment: TokenStream) -> Self {
        let mut path = self.path.clone();
        path.push(segment.clone());

        Self { segment, path, keys: self.keys.clone() }
    }

    /// The place of an item within this one, told apart by the key in the local `keyed`.
    fn item(&self, keyed: &Ident) -> Self {
        let mut item = self.within(quote!(::aethereal_ui::Segment::Item(#keyed)));
        item.keys.push(keyed.clone());

        item
    }
}

impl<'markup> Emitter<'markup> {
    /// Writes out markup as `owner`'s.
    pub const fn new(owner: Owner<'markup>) -> Self {
        Self {
            owner,
            named: RefCell::new(Vec::new()),
            mounted: RefCell::new(Vec::new()),
            chunks: RefCell::new(Vec::new()),
        }
    }

    /// The named nodes, mounted subviews, and outlined `#[inline(never)]` subtree chunks emitted for a view or subview.
    pub fn into_parts(self) -> (Vec<Named>, Vec<Mounted>, Vec<(Ident, TokenStream)>) {
        (self.named.into_inner(), self.mounted.into_inner(), self.chunks.into_inner())
    }

    /// The node of a screen's root, at `Segment::Place(0)`.
    pub fn root(&self, root: &Element) -> TokenStream {
        let segment = quote!(::aethereal_ui::Segment::Place(0));
        let place = Place { path: vec![segment.clone()], segment, keys: Vec::new() };

        self.node(root, &place, &Scope::default(), &Styling::Own, &Appended::Nothing)
    }

    /// The node of a composite's root: at `segment`, styled `style`, its own children followed by `appended`, its
    /// references read in `scope`, its params.
    pub fn composite(
        &self,
        root: &Element,
        scope: &Scope,
        segment: &Ident,
        style: &Ident,
        appended: &Ident,
    ) -> TokenStream {
        let place = Place { segment: quote!(#segment), path: Vec::new(), keys: Vec::new() };

        self.node(root, &place, scope, &Styling::Given(quote!(#style)), &Appended::After(quote!(#appended)))
    }

    /// The node of a part's root: at `segment`, its references read in `scope`, its props.
    pub fn part(&self, root: &Element, scope: &Scope, segment: &Ident) -> TokenStream {
        let place = Place { segment: quote!(#segment), path: vec![quote!(#segment)], keys: Vec::new() };

        self.node(root, &place, scope, &Styling::Own, &Appended::Nothing)
    }

    /// The node of a subview's root, at `segment`, reading `&Screen` directly.
    pub fn subview(&self, root: &Element, segment: &Ident) -> TokenStream {
        let place = Place { segment: quote!(#segment), path: vec![quote!(#segment)], keys: Vec::new() };

        self.node(root, &place, &Scope::default(), &Styling::Own, &Appended::Nothing)
    }

    /// The style `look` names, as an expression of the runtime's `Style`.
    pub fn look(look: &Look) -> TokenStream {
        match look {
            Look::Unstyled => quote!(<::aethereal_ui::Style as ::core::default::Default>::default()),
            Look::Named(styled) => called(styled),
            Look::Extended(styled, properties) => style::extended(&called(styled), properties),
        }
    }

    /// Whether `element` at `place` can be outlined into a standalone `#[inline(never)]` chunk method on the screen.
    fn should_outline(
        &self,
        element: &Element,
        place: &Place,
        scope: &Scope,
        styling: &Styling,
        appended: &Appended,
    ) -> bool {
        if !matches!(self.owner, Owner::Screen { .. }) {
            return false;
        }
        if !scope.is_empty() || !place.keys.is_empty() || place.path.len() <= 1 {
            return false;
        }
        if !matches!(styling, Styling::Own) || !matches!(appended, Appended::Nothing) {
            return false;
        }
        if matches!(element.kind, Kind::Part(Embed { optional: Some(_), .. })) {
            return false;
        }

        subtree_elements(element) >= OUTLINE_MIN_ELEMENTS
    }

    /// The node of `element` at `place`, read in `scope`, kept by its name when the markup names it.
    fn node(
        &self,
        element: &Element,
        place: &Place,
        scope: &Scope,
        styling: &Styling,
        appended: &Appended,
    ) -> TokenStream {
        let built = match &element.kind {
            Kind::Child(keyword) => Self::slot(element, keyword, place, scope),
            Kind::Part(embed) => self.embed(element, embed, place, scope),
            Kind::Subview(mount) => self.mount(mount, place),
            Kind::Widget(path) => self.widget(element, path, place, scope, styling, appended),
        };
        let body = if let Naming::Named(name) = &element.naming {
            self.name(name, place);
            let label = name.to_string();
            quote!((#built).with_name(#label))
        } else {
            built
        };
        if !self.should_outline(element, place, scope, styling, appended) {
            return body;
        }
        let mut chunks = self.chunks.borrow_mut();
        let chunk = format_ident!("__aethereal_view_chunk_{}", chunks.len(), span = spans::hidden());
        chunks.push((chunk.clone(), body));
        quote!(self.#chunk())
    }

    /// Keeps the node named `name` at `place`, once: a windowed list writes its template twice, at the one place.
    fn name(&self, name: &Ident, place: &Place) {
        let mut named = self.named.borrow_mut();
        let kept = named.iter().any(|node| node.name == *name);
        if !kept {
            named.push(Named { name: name.clone(), path: place.path.clone(), keys: place.keys.clone() });
        }
    }

    /// The slot of a child actor: `Node::call`, its actor copied from the screen.
    fn slot(element: &Element, keyword: &Ident, place: &Place, scope: &Scope) -> TokenStream {
        let segment = &place.segment;
        let actor = field(element, "actor", scope);
        let area = field(element, "area", scope);
        let style = Self::look(&element.look);

        quote_spanned!(spans::at(keyword.span())=> ::aethereal_ui::Node::call(#segment, #actor, #area, #style))
    }

    /// Keeps the mounted subview at `place`, once: a windowed list writes its template twice, at the one place.
    fn mounted(&self, mount: &Mount, place: &Place) {
        let variant = mount.variant();
        let mut mounted = self.mounted.borrow_mut();
        let kept = mounted.iter().any(|entry| entry.variant == variant);
        if !kept {
            mounted.push(Mounted {
                variant,
                subview: mount.subview.clone(),
                path: place.path.clone(),
                keys: place.keys.clone(),
            });
        }
    }

    /// The node of the subview `mount` places, at `place`: built by the subview reading `self` directly at `segment`
    /// beneath the parent path, each of its events wrapped into its variant of this markup's event enum.
    fn mount(&self, mount: &Mount, place: &Place) -> TokenStream {
        let subview = &mount.subview;
        let span = spans::at(span_of(subview));
        let Some(events) = self.owner.events() else {
            return quote_spanned!(span=> ::core::compile_error!("a subview is mounted by a screen or a subview"));
        };
        self.mounted(mount, place);
        let parent = &place.path[..place.path.len().saturating_sub(1)];
        let prefix = self.owner.segments(parent);
        let event = format_ident!("event", span = spans::hidden());
        let variant = mount.variant();
        let wrapped = self.owner.wrapped(quote!(#events::#variant(#event)));
        let segment = &place.segment;

        quote_spanned!(span=>
            <#subview as ::aethereal_ui::Subview<Self>>::build(
                self,
                #segment,
                #prefix,
                move |#event| #wrapped,
            )
        )
    }

    /// The node of the part `embed` places, at `place`, read in `scope`: built by the part from its props, its element's
    /// settings, at its segment within the path of the node it stands in, each of its events wrapped into its variant
    /// of this markup's event enum with the arguments its `out`'s method copies now. A part held in an `Option` is
    /// named by the local [`shown`](Self::shown) binds while it is `Some`.
    ///
    /// ```text
    /// self.paint: Paint { palette: self.palette, out => self.painted(item.id) }
    ///     ──> { let a0 = item.id;
    ///           <Paint as Part>::build(&self.paint, PaintProps { palette: self.palette.clone() }, Segment::Place(1),
    ///               &[Segment::Place(0)], &self.ui, move |event| BarEvent::Paint(event, a0)) }
    /// ```
    fn embed(&self, element: &Element, embed: &Embed, place: &Place, scope: &Scope) -> TokenStream {
        let part = &embed.part;
        let span = spans::at(span_of(part));
        let (Some(events), Some(screen)) = (self.owner.events(), self.owner.screen()) else {
            return quote_spanned!(span=> ::core::compile_error!("a part is placed by a screen or a part"));
        };
        let props = embed.props();
        let entries = element.fields.iter().map(|field| {
            let name = &field.name;
            let value = value(&field.value, scope);
            quote!(#name: #value)
        });
        let rest = match element.rest {
            Rest::Written => quote!(),
            Rest::Defaulted(span) => quote_spanned!(spans::at(span)=> ..::core::default::Default::default()),
        };
        let held = if embed.optional.is_some() {
            let held = held();
            quote!(#held)
        } else {
            let place = embed.place();
            quote!(&#place)
        };
        let parent = &place.path[..place.path.len().saturating_sub(1)];
        let prefix = self.owner.segments(parent);
        let arguments: Vec<TokenStream> = match element.events.first().map(|event| &event.call) {
            Some(Call::Method { arguments, .. }) => arguments
                .iter()
                .map(|argument| match argument {
                    CallArg::Literal(literal) => literal.clone(),
                    CallArg::Reference(read) => quote!(#read),
                })
                .collect(),
            Some(Call::Raise(_) | Call::Closure(_)) | None => Vec::new(),
        };
        let copied: Vec<Ident> =
            (0..arguments.len()).map(|at| format_ident!("a{at}", span = spans::hidden())).collect();
        let event = format_ident!("event", span = spans::hidden());
        let variant = embed.variant();
        let wrapped = self.owner.wrapped(quote!(#events::#variant(#event, #(#copied),*)));
        let segment = &place.segment;

        quote_spanned!(span=> {
            #(let #copied = #arguments;)*
            <#part as ::aethereal_ui::Part>::build(
                #held,
                #props { #(#entries,)* #rest },
                #segment,
                #prefix,
                &#screen,
                move |#event| #wrapped,
            )
        })
    }

    /// The node of a widget's element: its widget built from its fields and events, its children, and its drag and
    /// drop.
    fn widget(
        &self,
        element: &Element,
        path: &Path,
        place: &Place,
        scope: &Scope,
        styling: &Styling,
        appended: &Appended,
    ) -> TokenStream {
        let built = if element.is("Tabs") {
            self.tabs(element, place, scope)
        } else {
            match &element.repeat {
                Repeat::Once => self.children(element, place, scope),
                Repeat::Items { list, local, key } => self.items(element, place, scope, (list, local, key)),
            }
        };
        let Built { before, extra, children, listed } = built;
        let children = match appended {
            Appended::Nothing => children,
            Appended::After(appended) => quote!({
                let mut all: ::std::vec::Vec<::aethereal_ui::Node> = #children;
                all.extend(#appended);
                all
            }),
        };
        let skipped = if element.is("Tabs") {
            "selected"
        } else {
            ""
        };
        let mut entries: Vec<TokenStream> = element
            .fields
            .iter()
            .filter(|field| field.name != skipped)
            .map(|field| {
                let name = &field.name;
                let value = value(&field.value, scope);
                quote!(#name: #value)
            })
            .collect();
        entries.extend(element.events.iter().map(|event| {
            let name = &event.name;
            let value = self.event(&event.call);
            quote_spanned!(spans::at(event.call.span())=> #name: ::core::convert::Into::into(#value))
        }));
        entries.extend(element.text.iter().map(|text| {
            let string = text.string();
            quote_spanned!(spans::at(text.span())=> text: #string)
        }));
        entries.extend(extra);
        let span = spans::at(span_of(path));
        let rest = fill_stock_defaults(element, &mut entries, span);
        let literal = quote_spanned!(span=> #path { #(#entries,)* #rest });
        let widget = if element.events.is_empty() {
            literal
        } else {
            let raised = self.raised();
            quote_spanned!(span=> ::aethereal_ui::raising::<#raised, _>(#literal))
        };
        if let (Memo::Kept(_), Some(screen)) = (&element.memo, self.owner.screen()) {
            return self.memo(element, path, place, scope, &screen, &widget);
        }
        let Listing { widget, children, built, lines } = listing(widget, children, listed, span);
        let segment = &place.segment;
        let base_node = match (styling, &element.look) {
            (Styling::Own, Look::Unstyled) => {
                quote_spanned!(span=> ::aethereal_ui::Element::node(#widget, #segment, #children))
            }
            (Styling::Own, look) => {
                let style = Self::look(look);
                quote_spanned!(span=> ::aethereal_ui::Element::styled(#widget, #segment, #style, #children))
            }
            (Styling::Given(style), _) => {
                quote_spanned!(span=> ::aethereal_ui::Element::styled(#widget, #segment, #style, #children))
            }
        };
        let node = match lines {
            Some(lines) => quote_spanned!(span=> (#base_node).with_lines(#lines)),
            None => base_node,
        };
        let drag = self.drag(element);
        let drop = self.drop(element);

        quote!({ #before #built #node #drag #drop })
    }

    /// The node of `element`, a composite of the type at `path` marked `memo` in a screen's view, at `place`, read in
    /// `scope`, its screen's library `screen`, built as `widget`: the screen keeps it while each input its markup
    /// writes, a field read from the screen or a local, an event, and its text, is the same as the one it was last built
    /// from at its key path, and its style is too. A literal, and a field left at its default, is the same at each build
    /// of one place in the markup, which the key path names, so it is not compared.
    ///
    /// ```text
    /// Message { memo, message: message, click => self.open(message.id) }
    ///     ──> self.ui.memo(&[…path], Look::Own, || Message { message: message.clone(), click: … },
    ///             |&Message { message: ref a0, click: ref a1, .. }| same(a0, Borrow::borrow(&message)) && same(a1, &…))
    /// ```
    fn memo(
        &self,
        element: &Element,
        path: &Path,
        place: &Place,
        scope: &Scope,
        screen: &TokenStream,
        widget: &TokenStream,
    ) -> TokenStream {
        let span = spans::at(span_of(path));
        let segments = self.owner.segments(&place.path);
        let look = match &element.look {
            Look::Unstyled => quote!(::aethereal_ui::Look::Own),
            look => {
                let style = Self::look(look);
                quote!(::aethereal_ui::Look::Given(#style))
            }
        };
        let mut bound = Vec::new();
        let mut compared = Vec::new();
        let mut bind = |name: &Ident, now: TokenStream| {
            let local = format_ident!("memo_{}", bound.len(), span = spans::hidden());
            bound.push(quote!(#name: ref #local));
            compared.push(quote_spanned!(spans::at(name.span())=> ::aethereal_ui::same(#local, #now)));
        };
        for field in &element.fields {
            match &field.value {
                Value::Text(_) | Value::Literal(_) => {}
                Value::Reference(read) if item(read, scope) => bind(&field.name, quote!(&#read)),
                Value::Reference(read) => {
                    bind(&field.name, quote_spanned!(spans::at(read.span())=> ::core::borrow::Borrow::borrow(&#read)));
                }
                computed @ (Value::Template(_) | Value::Helper(_) | Value::Choice(_)) => {
                    let now = value(computed, scope);
                    bind(&field.name, quote!(&#now));
                }
            }
        }
        for event in &element.events {
            let value = self.event(&event.call);
            bind(&event.name, quote_spanned!(spans::at(event.call.span())=> &::core::convert::Into::into(#value)));
        }
        if let Some(text) = &element.text
            && text.reads()
        {
            let string = text.string();
            bind(&format_ident!("text", span = text.span()), quote!(&#string));
        }
        let same = if compared.is_empty() {
            quote!(true)
        } else {
            quote!(#(#compared)&&*)
        };

        quote_spanned!(span=>
            #screen.memo(#segments, #look, || #widget, |&#path { #(#bound,)* .. }| #same)
        )
    }

    /// The type an element's events convert to: the screen's event enum, or a composite's `E`.
    fn raised(&self) -> TokenStream {
        match &self.owner {
            Owner::Screen { events, .. } => quote!(#events),
            Owner::Composite | Owner::Part { .. } | Owner::Subview { .. } => quote!(E),
        }
    }

    /// The `.with_drag` of a dragged element, its `drop_accepted` and `drop_outside` with it.
    fn drag(&self, element: &Element) -> TokenStream {
        let Drag::Carries(payload) = &element.drag else {
            return quote!();
        };
        let accepted = self.drag_end(&element.accepted, &quote!(accepted));
        let outside = self.drag_end(&element.outside, &quote!(outside));

        // A method call copies the payload out whether the reference names it or a list's binding lends it.
        let copied = quote_spanned!(spans::at(payload.span())=> {
            use ::aethereal_ui::__private::Lent as _;
            (#payload).lent()
        });

        quote_spanned!(spans::at(payload.span())=> .with_drag(::aethereal_ui::DragSource::new(#copied) #accepted #outside))
    }

    /// The call of the source's builder `method` that gives it `raised`, the event of one of its drag's ends, if any.
    fn drag_end(&self, raised: &Raising, method: &TokenStream) -> TokenStream {
        let Raising::Raises(call) = raised else {
            return quote!();
        };
        let event = self.event(call);

        quote_spanned!(spans::at(call.span())=> .#method(#event))
    }

    /// The `.with_drop` of an element that takes drops: its event, and the method that names the payload's kind.
    fn drop(&self, element: &Element) -> TokenStream {
        let Dropping::Takes(call) = &element.drop else {
            return quote!();
        };
        let event = self.event(call);
        let method = match call {
            Call::Method { method, .. } => quote_spanned!(spans::at(method.span())=> Self::#method),
            Call::Raise(name) => quote_spanned!(spans::at(name.span())=>
                ::core::compile_error!("a composite takes no drops: a drop calls a screen's method")
            ),
            Call::Closure(closure) => quote_spanned!(spans::at(closure.span())=>
                ::core::compile_error!("a drop calls a screen's method, which names the payload's kind")
            ),
        };

        quote_spanned!(spans::at(call.span())=> .with_drop(::aethereal_ui::DropTarget::new(#event, #method)))
    }

    /// The children of an element that builds each once, at its place in the markup.
    fn children(&self, element: &Element, place: &Place, scope: &Scope) -> Built {
        if element.children.is_empty() {
            return Built::children(quote!(::std::vec::Vec::new()));
        }
        let children = format_ident!("children", span = spans::hidden());
        let pushes = element.children.iter().zip(0_u32..).map(|(child, at)| {
            let at = Literal::u32_unsuffixed(at);
            let place = place.within(quote!(::aethereal_ui::Segment::Place(#at)));
            self.shown(child, &place, scope, |node| quote!(#children.push(#node);))
        });

        // Each child pushes at most one node, so their count bounds the vector and it never grows.
        let most = Literal::usize_unsuffixed(element.children.len());

        Built::children(quote!({
            let mut #children = ::std::vec::Vec::with_capacity(#most);
            #(#pushes)*
            #children
        }))
    }

    /// The children of an element whose `items` repeat its one child: every item, each at its key, and, in a screen,
    /// the rows its screen says it shows, for a type that windows them.
    fn items(&self, element: &Element, place: &Place, scope: &Scope, (list, local, key): Items<'_>) -> Built {
        let [children, items] = ["children", "items"].map(|name| format_ident!("{name}", span = spans::hidden()));
        let keyed = key_of(place);
        let within = scope.with(local);
        let template = place.item(&keyed);
        let push = self.template(element, &template, &within, |node| quote!(#children.push(#node);));

        // Each item pushes at most one node, so the iterator's lower bound sizes the vector, and a list of known
        // length never grows it. The list is evaluated once, and the `match` keeps a temporary list alive for the loop.
        let every = quote!(match ::core::iter::IntoIterator::into_iter(&#list) {
            #items => {
                let mut #children = ::std::vec::Vec::with_capacity(::core::iter::Iterator::size_hint(&#items).0);
                for #local in #items {
                    let #keyed = ::aethereal_ui::ItemKey::from(#key);
                    #push
                }
                #children
            }
        });

        let listed = self.owner.screen().map_or(Listed::Whole, |screen| {
            Listed::Windowed(self.rows(element, place, scope, &screen, (list, local, key)))
        });

        Built { before: TokenStream::new(), extra: Vec::new(), children: every, listed }
    }

    /// The rows of a screen's list whose type windows them: only those its screen says can show, asked by the list's
    /// own key path and the widget, `windowed`, and each built by its place in the list, `(Lines, Vec<Node>)`.
    fn rows(
        &self,
        element: &Element,
        place: &Place,
        scope: &Scope,
        screen: &TokenStream,
        (list, local, key): Items<'_>,
    ) -> TokenStream {
        let [path, source, rows, at, windowed] =
            ["path", "source", "rows", "at", "windowed"].map(|name| format_ident!("{name}", span = spans::hidden()));
        let keyed = key_of(place);
        let within = scope.with(local);
        let template = place.item(&keyed);
        let push = self.template(element, &template, &within, |node| quote!(#rows.push(#at, #node);));
        let segments = self.owner.segments(&place.path);

        quote!({
            let #path = ::aethereal_ui::KeyPath::of(#segments);
            let #source = &#list;
            let mut #rows = #screen.rows(&#path, &#windowed, #source.len(), |#at: usize| {
                let #local = &#source[#at];
                ::aethereal_ui::ItemKey::from(#key)
            });
            for #at in #rows.places() {
                let #local = &#source[#at];
                let #keyed = ::aethereal_ui::ItemKey::from(#key);
                #push
            }
            #rows.finish()
        })
    }

    /// The panel of a `Tabs`' open tab, at that tab's place, and the titles of every tab, from their `Tab`s.
    fn tabs(&self, element: &Element, place: &Place, scope: &Scope) -> Built {
        let [selected, panels] = ["selected", "panels"].map(|name| format_ident!("{name}", span = spans::hidden()));
        let open = field(element, "selected", scope);
        let titles = element.children.iter().map(|tab| field(tab, "title", scope));
        let arms = element.children.iter().zip(0_u32..).map(|(tab, at)| {
            let at = Literal::u32_unsuffixed(at);
            let place = place.within(quote!(::aethereal_ui::Segment::Place(#at)));
            let node = self.node(tab, &place, scope, &Styling::Own, &Appended::Nothing);
            quote!(#at => ::std::vec![#node],)
        });
        let before = quote!(
            let #selected = #open;
            let #panels = match #selected {
                #(#arms)*
                _ => ::std::vec::Vec::new(),
            };
        );
        let extra = vec![quote!(titles: ::std::vec![#(#titles),*]), quote!(selected: #selected)];

        Built { before, extra, children: quote!(#panels), listed: Listed::Fixed }
    }

    /// The one child of an element with `items`, its template, built at `place` and handed to `push`.
    fn template(
        &self,
        element: &Element,
        place: &Place,
        scope: &Scope,
        push: impl Fn(TokenStream) -> TokenStream,
    ) -> TokenStream {
        let [template] = element.children.as_slice() else {
            return quote!(::core::compile_error!("`items` repeats one child"););
        };

        self.shown(template, place, scope, push)
    }

    /// `child`'s node at `place`, handed to `push` while it is shown: always, while its `bool` is true, or while its
    /// `Option` is `Some`, its value named by its local within it.
    fn shown(
        &self,
        child: &Element,
        place: &Place,
        scope: &Scope,
        push: impl Fn(TokenStream) -> TokenStream,
    ) -> TokenStream {
        // A part held in an `Option` is built while it is `Some`, as its own condition within its `show`.
        let push = |node: TokenStream| match &child.kind {
            Kind::Part(embed @ Embed { optional: Some(_), .. }) => {
                let held = held();
                let place = embed.place();
                let pushed = push(node);
                quote_spanned!(spans::at(embed.this.span)=>
                    if let ::core::option::Option::Some(#held) = &#place { #pushed }
                )
            }
            Kind::Part(_) | Kind::Subview(_) | Kind::Widget(_) | Kind::Child(_) => push(node),
        };
        match &child.shown {
            Shown::Always => push(self.node(child, place, scope, &Styling::Own, &Appended::Nothing)),
            Shown::While(condition) => {
                let pushed = push(self.node(child, place, scope, &Styling::Own, &Appended::Nothing));
                let expr = condition.expression();
                quote_spanned!(spans::at(condition.span())=> if #expr { #pushed })
            }
            Shown::Bound(option, local) => {
                let within = scope.with(local);
                let pushed = push(self.node(child, place, &within, &Styling::Own, &Appended::Nothing));
                let source = if option.ends_in_call() {
                    quote!(#option)
                } else {
                    quote!(&#option)
                };
                quote_spanned!(spans::at(option.span())=>
                    if let ::core::option::Option::Some(#local) = #source { #pushed }
                )
            }
        }
    }

    /// What an event's field holds: in a screen, the variant of its event enum its method names, holding the
    /// arguments copied now; in a composite, the event it passes on.
    fn event(&self, call: &Call) -> TokenStream {
        match (&self.owner, call) {
            (
                Owner::Screen { events, .. } | Owner::Part { events, .. } | Owner::Subview { events, .. },
                Call::Method { method, arguments, .. },
            ) => {
                let variant = variant(method);
                let span = spans::at(method.span());
                let event = if arguments.is_empty() {
                    quote_spanned!(span=> #events::#variant)
                } else {
                    let args = arguments.iter().map(|arg| match arg {
                        CallArg::Literal(lit) => lit.clone(),
                        CallArg::Reference(read) => quote!(#read),
                    });
                    quote_spanned!(span=> #events::#variant(#(#args),*))
                };
                self.owner.wrapped(event)
            }
            (
                Owner::Screen { events, closures, .. }
                | Owner::Part { events, closures, .. }
                | Owner::Subview { events, closures, .. },
                Call::Closure(closure),
            ) => {
                let span = spans::at(closure.span());
                closures.iter().find(|(known, _)| ptr::eq(*known, closure)).map_or_else(
                    || quote_spanned!(span=> ::core::compile_error!("an event's closure has no variant")),
                    |(_, variant)| self.owner.wrapped(quote_spanned!(span=> #events::#variant)),
                )
            }
            (Owner::Composite, Call::Raise(name)) => quote!(#name),
            (Owner::Screen { .. } | Owner::Part { .. } | Owner::Subview { .. }, Call::Raise(name)) => {
                quote_spanned!(spans::at(name.span())=>
                    ::core::compile_error!("an event of a screen calls one of its methods")
                )
            }
            (Owner::Composite, Call::Method { method, .. }) => quote_spanned!(spans::at(method.span())=>
                ::core::compile_error!("a composite has no methods: it passes on one of its `raises`")
            ),
            (Owner::Composite, Call::Closure(closure)) => quote_spanned!(spans::at(closure.span())=>
                ::core::compile_error!("a composite has no `self` a closure runs in: it passes on one of its `raises`")
            ),
        }
    }
}

/// The value of `element`'s field `name`, which the check found it sets.
fn field(element: &Element, name: &str, scope: &Scope) -> TokenStream {
    element.field(name).map_or_else(
        || quote!(::core::compile_error!("a field the markup needs is not set")),
        |field| value(&field.value, scope),
    )
}

/// A comparison's right-hand side, `show: lhs == rhs` or `lhs != rhs`: written as it is, without cloning.
pub(super) fn compared(value: &Value) -> TokenStream {
    match value {
        Value::Text(literal) => quote!(#literal),
        // The check refuses a template compared with, so this only stands in its place.
        Value::Template(text) => text.string(),
        Value::Literal(literal) => literal.clone(),
        Value::Reference(read) => quote!(#read),
        Value::Helper(helper) => helper_call(helper),
        Value::Choice(choice) => {
            let condition = choice.condition.expression();
            let then = compared(&choice.then);
            let otherwise = compared(&choice.otherwise);
            quote_spanned!(spans::at(choice.condition.span())=> (if #condition { #then } else { #otherwise }))
        }
    }
}

/// A setting's value as its field takes it: a string literal turned into the field's type, another literal as it is,
/// a Rust item as it is, a reference into the screen or a local cloned, so the widget holds its own, a helper called
/// with its arguments copied, and a choice of two such values.
fn value(value: &Value, scope: &Scope) -> TokenStream {
    match value {
        Value::Text(literal) => {
            quote_spanned!(spans::at(literal.span())=> <_ as ::aethereal_ui::__private::Literal>::literal(#literal))
        }
        Value::Template(text) => {
            let arguments = text.arguments();
            quote_spanned!(spans::at(text.literal.span())=>
                <_ as ::aethereal_ui::__private::Template>::template(#arguments)
            )
        }
        Value::Literal(literal) => literal.clone(),
        Value::Reference(read) if item(read, scope) => quote!(#read),
        Value::Reference(read) => quote_spanned!(spans::at(read.span())=> #read.clone()),
        Value::Helper(helper) => helper_call(helper),
        Value::Choice(choice) => {
            let condition = choice.condition.expression();
            let then = self::value(&choice.then, scope);
            let otherwise = self::value(&choice.otherwise, scope);
            quote_spanned!(spans::at(choice.condition.span())=> if #condition { #then } else { #otherwise })
        }
    }
}

/// The call of a style function, each argument written as it is, or borrowed as the markup borrows it.
fn called(styled: &Styled) -> TokenStream {
    let path = &styled.path;
    let arguments = styled.arguments.iter().map(|argument| match argument {
        StyleArg::Literal(literal) => literal.clone(),
        StyleArg::Reference(read) => quote!(#read),
        StyleArg::Borrowed(and, read) => quote!(#and #read),
    });

    quote_spanned!(spans::at(span_of(path))=> #path(#(#arguments),*))
}

/// A helper's call, each argument the value its condition computes.
fn helper_call(helper: &Helper) -> TokenStream {
    let path = &helper.path;
    let arguments = helper.arguments.iter().map(Condition::expression);

    quote_spanned!(spans::at(span_of(path))=> #path(#(#arguments),*))
}

/// An element's list, its local, and its key, as its `items` names them.
type Items<'markup> = (&'markup Reference, &'markup Ident, &'markup Reference);

/// What a widget's node is built from, besides its own settings: statements written before it, fields of its widget
/// the macro sets, the expression of its children, and whether they are a list's items.
struct Built {
    before: TokenStream,
    extra: Vec<TokenStream>,
    children: TokenStream,
    listed: Listed,
}

impl Built {
    /// Children alone, with nothing before them and no field set.
    fn children(children: TokenStream) -> Self {
        Self { before: TokenStream::new(), extra: Vec::new(), children, listed: Listed::Fixed }
    }
}

/// Whether an element's children are a list's items, and so how its widget is finished.
enum Listed {
    /// They are not: its children are those its markup writes.
    Fixed,
    /// They are a composite's list, every item built: its widget is refused as the composite is built when its type
    /// windows its items.
    Whole,
    /// They are a screen's list: every item built, or, when its widget's type windows them, the rows and lines this
    /// expression asks the screen for.
    Windowed(TokenStream),
}

/// A widget finished as its children's listing says: the expression of the widget and of its children, after the
/// statements `built`.
struct Listing {
    widget: TokenStream,
    children: TokenStream,
    built: TokenStream,
    lines: Option<TokenStream>,
}

/// `widget` and `children` finished as `listed` says, written at `span`: a screen's list asks the widget's type
/// whether it windows directly (`Scroll`) or slices as a flex section (`Column` / `Row`), and the compiler folds the
/// unused branch away at compile time.
fn listing(widget: TokenStream, children: TokenStream, listed: Listed, span: proc_macro2::Span) -> Listing {
    match listed {
        Listed::Fixed => Listing { widget, children, built: TokenStream::new(), lines: None },
        Listed::Whole => {
            let widget = quote_spanned!(span=> ::aethereal_ui::whole(#widget));
            Listing { widget, children, built: TokenStream::new(), lines: None }
        }
        Listed::Windowed(rows) => {
            let [windowed, items, lines, shown, section_lines] =
                ["windowed", "items", "lines", "shown", "section_lines"]
                    .map(|name| format_ident!("{name}", span = spans::hidden()));
            let built = quote_spanned!(span=>
                let (#windowed, #items, #section_lines) = {
                    let #windowed = #widget;
                    if ::aethereal_ui::windows(&#windowed) || ::aethereal_ui::section_axis(&#windowed).is_some() {
                        let (#lines, #shown) = #rows;
                        if ::aethereal_ui::windows(&#windowed) {
                            (::aethereal_ui::Element::window(#windowed, #lines), #shown, ::aethereal_ui::Lines::Whole)
                        } else {
                            (#windowed, #shown, #lines)
                        }
                    } else {
                        (#windowed, #children, ::aethereal_ui::Lines::Whole)
                    }
                };
            );
            Listing { widget: quote!(#windowed), children: quote!(#items), built, lines: Some(quote!(#section_lines)) }
        }
    }
}

/// The local a part held in an `Option` is named by while it is `Some`.
fn held() -> Ident {
    format_ident!("part", span = spans::hidden())
}

/// The local of the key of an item built within the node at `place`, numbered by how deep it stands, so a list within
/// an item still names the keys of the items around it.
fn key_of(place: &Place) -> Ident {
    format_ident!("key_{}", place.path.len(), span = spans::hidden())
}

/// Whether `read` names a Rust item, which is written as it is: a path of more than one segment, or a name that is no
/// local or param in `scope`.
fn item(read: &Reference, scope: &Scope) -> bool {
    match &read.head {
        Head::This(_) => false,
        Head::Name(name) => !scope.holds(name),
        Head::Path(_) => true,
    }
}

/// The variant of a screen's event enum that calls `method`: its name in upper camel case.
pub fn variant(method: &Ident) -> Ident {
    let name: String = method
        .to_string()
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
        })
        .collect();

    Ident::new(&name, method.span())
}

/// Where a path is written, by its last segment, the widget's or style's own name.
fn span_of(path: &Path) -> proc_macro2::Span {
    path.segments.last().map_or_else(proc_macro2::Span::call_site, |last| last.ident.span())
}

/// Total number of markup elements rooted at `element` (inclusive).
fn subtree_elements(element: &Element) -> usize {
    1 + element.children.iter().map(subtree_elements).sum::<usize>()
}

/// Fills omitted defaultable fields on stock widgets and returns the struct-update `..Default::default()` tail when
/// applicable. Generic event widgets (`Button`, `Toggle`, `Slider`, `TextInput`, `Tabs`) and `Picture` expand their
/// optional fields explicitly on `..` so their screen event enum `E` never needs `Default`.
fn fill_stock_defaults(element: &Element, entries: &mut Vec<TokenStream>, span: proc_macro2::Span) -> TokenStream {
    let defaulted = matches!(element.rest, Rest::Defaulted(_));
    let mut add = |name: &str, value: TokenStream| {
        if !element.has_setting(name) {
            let ident = Ident::new(name, span);
            entries.push(quote_spanned!(span=> #ident: #value));
        }
    };
    if element.is("Button") || element.is("Toggle") {
        add("disabled", quote_spanned!(span=> false));
        return quote!();
    }
    if element.is("Slider") {
        add("commit", quote_spanned!(span=> ::aethereal_ui::Raises::Nothing));
        add("disabled", quote_spanned!(span=> false));
        if defaulted {
            add("min", quote_spanned!(span=> 0.0));
            add("max", quote_spanned!(span=> 1.0));
            add("step", quote_spanned!(span=> 0.0));
        }
        return quote!();
    }
    if element.is("TextInput") {
        add("placeholder", quote_spanned!(span=> ::aethereal_ui::Str::empty()));
        add("read_only", quote_spanned!(span=> false));
        add("disabled", quote_spanned!(span=> false));
        if defaulted {
            add("submit", quote_spanned!(span=> ::aethereal_ui::Raises::Nothing));
            add("blur", quote_spanned!(span=> ::aethereal_ui::Raises::Nothing));
            add("most_lines", quote_spanned!(span=> 1));
            add("enter", quote_spanned!(span=> ::aethereal_ui::widgets::Enter::Submits));
        }
        return quote!();
    }
    if element.is("Tabs") {
        if defaulted {
            add("selected", quote_spanned!(span=> 0));
        }
        return quote!();
    }
    if element.is("Picture") {
        if defaulted {
            add("fit", quote_spanned!(span=> ::aethereal_ui::widgets::PictureFit::ScaleDown));
        }
        return quote!();
    }
    if !defaulted {
        if element.is("Popup") {
            add("scrim", quote_spanned!(span=> ::core::option::Option::None));
        } else if element.is("Scroll") {
            add("scrollbar", quote_spanned!(span=> ::aethereal_ui::widgets::Scrollbar::Reserve));
        }
        return quote!();
    }
    match element.rest {
        Rest::Written => quote!(),
        Rest::Defaulted(rest_span) => quote_spanned!(spans::at(rest_span)=> ..::core::default::Default::default()),
    }
}
