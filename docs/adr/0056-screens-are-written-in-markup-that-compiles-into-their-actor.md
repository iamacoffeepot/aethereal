# ADR-0056: Screens are written in markup that compiles into their actor

- **Status:** Accepted
- **Date:** 2026-11-12

## Context

Programs need screens: the dev overlay (`aethereal-overlay`, drawn by hand today), and a game's HUD, inventory, chat, and settings. Agents will write most of them, and people will read and review them, so a screen has to be readable text whose structure and intent show at a glance, and it has to diff and merge as text. Markup written in a Rust macro keeps that: it is text, and it reads as the tree it builds.

An earlier widget library in another engine failed in two ways, and both are hard constraints here:

- **It added things to the actor framework** that only the library needed: inline children, handler sets, input shells, widget kinds. They got in the way of everything else. This library adds nothing to the actor framework; it is plain code inside the actor that uses it.
- **It caused draw-order problems for other actors.** This library draws only through its actor's own list.

What is already decided:

- **Draw order is declared, and input follows it** (ADR-0055: `DrawList`, `Entry::{Draw, Run, Call, Hit, Keys}`). An actor's list orders its own draws and calls its direct children. A call places its child with an area: `Area::Inherit { origin, clip }` draws the child in the caller's coordinates, and `Area::Absolute { clip }` draws it in window pixels (`Area::inherit`, `Area::absolute`, `Area::WINDOW`, `Area::CALLER`, `Clip::{Whole, To}`). A child is always cut to its caller's clip.
- **The pointer reaches what was drawn under it, top-down** (ADR-0055: `Pointed { window, entry, event }`, `Pointer::{Blocks(Cursor), Passes(Cursor), Ignores}`). `entry` is the index in the list the actor last sent, and positions arrive in the entry's own coordinates. A held button keeps sending to the entry it pressed.
- **Keys reach declarations top-down** (ADR-0055: `Entry::Keys { frame, keys, blocks }`). Focus is a declaration: an actor that wants every key lists every key, blocking.
- **Text is laid out and drawn by the renderer** (ADR-0052: `CreateText`, `WriteText`, `MoveText { at, layer, opacity, clip }`).
- **A running guest moves onto new code, and its state moves with it by schema** (ADR-0054).
- **An actor waits by running a `Sleep` job** (ADR-0018: `Sleep`).

## Decision

**A screen is an actor. Its view is written as markup in a Rust macro, `aethereal_ui::view!`, in the screen's own `.rs` file: each element is a widget, each setting or event a typed field of it, children give layout and draw order, and references name what the view reads from the screen in a small subset of Rust. The macro expands the markup into the actor's Rust, and the styles it names are Rust items, made by `aethereal_ui::style!`. Nothing reads markup at runtime. In a `Prepare` after any other turn of its actor, the screen builds its widget tree and compares it with the last; only when it changed, or something outside it did, does the screen lay it out with Taffy and send what changed of its one draw list. Widgets are library code with no actors of their own. A panel with a life of its own is a child actor, placed by a call's area.**

```
inventory.rs: view! + style! ── rustc (macro) ──> enum + impl View + screen! ── Inventory (an actor)

Inventory:  mail ──> turn (&mut self)
            Prepare ──> a turn or a layout since the last? ──> widget tree, otherwise the last one stands
                    ──> same as the last, nothing outside changed? ──> nothing sent
                                          └─> otherwise: Taffy ──> draws, kept by key ──> what changed, DrawList
            Pointed / Keyed ──> widget by entry ──> primitive's state ──> event ──> the screen's &mut self method
```

### A screen is an actor

- **The screen's struct is its model, its methods are its controller, and its markup is its view.** It talks to game actors by mail and keeps its own copy of what it shows.
- **Widgets are not actors.** They are code in the screen's actor, and nothing about them is mail.
- **A screen rebuilds in `Prepare`.** `Prepare` is the shared stage between `Tick` and `Render` (ADR-0020): it begins once every turn of the frame's `Tick` has run, and finishes before `Render` draws, so a rebuild sees every turn of the frame and what it sends is handled before the frame is drawn. A program that has screens runs it, `with_cycle::<(Tick, Prepare, Render)>()`; the library subscribes its screen to it as the screen begins. Nothing is added to the actor framework.
  - **A screen builds its tree in the first `Prepare` after anything its view reads may have changed, and compares it with the last.** A view reads its actor alone, so until something changes the actor it would build the tree it built, and building one is not cheap: a program's whole window, left alone, would spend most of a core on trees it lets go of. What may change the actor is known without anyone marking it:
    - **Any turn of it but its `Prepare`**, whichever library's handler takes it, and whatever it did. The library is told of each before it runs (ADR-0059: `Watches`), so no handler says what it changed and none can forget to.
    - **What the screen did in its last `Prepare`.** A layout, as a view may read where the last one put a widget (`Screen::laid`) and a scroll builds the items the last one found can show; a look at its tooltips and hover popups, which opens and shuts them; and an animation that settled. An animation under way that is repainted alone (ADR-0074) builds no view.
    - **Its first `Prepare` on new code** (ADR-0054). What the screen keeps of this is let go of as it moves, so a screen nothing happened to still shows what its new view builds.

    Otherwise the last tree stands, and the `Prepare` does all it does with an identical one: it steps animations, follows a held drag, and looks at what expired. `Screen::wants_view` answers which it is. A screen stays subscribed to `Prepare` either way. An empty turn costs next to nothing, while a screen that left the stage would have to be woken by everything above, and a move onto new code runs no turn that could.
  - **A tree that was built is compared whole.** Identical, the screen does nothing more: no layout and no mail, and the renderer keeps the last list (ADR-0031). Different, it lays the tree out, compares its draws with the last by key, and sends only what changed. So layout runs only when something changed. What it compares is what each node's layout reads and what its drawing reads: a tree that differs from the last only in what its widgets draw is drawn again in the boxes the last layout gave, and Taffy does not run (see Layout is Taffy).
  - **A composite marked `memo` is built only when what it is built from changed.** `Message { memo, message: message }` in a screen's view keeps the composite at its key path while its type, each field and event its markup writes, and its style are equal to what it was last built from there; the last tree's subtree is taken whole in its place. A composite is a function of its params, so the subtree it would build is the one taken, and a screen never shows a composite built from inputs it no longer holds. See Your own widgets.
  - **A frame costs what changed.** The comparison neither walks nor compares a kept composite's subtree, and stamps each node with the build at which it last laid out otherwise and last drew otherwise. The tree's flattening into tree order is kept from one layout to the next, and a node at the path of one in the last takes its path and its children's places from it, so only a node new to the tree makes a path. What a screen keeps of each node, its layout and its listing, is kept in that order and follows its node to where it stands in the next, and holds while the node's stamps are no later than the build it was kept from. The list is made again only when its order, its keys, or a draw's placement changed, so a frame whose draws change only in what they hold sends their records and nothing else.
  - **Some changes come from outside the tree,** and each makes the next `Prepare` lay out though the tree is identical: a font's metrics coming, the screen's size, frame, or UI scale changing, a widget's state changing on input, the screen's focus moving, and active declarative paint/transform animations ticking inside `Screen.unkept` (ADR-0074: `Animator`, `MotionPolicy`, paint-only `Style` channels that skip Taffy layout). Each goes through the library, so the library knows.
- **Draws are kept by widget key.** A rebuild compares the new tree with the last and sends only what changed: a moved text is a `MoveText`, a changed one is a `WriteText`, and an unchanged widget sends nothing.
  - **A widget that would draw what it drew is not drawn again.** What each widget listed is kept in tree order, following its node, with what its listing read beside its node: where it is drawn, compared to the bit, its state, how it stands with focus, a drag, and the pointer, and whether its surface is live. A node whose settings, style, or drag and drop changed in any way since it was listed is stamped later than what it kept, which no longer holds, and what a node that left the tree kept goes with it; a layout that waited for a font's metrics keeps nothing, and a draw the renderer did not make is drawn anew. A widget that reads what it read lists its places and its hit again, and nothing of its draws is built, compared, or written.
  - **What a scroll holds is listed within one shift.** It is drawn in the scroll's content's coordinates, where its offset is not counted, cut to all the scroll may slide through, a reach its extent does not bound, and a shift of the screen's own list (ADR-0055) moves it back by the offset and cuts it to the scroll's content box. So a row that stays in view as the scroll slides, or as what it holds grows past the row, reads what it read and is not drawn again, and only the shift moves; a row entering the window is drawn, and one leaving is let go. Input through an entry within the shift is moved back into the screen's coordinates, as a press held keeps where its entry was at the press.
  - **A draw that goes is released only after the next list is sent**. A draw a layout drops, or makes anew, is kept as retired until every draw of the list replacing it is made and that list is sent, and is released then. So the list the renderer draws by never names a placement already let go, and rows a scroll slides past, or a label shown in place of another, never blank for a frame.
  - **A run of plain fills is drawn by a second program, from records a quarter the size**. A run of a widget's quads that are all solid, square, and borderless, as a chart's columns and a panel's fill are, is drawn by the library's fill program, whose record is the quad's box, already cut to its clip, and its colour: 32 bytes, where the library's program reads 128 for a quad's border, corners, texture, and slices. A widget that redraws hundreds of quads each frame, as the dev overlay's charts do, then writes a quarter of the bytes. A run holding any other quad stays the library's, so a widget that mixes them draws no more layers than before. A fill's cut edge is eased as its other edges are, where the library's program cuts it sharp.
  - **A new text and the rest of its list show on the same frame**. The renderer answers a new text once it can be drawn, at once when its glyphs are all in the atlas and otherwise once the last is written in (ADR-0052), and the library sends a list only once every draw in it is made, so a panel never shows a frame or more before the text on it. A written text needs no wait, as it shows what it was until its new glyphs are in.
  - **Each widget that draws is a placement of its own, so a screen draws more calls than one hand-batched list**. A layer is kept by its widget's key so that a change sends only that widget's records, and texts sit between the quads in tree order, so neighbouring widgets' quads are not merged into one placement. The dev overlay's band draws its panel, its lines, and each graph as a placement where its hand-written list drew them all as one, and its scrollback a text for each row shown where it drew one for all.

### Markup

```rust
// inventory.rs
use aethereal_ui::prelude::*;
use crate::theme::*;

aethereal_ui::style! {
    pub inventory: panel { gap: 8, padding: 12 }
    pub title: text { font_size: 24 }
    pub slots: grid { columns: 6, gap: 4 }
}

aethereal_ui::view! { Inventory, ui,
    Column { style: inventory,
        Text { style: title, "Inventory" }
        Text { "Gold: {self.gold}" }

        Grid { style: slots, items: self.items as item key item.id,
            Tooltip { ..,
                ItemSlot { item: item, click => self.select(item.id), drag: item.id, drop => self.place(item.slot) }
                Text { "{item.name}" }
            }
        }

        Column { style: detail, show: self.selected_item() as item,
            Text { "{item.name}" }
            Button { click => self.equip(item.id), Text { "Equip" } }
        }
    }
}

#[aethereal_ui::events]
impl Inventory {
    fn select(&mut self, turn: &mut Turn<'_, Self>, item: ItemId) -> Result<(), Fault> { … }
    fn place(&mut self, turn: &mut Turn<'_, Self>, to: SlotId, dragged: ItemId) -> Result<(), Fault> { … }
    fn equip(&mut self, turn: &mut Turn<'_, Self>, item: ItemId) -> Result<(), Fault> { … }
}
```

`panel`, `text`, `grid`, and `detail` are the theme's styles, brought in by its `use`; `inventory`, `title`, and `slots` are the screen's own, each starting from one of them.

- **A screen's markup is one call of `aethereal_ui::view!` in the screen's own `.rs` file:** the screen's type, the field that holds its library, as `screen!(Inventory, ui)` names it, then the root of its tree. Its styles and its methods sit in the same file or beside it, as ordinary Rust.
- **An element is written `TypeName { settings, children, text }`, and its name is the widget's Rust type name, exactly:** `ItemSlot { … }` is `ItemSlot`, so a search finds the type and every use. Element names are capitalized because types are. That is the shape of Dioxus's `rsx!`.
- **A lowercase element is a markup keyword, not a type.** The lowercase elements are `child` (see Child actors), `subview` (stateless screen slices), and `children` (caller-children placement slot inside `widget!`), so a reader tells a widget from a keyword on sight.
- **`name: prompt` names a node for the screen's own code**, which finds it by that name, never by counting places in the markup (see Named nodes).
- **A `name: value` pair is one of the widget's settings, and a `name => call` pair one of its events,** each in snake_case as its Rust field is. A literal value is parsed by the setting's type: `6`, `"Equip"`, `true`. Settings and events are separated by commas, as a struct's fields are, and come before children and text.
- **`style:` names the style an element is built in, called with arguments when it takes them**: `style: title`, `style: kit::btn(&self.palette)`, `style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Sumi)`, `style: body(&palette, if disabled { Ink::Dim } else { Ink::Text })`. Each argument is a literal, a reference, a borrowed reference (`&palette`), a boolean condition, or an `if cond { a } else { b }` choice, checked as any reference in the markup is (see Styles are Rust items).
- **`tooltip:` attaches a hover tooltip directly to an element** without wrapping it in boilerplate `Tooltip { … Column { Text { … } } }`: `tooltip: "Save"` (with optional `tooltip_side:`, `tooltip_delay:`, `tooltip_style:`, and `tooltip_text_style:`) desugars to a `Tooltip` (or transparent `Stack` when the tip text is empty) placing the element and its `name:` at `Segment::Place(0)` so named `KeyPath`s stay exact.
- **A nested element is a child, and children are both layout order and draw order.** A later child draws over an earlier one.
- **A string literal is the widget's text,** and may hold references, as a `format!` string does: `"Gold: {self.gold}"`.
- **A string literal sets the widget's `text` field, so a widget with no `text` holds a `Text` child for its label**: `Button { click => self.equip(item.id), Text { "Equip" } }`. The macro cannot see a widget's fields, so it cannot tell a label to go into a child.
- **`..` among an element's settings leaves the fields the markup does not write at their defaults**: for non-event widgets it expands to `..Default::default()`, and for `widget!` composites that declare both `raises` and default prop values (`open: bool = false`) it expands via `DefaultWith<E>` so the screen event enum `E` never needs `Default`. Without `..`, every field is written, as in a struct literal, so a field added to a widget is a build error in each screen that does not write it.
- **Any inherent impl holding a screen's or part's event methods carries `#[aethereal_ui::events]`**. A variant of the event enum holds the arguments the view copies, `Select(ItemId)`, while the markup writes only their values (`item.id`, literals, or enum variants). Each `#[aethereal_ui::events]` impl emits per-method `aethereal_ui::__private::EventArg<HASH, INDEX>` impls on the screen or part type, keyed by the 128-bit FNV-1a hash of the method name. Event handlers can therefore be split cleanly across any number of `#[aethereal_ui::events] impl Screen` blocks in any module, and `view!`, `subview!`, and `part!` resolve argument types directly without importing any generated trait.
- **Markup is Rust tokens laid out as the tree it builds,** so its structure shows at a glance, it diffs and merges as text, and an agent writes it as it writes the Rust around it.

### References are a small subset of Rust

- **A reference needs no braces, since Rust tokens already tell it from a literal**: `6`, `"detail"`, and `true` are literals; `self.gold`, `item.name`, `self.selected_item()`, and `self.select(item.id)` are references.
- **`self` is the screen.** A field reads as `self.gold`, and a method call as `self.selected_item()`: the parentheses show it is a call. A name without `self` is a local made by `as`: `item.name`.
- **Any other path names a Rust item, such as an enum variant or a constant, and rustc checks it:** `side: Side::Below`, `inside: Inside::Closes`, `area: CallArea::Inherit`. So a fixed choice is a path, never a string, and a misspelled one is a build error.
- **Only paths, field access, and method calls whose arguments are paths are allowed.** No operators, literals inside calls, closures, or blocks. A view that needs a computed value calls a `&self` method that computes it, so a negation is a method such as `unlocked()`. Logic lives in Rust, never in the view.
- **A condition combines references, negations, equality/inequality, `&&`, `||`, and parentheses:** `self.open && !self.archived`, `(self.a || self.b) && self.tab != Tab::New`. `show:`, boolean widget fields such as `disabled:`, style arguments, inline `if` choices, and helper arguments all accept conditions.
- **A value may be a pure helper or a choice of two, so a trivial getter need not be written to name one:** `tone: Tone::raised_if(self.wide)` calls an associated function of a Rust type, its path more than one segment, with conditions as its arguments, each copied as an event's are; `tone: if self.wide { Tone::Raised } else { Tone::Neutral }` picks one of two values, and an element's text may be `if self.paused { "Unfreeze" } else { "Freeze" }`, each branch a text as any other. The helper holds the logic, in Rust; the markup names it, and still holds no further operator, no literal inside a method call, no closure, and no block but a branch.
- **A text interpolates as a `format!` string does:** `Text { "Gold: {self.gold}" }`, each part in braces held to the same subset. `{{` and `}}` write a brace.
- **`style` is the one setting whose bare name names a Rust item rather than reading the screen:** `style: title` names a style, and `style: grid { columns: 6 }` extends one in place (see Styles are Rust items).
- **The macro parses each value as a Rust expression and refuses anything outside the subset,** with a `compile_error!` at the offending token.
- **Events take an arrow, `=>`, and settings a colon, `:`.** A `:` value (`show`, `items`, `drag`), and a text, is read when the view is built, and a call in it must be a `&self` method. A `=>` value (`click`, `change`, `drop`) is called when the event fires, and must be a `&mut self` method, or, in a composite, one of its `raises` names. The macro sees one screen's tokens, never another macro's declarations, so it cannot tell a composite's own event from a setting by name: the arrow carries what it cannot look up.

### Lists and conditions are settings, not elements

Every element is a widget; there is no `for` or `if` inside the tree. An `if` in a value or a text chooses what one element holds, never whether it is built.

- **`items` repeats a widget's one child, once per item.** `items: self.items as item key item.id` names the list, the local for each item, and the key that tells items apart. A widget with `items` has exactly one child, its template; a header above a list is a sibling in an outer widget.
- **The widget that lays the items out owns them.** A `Scroll` with `items` builds only the items that can be on screen, so a frame costs what is visible, not what the list holds.
- **Which widgets build only the items that can show is the widget's declaration, not its name**: a primitive says it with `Widget::WINDOWS`, and takes the places of the items it built in `Widget::window`, as `Scroll` does, so a program's own scrolling primitive is windowed the same way. For an element with `items`, `view!` writes both expansions and asks the element's type which one runs, by a constant the compiler folds. A composite never windows its items, and a composite's markup, which has no screen to ask, builds every item; one that holds a widget that windows them is refused as it is built for a screen.
- **`show` takes a `bool` or an `Option`.** With a `bool`, `show: self.unlocked()`, the widget shows while it is true. With an `Option`, `show: self.selected_item() as item`, the widget shows while it is `Some`, and `as` names the value inside.
- **The key keeps each item's widget state with the item** when the list reorders, and drops that state when the item leaves.
- **An item's node is told apart by its key, not its place**: the segment of its key path is `Segment::Item(ItemKey)` where every other node's is `Segment::Place(n)`. An `ItemKey` is a number: the key's type converts with `From`, which the library gives every integer and a program writes for its own ids, so a key that is not a number is a build error. Focus on an item, or within one, clears when the item leaves, as for any key that goes.
- **Two items of one list with one key are refused, never merged**: the first keeps the key, each later one is left out of the tree, with its descendants, and logged at each layout. The rest of the screen still shows, since the fault is in the game's data, not the screen's markup. Two siblings at one place in the markup, which only a tree built by hand can hold, still refuse the whole tree.

**What `items` compiles into**. The tree compares by value, so `items` is not a closure the tree holds: the view builds the items' nodes itself, each at its key.

```rust
// Grid { style: slots, items: self.items as item key item.id, ItemSlot { item: item } }
let built = self.items.iter().map(|item| Element::styled(ItemSlot { item: item.clone() }, Segment::Item(ItemKey::from(item.id)), slot_style(), vec![]));
Node::new(Segment::Place(1), Grid, slots(), built.collect())
```

`Column`, `Row`, `Grid`, and any other container take the same shape. A `Scroll` builds only the items that can show: the view asks the screen which, by the scroll's key path, and builds each by its place in the list, keeping its place beside it.

```rust
// Scroll { items: self.items as item key item.id, Text { "{item.name}" } }
let list = KeyPath::of(&[Segment::Place(0), Segment::Place(2)]);   // the scroll's own path, known to the macro
let source = &self.items;
let mut rows = self.ui.rows(&list, &scroll, source.len(), |at| ItemKey::from(source[at].id));
for at in rows.places() {                                          // the window, from where it stands and its last layout
    let item = &source[at];
    let key = ItemKey::from(item.id);
    rows.push(at, Node::new(Segment::Item(key), Text::new(&item.name), name_style(), vec![]));
}
let (lines, built) = rows.finish();                                // Lines::Window { count, at }, and the rows
Node::new(Segment::Place(2), scroll.list(lines), list_style(), built)
```

- **What a frame builds never rests on a stored or estimated length: it is bounded by the least one.** Each item of a windowed list has a least length along the scroll's axis, so a view `L` pixels long shows at most `ceil(L / least) + 1` items, whatever their real lengths (the pigeonhole principle). The least is read at each layout from the items built: what every node of an item is sure to take along the axis, from its leaves up. A node sized in pixels takes that; any other holds what its children take (summed along a flex that runs along the axis, the longest across one, nothing for a nested scroll or a popup's content) or, for a leaf, one line of its text (`Widget::least`, which a text answers with its font's line at its size, measuring nothing), with its padding and border on both sides; its least and most lengths in pixels bound it; and its margins along the axis add to it. A share, or anything layout works out, counts none, so the least is never longer than a real item. The scroll's gap after each item is added, and the least of those among the items built taken. Items are laid out one after another as any children are, each as long as it is.
- **A scroll stands at an item, by its key** (`Stand`): `At(Anchor { item, key, into })` is the item its view starts in and how many pixels into it; `End` is its end, kept while it stands there by a scroll that keeps to its end; `Item(n)` and `Share(s)` are where a jump or a drag of the bar sends it, and `Unplaced` one never laid out. Each layout settles it: the stand is turned into pixels along the items built, clamped at what the scroll holds' true ends, and turned back into the item the view's start is in. The view builds the window from the stand: the anchor's item, found by its key near its last place, so adding or removing items above it, even five hundred at once, leaves what is on screen where it was; the items the view and the slide past the anchor can reach; and two more each way, so a turn of the wheel and Tab find their next item built. At its end it builds the last items, aligned to the view's end, and appending while it stands there keeps it there. A resize lays out again only the items built, and keeps the anchor's item at the view's start. A slide past the items built, a fling or a page, goes as far as they reach in one pass and keeps the rest in the anchor's `into`; the next view builds from there and its layout settles it on, so a fling is spread over passes and never shows a gap. The focused item is built wherever it stands, so it keeps its focus and its state while scrolled out of view.
- **A row that stays built stays where it was drawn.** The items built are laid out from the content's start, and the window keeps where its first item built stands in the content, its base, which follows an item built in both layouts by its key. What the scroll holds is placed at its base, and its shift is the base and the offset into the items built, so as the window moves past items only the shift moves: an item entering is drawn once, and one leaving is released. An item built in both layouts keeps its place to the bit while the new layout puts it within a hundredth of a pixel of it, as summing the window's lengths from another first item moves it by a part of a pixel that is not there, and a row's drawing is placed where it was laid out, never slid out and back. The base goes back to the content's origin on a jump, and once it passes 16,384 pixels, where an `f32` places a row to a five-hundredth of a pixel, so the roundings that place a row built in both layouts stay well within that hundredth.
- **A scroll's bar is by pixel, though it builds only some.** A bar by item, the anchor's share of the count and the share of the items shown, changes its thumb's length as the view passes items of different lengths: five short messages show five items, one tall reply one, and the thumb shrinks five times though the view moved a few pixels. So each layout measures each item it built, its pitch: from its start to the next item's, the last item's to the end of what was built, and the last built of others its length and what stood between the last two built one after another. The pitches are kept by place, carried from layout to layout, and summed with two Fenwick trees, of the measured pitches and of how many are measured, so the pixels before any item and the whole's are found in `O(log count)` and a frame records only what it built; a pitch and its two tree nodes take some twenty bytes an item, which a list of a million keeps in twenty megabytes. An item never measured counts the mean of those that were, so the whole's length moves smoothly toward the true one as items show, and is exact once each has. The thumb starts at the pixels before the anchor's item and into it, of the whole, and is as long as the view's share of it; a drag of the thumb goes to the pixel at its share, the item it is in and how far in, which the view builds from and its layout settles at. What was measured holds while the scroll's length across its axis and the UI scale hold, past which every item is measured anew, as a wrap changes each one's length. Where items were added or dropped before the window, the pitches move with the first item built in both layouts, by its key, and those at the list's start are measured anew. A list of at most 64 items builds every item it has not measured, once, so its bar is exact from its first layout and never changes its thumb's length as it scrolls, and then windows as a longer one does; past 64 the cost of building every reply once outweighs a thumb that settles as it is scrolled. While it builds every item its bar is by what was built. Jumping goes to an item, its end or the item at a place (`Screen::jump`).
- **A scroll windows its list only while three conditions hold, checked at each layout**: each item has a least length along the axis, as above; each item stands where the items before it put it, as the scroll packs its children at its start without wrapping them (its children are never shrunk); and its length across its axis does not depend on items it does not show, as its style sets it in pixels, or as a share of, or stretched across, a parent whose length across is set so, up to the screen. A scroll whose list fails one builds every item, as it would without windowing, and its screen logs which condition, once, as it starts to; the check reads the scroll, its ancestors, and the items built, so it costs no more than the window.
- **Only a scroll's own `items` are windowed.** A list held by a plain container inside a scroll, `Scroll { Column { items: … } }`, is built whole, as a condition-failing scroll's is, and its screen logs that, once, naming the scroll: give the scroll the list's `items`. Reaching through a wrapper would make the wrapper's own style, padding, and siblings part of the window's arithmetic for no case that needs it.
- **What it costs.** The view names the screen's library field, which `view!` is given after the screen's type, and the scroll's key path, which the macro counts from the markup; the list must be indexed by place (`len` and `[usize]`, as a `Vec`, a slice, or a `VecDeque` is), as only the items built are visited, and the key of the anchor's item is asked of its last place, and of places outward from it only when the list moved under it. A scroll never laid out builds the item it stands at to measure, and shows the rest a frame later; a list of at most 64 items then builds every item once to measure it for its bar. An unchanged list at an unchanged stand is the same tree, so it is skipped.

### Events call the screen's methods

```rust
fn select(&mut self, turn: &mut Turn<'_, Self>, item: ItemId) -> Result<(), Fault> { … }
fn rename(&mut self, turn: &mut Turn<'_, Self>, item: ItemId, text: String) -> Result<(), Fault> { … }
```

- **An event names the method and its arguments:** `click => self.select(item.id)`. The turn is passed implicitly, as Rust passes `self`.
- **An event's arguments are copied when the view is built, and must be `Copy`.** That steers them to ids, never to a snapshot of an item that may have changed between the draw and the click.
- **A widget that hands a value with its event hands it after the arguments:** a text input's `change` and `submit` the text, a toggle's `change` whether it is on, a slider's `change` its value. `change => self.rename(item.id)` calls `rename(turn, item, text)`.
- **rustc checks the call against the method's signature:** the macro writes the call with the markup's spans, so an error in it points at the event.
- **A method an event calls takes the turn of the screen's input handlers, `Turn<'_, Self>`**, typed by its actor as every turn is (ADR-0059). No handler declares what it sends, so each send a method makes, and the library's own, its ask of the window's input method (below) and the drop a release mails to another actor and its answer to one (see Drag and drop is one path), is checked at its call.

**What the markup compiles into**. The tree compares by value, so an event is a value, never a closure: each event of a screen's markup becomes a variant of one enum, holding the arguments the view copied, and the screen's `on` matches each variant to the method it names. A widget raises its event with the value it hands, as one of `Raised::{Event(E), Text(E, String), Flag(E, bool), Number(E, f32), Index(E, u32), Dropped(E, Payload)}`, `Index` a choice counted from zero, as tabs', and `Dropped` the payload a drag carried, as a drop's, a `drop_accepted`'s, and a `drop_outside`'s.

```rust
// what view! { Inventory, ui, … } in inventory.rs expands to
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InventoryEvent {
    Select(<Inventory as EventArg<HASH, 0>>::Type),          // ItemSlot { click => self.select(item.id) }: an ItemId
    Rename(<Inventory as EventArg<HASH, 0>>::Type),          // TextInput { change => self.rename(item.id) }
}

impl View for Inventory {
    type Event = InventoryEvent;

    fn view(&self) -> Tree { … }   // ItemSlot { click: InventoryEvent::Select(item.id).into(), … }, built from the item now

    fn on(&mut self, turn: &mut Turn<'_, Self>, raised: Raised<InventoryEvent>) -> Result<(), Fault> {
        match raised.event() {
            InventoryEvent::Select(item) => Method::call(Self::select, self, turn, (item,), raised),   // Raised::Event: select(turn, item)
            InventoryEvent::Rename(item) => Method::call(Self::rename, self, turn, (item,), raised),   // Raised::Text: rename(turn, item, text)
        }   // an event raised with another hand than its method takes goes to aethereal_ui::unmatched
    }
}

aethereal_ui::screen!(Inventory, ui);   // the handlers of `Prepare`, `Pointed`, `Keyed`, the library's answers, and its sleeps
```

```rust
// inventory.rs, beside the view!, by hand
impl Controls for Inventory {
    const HOTKEYS: &'static [&'static str] = &["KeyI", "Escape"];

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        match key.code.as_str() { "KeyI" | "Escape" => self.close(turn), _ => Ok(()) }
    }
}

// inventory.rs, the screen's actor
#[actor(with(aethereal_ui::screen), depends(Game))]   // the library's kinds and roots, then its own: Equip to Game
impl Inventory {
    fn begin(config: InventoryConfig) -> Result<Self, Fault> { … }
}
```

- **The whole of what `view!` emits is the enum, one `impl View`, and the call of `screen!`,** so nothing generated shares an impl with what is written by hand.
- **A screen's actor names the library with `#[actor(with(aethereal_ui::screen))]`** (ADR-0059). The module `aethereal_ui::screen` provides two macros: `handles!(collected…)`, which adds the kinds whose handlers `screen!` writes to those the screen's block collects, and `depends!(own…)`, which adds the roots the library reaches, `Renderer` and `Windows`, to the screen's own `depends`. The library keeps writing its handler impls through `screen!`, as `view!` calls it; they were never part of the author's block, which holds the screen's `begin` and any handler of its own.
- **Which `Raised` variant an event's method takes is chosen by what the method takes after its copied arguments, not by the widget**: nothing, `Raised::Event`; a `String`, `Raised::Text`; a `bool`, `Raised::Flag`; an `f32`, `Raised::Number`; a `u32`, `Raised::Index`. Only the widget's type knows what it hands, and `view!` cannot see into it, least of all into a composite, so `on` calls each method through `Method`, whose impl rustc picks by the method's signature, as a drop's `DropMethod` is read. Drops keep their own arm, which hands the payload to `dropped`.
- **An event a widget may raise is a `Raises<E>`, `Nothing` or `Event(E)`, and is written with `=>` like any event**: `TextInput { change => self.search(), submit => self.send() }`, and one left out with `..` raises nothing. Markup sets every event through `Into`, so a field the widget must raise, `E`, and one it may, `Raises<E>`, take the same markup; and since `Into` reaches more than one type, the element is named as raising the screen's event type through `Raising`, which each widget with events implements, `type Event = E`, and `widget!` writes for a composite.
- **The input handlers take in a turn of input, then call the screen's methods,** in the order the events were raised, then its `key` with each key left for it. After any method runs, the view is built again for the input that follows, so a second click before the next frame carries the arguments the view copies now, not those of the last `Prepare`. The next `Prepare` lays it out.
- **A widget's event type is the screen's,** `Button<InventoryEvent>`. A tree holds widgets of any type, so what a widget raises is held without its type and taken back as the screen's: only a tree built by hand can hold another screen's event, and that is logged.

### Styles are Rust items

```rust
// theme.rs
aethereal_ui::style! {
    pub text { font_size: 16, colour: rgb(232, 217, 160) }
    pub panel { background: rgb(28, 24, 20), padding: 8 }
    pub grid { gap: 4 }
    pub detail: panel { padding: 16 }
}
```

- **A style is a Rust item, made by `aethereal_ui::style!`, which emits one `pub fn name() -> Style` for each style**. It is a function, not a const, since Taffy's style holds `Vec`s for a grid's tracks.
- **A style may take parameters, which its properties read:** `pub btn(p: &Palette) { background: p.accent }` emits `pub fn btn(p: &Palette) -> Style`. A theme shared across crates hands its colours in this way rather than fixing them, so one set of styles serves every palette. A style is a free function, so it takes no `self`. A style that takes nothing is written and emitted as before.
- **A style may start from exactly one other style, named by path, and set properties over it:** `title: text { font_size: 24 }`, or, from a style that takes parameters, called with its arguments: `pub btn_active(p: &Palette): btn(p) { colour: p.ink }`. There are no class lists, no cascade, and no later sheet that wins, so a widget's look still has one source, and go-to-definition finds it.
- **A theme is a module of styles.** A screen's own look is its own styles, starting from the theme's, written beside its view.
- **An element names one style, `style: title`, or extends one for itself alone, `style: grid { columns: 6 }`, calling it with arguments when it takes them: `style: kit::btn(&self.palette)`, `style: kit::sheet(&palette) { width: 120 }`.** A misspelled style, or an argument of the wrong type, is a rustc error. Each argument is a literal, a reference, or a reference borrowed, written as it is and checked as any reference is, so in a composite a name that is not its param is refused at that name. A style called in a composite's root reads its params as the rest of its tree does. A composite marked `memo` is compared with the style it is called in, so a style whose arguments changed builds it again.
- **Styles compile into the screens that use them.** A style is a function the view calls, so nothing is stored or mailed at runtime. Editing a theme means rebuilding and publishing the screens that use it (ADR-0054).
- **A style sets layout as well as look:** `gap`, `padding`, `width`, `columns`, `overflow` (`Overflow::Visible` or `Overflow::Clip` to clip plain containers without a `Scroll` wrapper), and the rest of Taffy's flex and grid settings, as well as colours, uniform `border` and per-side `border_top`/`border_right`/`border_bottom`/`border_left` hairlines, fonts, sizes, and optional paint-only `hover_background` / `press_background`, `hover_border` / `press_border`, and `hover_colour` / `press_colour` overrides. Which way a flex container runs is not a style's: `Row` or `Column` decides it.
- **`style!` supports local `let` bindings and concise shorthands** before property declarations (`let p = chrome(theme);`, `fill` for `Length::Share(1.0)`, `px(expr)` / `share(expr)` for runtime or constant lengths, `xy(x, y)` for symmetric `padding`/`margin`/`gap`, `border(width, colour)` for uniform, per-side, or hover borders, and `overflow: Clip` / `Visible`), so parameterized style modules do not need to drop down to raw `Style { ..Style::default() }` struct literals.
- **Subtree hover is tracked by the screen, not by app-level string events.** `Draws::hovered` answers whether the pointer is over a widget or any descendant in its subtree (for a popup, its anchor subtree), matching CSS `:hover` without flickering when moving from a container onto a child button. Any widget whose `Style` sets `hover_background` or `press_background` paints that fill beneath its children (and skips stock `Button`/`Popup` translucent tinting), while `hover_border`/`press_border` and `hover_colour`/`press_colour` repaint borders and foregrounds (including passive `Text`/`Svg` children covered by an interactive `Button`).
- **A colour is written as a call, `rgb(232, 217, 160)`, or as a string, never as a bare `#hex`,** which does not tokenize reliably as Rust.

### Your own widgets: composites in markup, primitives in Rust

A composite is built from other widgets, and is written in markup, in `aethereal_ui::widget!`:

```rust
aethereal_ui::widget! {
    struct ItemSlot { item: Item }
    raises click;

    Button { style: slot, click => click,
        Stack {
            Image { src: item.icon }
            Text { style: count, show: item.stacks(), "{item.count}" }
        }
    }
}
```

- **A composite is a function of its params**. It has no state and no `self`, so its references are its params and its locals. It compiles to a Rust type, `ItemSlot`, with the params as fields.
- **A screen keeps a composite it marks `memo` while what it is built from stands.** `memo` is written alone among an element's settings, `Message { memo, message: message, click => self.open(message.id) }`, in a screen's `view!`. It expands to `Screen::memo`, which compares the composite kept at the element's key path with what this view would build: its type, by downcast; each field the markup writes that reads the screen or a local, by `PartialEq` against the value borrowed, before anything is cloned; each event, as the variant its arguments make; a text with holes; and its style. A literal, and a field left at its default with `..`, is the same at every build of one place in the markup, which the key path names, so it is not compared. Equal, the view writes a marker the screen fills with the last tree's subtree; otherwise the composite is built, and kept beside the tree for the next view.
  - **The macro checks where it may stand.** `memo` keeps a composite, made by `widget!`, which implements `Composite`; on a primitive, which draws from more than its fields, it is rustc's error. It is refused in a composite's own markup, which has no screen to keep it in, on an element with children, which read the screen, and on one with `drag`, `drop`, `drop_accepted`, or `drop_outside`, whose values read more than the composite's fields. A field's type must be `PartialEq`, or the comparison is rustc's error at the field.
  - **It is opt in.** A screen without `memo` builds and compares every node as before. A program marks the composites that repeat or stand still while the screen around them changes, as a transcript's messages or an inventory's slots do.
- **A composite declares the events it raises and passes them on:** `raises click;`, so the screen's `click => …` goes to the slot, and the slot passes it to its `Button` with `click => click`.
- **A composite that raises events is generic over the screen's event type, as `Button<E>` is**: `ItemSlot<E> { item: Item, click: E }`. The screen sets each of its `raises` to a variant of its own enum, and the composite passes it on unchanged, so what its widgets raise is the screen's own event.
- **Every element is built through one trait, `Element`, which `widget!` implements for the composite**: `view!` writes each element the same way, `Element::node(widget, segment, children)`, or `Element::styled` with the style its markup names. A primitive is its own node, by a blanket impl over `Widget`, and a composite builds its tree in place, its root styled where it is placed. So `view!` never needs to know which kind a type is, and the tree stays plain nodes.
- **A primitive draws or lays out something new, and is written in Rust.** It implements `Widget`, and the stock widgets are written the same way:

```rust
#[derive(Default, Plain)]
#[kind(name = "aether.ui.press")]
struct Press { hovered: bool, pressed: bool }

impl<E: Event> Widget for Button<E> {
    type State = Press;
    fn arrange(&self) -> Arrange { Arrange::Stack }
    fn draw(&self, state: &Press, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) { … }
    // Input, each with a default, so a widget that takes none says nothing of it:
    fn pointer(&self, state: &Press) -> Pointer { Pointer::Blocks(Cursor::Hand) }
    fn focusable(&self) -> bool { true }
    fn hears(&self) -> Hears { Hears::Keys(&["Enter", "NumpadEnter", "Space"]) }
    fn pointed(&self, state: &mut Press, pointing: Pointing, input: &mut Input<'_, '_>) { … input.raise(Raised::Event(self.click)) }
    fn key(&self, state: &mut Press, key: &Key, input: &mut Input<'_, '_>) -> Used { … }
    fn typed(&self, state: &mut Press, text: &str, input: &mut Input<'_, '_>) { … }
    fn composing(&self, state: &mut Press, text: &str, caret: u32, input: &mut Input<'_, '_>) { … }
}
```

- **Either kind is used by its type name.** The screen brings it into scope with an ordinary `use`, and the stock widgets come from a prelude. There is no registry: rustc resolves every element name. Rewriting a composite as a primitive changes no screen that uses it.
- **A screen's `view!` cannot read a `widget!`'s contents,** as one macro cannot read another's, so it writes a composite's element as it writes a primitive's, its settings as the fields of its type and its events with an arrow, and the composite's own expansion builds its tree.
- **Composites are shared as Rust code,** as styles are: a screen brings one in with `use`.

### Parts: state of their own, placed by a screen

A panel that keeps state of its own but needs no actor, a tag editor, a tab's contents, a confirmation, is a part: a plain struct its screen holds as a field, its markup written in `aethereal_ui::part!` beside it.

```rust
// tag_editor.rs
pub struct TagEditor { tags: Vec<Tag>, draft: String }

aethereal_ui::part! { TagEditor, (palette: Palette) -> TagOut,
    Column {
        Scroll { .., items: self.tags as tag key tag.id, Chip { memo, tag: tag, palette: palette, click => self.remove(tag.id) } }
        TextInput { text: self.draft, most_lines: 1, enter: Enter::Submits, change => |v| self.draft = v, submit => self.add(), blur: Raises::Nothing }
    }
}

#[aethereal_ui::events]
impl TagEditor {
    fn remove(&mut self, tag: TagId) -> TagOut { … }     // hands up its output
    fn add(&mut self) -> Option<TagOut> { … }            // or not
}

// entry_bar.rs
aethereal_ui::view! { EntryBar, ui,
    Row {
        self.tags: TagEditor { palette: self.palette, out => self.tagged(self.entry) }
        self.detail?: Detail { show: self.tab == BarTab::Detail }
    }
}
```

- **A part is its holder's field, placed by it: `self.tags: TagEditor { … }`.** The element names the field, then the part's type, as one macro cannot see the holder's struct to read the field's type, and the variant of the holder's event enum that wraps the part's events must name it: `Tags(<TagEditor as Part>::Event)`. An event is `Copy` and compared by value, so it cannot be held erased. `self.detail?: Detail { … }` places a part held in an `Option`, built while it is `Some`, its events dropped while it is `None`.
- **Its element's settings are its props, `{Part}Props`, which `part!` declares from `(palette: Palette, …)`,** and `show` and `..`; its one event is `out`, which takes what the part hands up, a method of the holder after the arguments it copies, or a closure. It holds no children, style, items, drag, drop, `memo`, or name: the part builds its own tree.
- **Its markup is a screen's,** `self` the part and its props names in scope: methods, inline closures, helpers, choices, `show`, `items`, `memo`, and other parts, to any depth. A child actor, a drag and a drop, which are a screen actor's mail, and a name, which a screen's code finds one node by while a part stands wherever its holder places it, are refused; so is a part in a composite, which has no `self`.
- **It compiles to `impl Part`:** `build`, which builds its tree at the segment its holder gives it, every path it asks the screen by, a windowed list's rows or a `memo`, after the path of the node it stands in, so two parts of one type in one screen never share a list or a kept composite, and every event wrapped by the function its holder hands, `|event| EntryBarEvent::Tags(event, entry)`, so its widgets raise the screen's event as any widget does; and `on`, which takes its own events.
- **A part's methods take no turn, so a part sends no mail:** what its holder should hear, it hands up. A method or closure of a part declared `-> Out` returns `()`, which hands up nothing, `Out`, or `Option<Out>` (`PartResult`); one of a part that hands up nothing returns `()`. The holder's `on` hands the part its event, `raised.with_event(inner)`, then calls `out` with what it handed up.

### Subviews: splitting one screen across modules

A large screen that wants to organize its markup across focused submodules without inventing dummy state structs, cloning props per frame, or losing `Turn` access and named nodes splits into subviews written in `aethereal_ui::subview!`:

```rust
// view/toolbar.rs
aethereal_ui::subview! { Toolbar for Editor, ui,
    Row {
        name: toolbar_root,
        Button { name: save_btn, click => self.save(), "Save" }
    }
}

// view/mod.rs
aethereal_ui::view! { Editor, ui,
    Column {
        subview toolbar::Toolbar { show: self.show_toolbar }
    }
}

self.ui.focus(&EditorNode::Toolbar(toolbar::ToolbarNode::SaveBtn).path());
```

- **A subview borrows `&Screen` directly:** `subview! { [pub] Name for Screen, field, Root { … } }` expands to a zero-sized marker `struct Name`, `{Name}Event`, `{Name}Node`, and `impl Subview<Screen> for Name`. Its `build` reads `&Screen` with zero prop cloning, and its `on` calls `Screen`'s methods directly with full `Turn<'_, Screen>` access (reusing `#[aethereal_ui::events]`).
- **A subview is mounted by path: `subview path::Name { show: … }`.** Its mount accepts only a boolean `show:` condition; everything else belongs on the subview's own root element. Subviews compose to arbitrary depth (a subview may mount other subviews, parts, child actors, and drags/drops).
- **Named nodes compose at compile time:** `{Name}Node` implements `SubviewNode::path_under(prefix)` and mounting `subview toolbar::Toolbar {}` adds `Toolbar(toolbar::ToolbarNode)` to the enclosing `{Screen}Node` (carrying any enclosing `items:` keys outermost first), prepending the exact mount prefix with zero runtime lookup.

### Widget state is kept by key

- **Game state belongs to the screen.** It is what the game means: the selected item, the open tab, the list of items. Widgets read it through params and change it through events.
- **Interaction state belongs to primitives:** hover, pressed, where a scroll stands, caret and selection, an open popup, a tooltip's delay. A primitive declares it as `type State`.
- **The screen keeps a table of widget state, keyed by each widget's place in the tree and the list keys on the way to it.** The library makes a state with `Default` the first time its key appears, keeps it across rebuilds, and drops it when the key is gone. No widget makes or frees its own state.
- **The table is part of the screen's state,** so hover, scroll, and focus survive a move onto new code (ADR-0054).
- **Input reaches a primitive by its entry.** The library maps each entry of the list it sent to the widget that listed it. `Pointed` goes to that widget's `pointed`, in its own coordinates, from its border box's top left, which updates its state and may raise an event, and the event calls the screen's method.
- **A widget the pointer reaches is listed with a hit over its box**: an `Entry::Hit` after its draws and before its children's, whose `Pointer` the widget declares, `Blocks(Hand)` for a button and `Blocks(Text)` for a text input, as its state stands, a slider's open hand turning closed as it drags. Its draws stay `Ignores`. A hit, not a draw, is reached, so a button with no background is still pressed, and one widget is one entry whatever it draws.
- **A widget whose style fills its box blocks the pointer there,** with the default cursor, so a panel is solid to the game beneath and a click on its empty space walks no character. A widget within one that blocks the pointer lists no hit of its own unless it says so, so a button's filled label does not take the press from the button. What counts is being within one that blocks, not one the pointer reaches: a tooltip's hit passes the pointer on, and the panel it holds stays solid.
- **The wheel is not a widget's**: it slides the innermost scroll at or around the widget the pointer reaches that can still move that way along its axis, and one at its end lets it pass outward, so a list in a panel scrolls before the panel does; when a turn carries only vertical delta (`delta_x == 0`) and no scroll moves along its own axis, it falls back to the innermost horizontal (`Axis::Row`) scroll along the same chain.
- **A press counts the presses before it in a row,** `Pointing::Down { at, button, presses }`: a press of the main button on the widget the last reached, within half a second of it and the drag threshold of where it was, counts one more, and any other counts 1, so a text selects a word on a double click and a line on a triple. The window tells a press with no count and no time, so the screen counts them by the time of the turn that takes each in, and keeps its last press beside its focus.
- **A click is a press and a release of the main button on the same widget:** the release's `over` (ADR-0055) names the hit it was over, so a press dragged off and released elsewhere clicks nothing. Moves and the release reach a widget wherever the pointer goes while its press is held, as the window's capture sends them, so a slider dragged past its end still sets its end.
- **Captured input goes to the widget the press reached, kept by the screen**: beside its focus, the screen keeps what each entry a press reached was until every button on it is up, so a move or release the capture sends through it reaches that widget though a widget before it began or stopped drawing and renumbered it, and reaches nothing once that widget's key has left the tree.

### Named nodes

```rust
aethereal_ui::view! { Console, ui,
    Column {
        Scroll { .., name: scrollback, items: self.rows() as row key row.number,
            Text { name: printed, "{row.text}" }
        }
        TextInput { name: prompt, text: self.line(), change => self.edit() }
    }
}

self.ui.focus(&ConsoleNode::Prompt.path());
self.ui.jump(&ConsoleNode::Scrollback.path(), Jump::End);
let row = self.ui.laid(&ConsoleNode::Printed(ItemKey::from(number)).path());
```

- **A screen's code reaches its own widgets by name, never by a path counted from the markup.** A screen that gives a widget focus, hands it a key, sends a scroll to its end, reads where the last layout put it, or reads its state, names the widget in its markup, `name: prompt`, and passes the path its name gives to `Screen::focus`, `press_key`, `jump`, `laid`, or `Table::state`. A path counted by hand, `Place(0), Place(1), Place(5)`, names whatever stands there after the markup is edited, silently; a name moves with its widget.
- **A name is a variant of the screen's node enum,** `{Screen}Node`, which `view!` writes beside its event enum when the markup names any node: `name: prompt` is `ConsoleNode::Prompt`, and its `path()` is the key path the view builds it at. The macro keeps each named node's path as it writes the node out, from the same places and keys it builds it with, so the two never differ. A name misspelled in the screen's code is a build error, as a misspelled reference in the markup is, and nothing is looked up at runtime: `path()` builds the path the macro wrote, as a hand-written one was built, at no cost per frame beyond it.
- **A name under a list's items is the node in each item, told apart by the item's key**: its variant holds the `ItemKey` of each item it stands within, outermost first, `ConsoleNode::Printed(ItemKey::from(number))`. A list that windows its items builds only some, so the path of an item not built is in no tree, and `laid` and `state` answer nothing there, as for any widget not shown.
- **A name is one node's.** Two nodes given one name, or two names that are one variant, as `meter_graph` and `meterGraph`, are refused by the macro at the second, so the screen's code never reaches one of two by chance.
- **A name is given in a screen's view, never within a composite.** A composite is built wherever a view places it, at as many paths as it is placed, so a node of its own has no one path; `widget!` refuses a name, and the view names the composite where it places it.

### Layout is Taffy

- **Layout is flexbox and CSS grid, computed by the Taffy crate.** There is no document flow, float, or inline layout.
- **Layout runs in the screen when the tree or something outside it changed, never every frame.** The rects it gives place the draws, and the pointer follows the draws.
  - **Layout runs only when what layout reads changed, and lays out again only what changed**. A widget's settings are read by layout, as how it arranges its children, the room it keeps, what it measures, and its lines are, or by its drawing alone, as a chart's columns sliding each frame in a box its style sizes are. `Widget::same_layout` says whether the widget built at its key the pass before lays out as this one does. It compares every setting unless the widget overrides it, so a widget that does not override it is never drawn in a box laid out for other settings, and one that does compares every setting layout reads. A tree whose nodes keep their styles, their children's keys, and their widgets' layouts is drawn in the last layout's boxes, at the same size, UI scale, and open popups. Otherwise Taffy runs over what the screen kept of each node from the layouts before, which follows the node by its key path as the tree is flattened: a node whose style, layout, or children changed lays out again with every node that holds it, and the rest answer from Taffy's cache. A leaf whose widget alone changed, as a figure's text does, is the exception: it keeps what its widget measured within each space Taffy offered it since its cache was last let go, and is measured again within each; when every answer is the same, what it kept holds and nothing that holds it lays out again, as its parent reads nothing else of it. A node's style is converted to Taffy's as Taffy first reads it, so a node within one that answers from its cache is not converted; Taffy's style holds a pointer, so it cannot be kept in a screen's state, which moves between threads. Every node kept is let go at another UI scale, and nothing laid out while a font's metrics had not come is kept.
  - **A text is measured once while it stands unchanged**. What a widget measures is kept by its key path, with the text's runs, font, and size, at each wrap it was asked at, and an unwrapped text's one measure answers every width. What layout measured is kept while the widget lays out as it did, and goes when it lays out otherwise or leaves the tree; what only its drawing or input measured, as a text input measures what its state holds, is kept while each pass measures it again. Every text kept is let go at another UI scale.
- **A text tells layout its size** through Taffy's measure step. It is measured with the font's metrics, asked of the renderer once for each font, and with the same layout code the renderer draws text with, so the measured size is the drawn size (see Consequences).
- **Sizes are logical pixels times a UI scale,** so one scale setting enlarges everything without touching markup.
- **A root screen learns the window's size from the window, and a child screen learns its size from its parent** (see Child actors). A size change is mail, and costs one rebuild.
- **A screen answers where its last layout put a widget.** `Screen::laid(path)` gives the widget at `path` its box, its content box, and its clip in the screen's pixels, with the UI scale it was laid out at, or nothing where the last layout placed nothing: before the first, for a widget not shown, and after the screen moved onto new code, until it lays out again. A view that sizes what it shows by a widget's box rather than the window's, as the dev overlay cuts its charts into as many columns as their boxes hold (ADR-0053), reads it there, never a copy of the library's own sizes or a font's metrics. A view is built before its tree is laid out, so what it reads is the box the tree before it was given: after a resize, the old box, for one `Prepare`.
- **Taffy is pinned to an exact version, without default features.** The library calls Taffy's algorithms over its own tree and does not use Taffy's tree type.

### Focus and keys

- **Each screen has at most one focused widget,** kept in its widget table. A focused key that disappears, or whose widget can no longer hold focus, clears focus as the tree is laid out.
- **Clicking a focusable primitive focuses it.** Clicking elsewhere in the screen, on anything it lists a hit for, clears focus, and so does Esc.
- **Clicking a widget that cannot hold focus, within one that can, focuses the one around it when its children are its own face** (`Widget::presses_within`, true for a `Button`), so an icon a program draws on a button focuses the button. The nearest widget around it that can hold focus decides, on its own surface, within the popup content it stands in: one whose children are content of their own, as a scroll's rows and a tab's panel are, does not take the click, and focus clears. A filled panel within a widget the pointer reaches lists no hit, so a click there reaches that widget itself.
- **The focus ring shows only where the person steered by keys,** as a browser's `:focus-visible`. The screen keeps how it was last steered (`Steering`, beside its modifiers, not in its table): a press of any pointer button steers it by the pointer, and any key but a modifier alone steers it by keys; it starts steered by keys, so focus a screen gives of its own accord before any input shows. A widget is drawn `Focused::Visible` while it has focus and the screen is steered by keys, and `Focused::Quiet` while it has focus and the screen is steered by the pointer: `Draws::focused` is true for both, as a text input's caret follows focus however it came, and `Draws::focus_visible` for the first alone, which the stock rings read. So a click on a button gives it focus with no ring left behind, Enter and Space still press it, and the first key after the click shows where focus stands; a modifier held for a screen's own mode, as Alt for an inspector, shows nothing. A change of steering while a widget has focus lays the screen out at the next `Prepare`. Every widget that takes focus shows it: `widgets::ring` draws the stock ring for a program's own widgets and a design system's, and `assert_focus_shown` tabs through a screen in a test and fails at the first stop that draws the same with focus as without.
- **Tab and Shift-Tab move focus through focusable widgets in markup order,** which is the tree's order, round from the last to the first. There is no tab index; reorder the markup to change the order. Each scroll around the widget Tab reaches slides as little as it can to show it.
- **A key goes first to the focused widget, then to each widget it is within that hears the key, innermost first, then to the focus keys, Tab and Esc, and a key none uses goes to the screen's `fn key(&mut self, turn, key: Key)`** (so a scroll hears Page Up and Page Down around a focused row; the screen declares their keys beside the focused widget's). Hotkeys are an ordinary `match` there, and the screen declares the set they use beside the method, as `Controls::HOTKEYS` in the same impl. A `Key` carries its `code`, its `key`, whether it repeats, and the modifiers held, so a chord is read there too.
- **Declarative shortcut registries (`Shortcut`, `ShortcutModifiers`, `ShortcutStyle`, `ShortcutMap<A>`) keep bindings, display hints, and declared hotkeys in one place.** A `Shortcut` is a compact `Copy + Plain` W3C key chord where `primary` matches Command on macOS and Control on Linux/Windows, formats to platform-native hints (`Shortcut::label(ShortcutStyle::Mac)` → `⌘⇧Z`, `ShortcutStyle::Standard` → `Ctrl+Shift+Z`), and registers into `ShortcutMap<A>` for duplicate/overlapping chord conflict detection (`conflicts`), single-line dispatch inside `Controls::key` (`resolve` / `resolve_once`), and derived hotkey code lists (`hotkey_codes`).
- **The library writes the screen's `Entry::Keys`.** While a `TextInput` is focused, it declares every key, blocking. Otherwise it declares the screen's hotkey set, and, while a widget has focus, Tab, Esc, and the keys that widget hears, blocking. So a shown screen whose widgets have no focus takes only its hotkeys, and a HUD with buttons never takes the game's Tab or Esc; a screen that wants Tab to bring focus to its first widget lists Tab among its hotkeys.
- **A screen can take every key while it is in a state that needs it, whatever has its focus**. `Controls::takes_every_key(&self) -> bool`, `false` unless the screen says otherwise, is asked at each `Prepare`; while it answers `true`, the library declares every key, blocking, as it does for a focused `TextInput`, and a change of its answer lays the screen out though its tree is the same. Each key then goes to the focus, if any, then to the screen's `key`. A console says so while it is open, so a press on its panel that moves focus off its line lets no key through to the game.
- **`Controls::FIRST` lists keys the screen's `key` takes before its focused widget hears them**. The order for one of them is the screen's `key` alone; every other key keeps the order above, the focus, the widgets around it, the focus keys, then the screen. So a console's backtick closes it though its focused line would type it, and its Tab completes and its Escape closes rather than moving or clearing focus. Listing a key there declares nothing: it reaches the screen as its list declares it.
- **Typed text follows its key**. The text a key types (ADR-0051) goes where its key went: to the focused widget, or nowhere when the screen's own `key` took the key, so the backtick that opens a console and focuses its line is not typed into the line.
- **A screen moves its focus and hands keys on of its own accord**, each to a widget its markup names (see Named nodes). `Screen::focus(path)` gives focus to the widget at `path` when it can hold it, as a press on it would, as a console gives its line focus as it opens. A widget the tree the screen last built does not hold yet, as a line its methods just revealed, gets focus once the view builds the tree again, by the rebuild after its methods or at the next `Prepare`, if it stands there then; the screen waits for that one build alone (`PendingFocus`), so a focus asked for a widget never built takes nothing later. `Screen::clear_focus()` clears its focus and any it waits to give, and answers what that raised, as `press_key` does. `Screen::press_key(path, key)` hands a key to the widget at `path` as though it had focus, and answers what it raised for the screen's handler to take in, as a console hands Page Up to its scrollback while its line has focus. A screen sends a scroll to its end with `Screen::jump(path, Jump::End)`, as a console does its scrollback when a line is entered, never with a key it makes up.
- **The modifiers are watched, not taken**. A key event carries no modifiers (ADR-0024), so beside a set short of every key the library declares Shift, Control, Alt, and Meta in a second entry that does not block, and keeps which are down. Shift-Tab and a text input's Shift-arrow read them, and the game still hears Shift.
- **A focused text input uses every key that types text,** a key whose meaning is one character with neither Control nor Meta held, as its text comes after it (ADR-0051); so a letter typed into it never reaches the screen's hotkeys, and a key it passes, F2 or Tab, still does.
- **The library allows the window's input method while a widget that types has focus, and stops it after** (ADR-0051: `AllowIme`), each asked only as it changes, from the turn of input that moved focus, or from the `Prepare` that found the focused key gone or gave focus the screen waited to give. So the screen's input handlers send that ask besides the screen's own.
- **A widget is told when it loses focus while it stands in the tree** (`Widget::blurred`): to a click elsewhere, Tab, Esc, `Screen::clear_focus`, or an `Unfocus` from the screen that places it (see Child actors). A `TextInput` raises its `blur` then, a `Raises<E>`, so a screen can save a field as it is left. A widget that leaves the tree, or is hidden in a shut popup, is told nothing: the screen's own view removed it, and it has no place left to hear in. A `TextInput` in markup writes every field, as it has no `Default`, so one that raises nothing on blur writes `blur: Raises::Nothing`.
- **A widget that holds focus may stand outside Tab's round**: `Widget::tabbable`, the same as `focusable` unless the widget says otherwise. A text read rather than filled in, `Selectable`, takes focus on a press so its copy reaches it, and Tab passes it, so tabbing through a transcript does not visit every message.
- **Moving focus by direction, for a gamepad or arrow keys, is left out** until something needs it.

### Copy and paste

- **A widget asks the clipboard through its input:** `Input::copy(text)`, `Input::cut(text)`, and `Input::paste()`. The screen's handler runs the window capability's jobs for each (ADR-0024: The clipboard), keeping the widget's key path as the job's context, so `handles!` lists their answers, `Answer<Pasted, Pasting>` and `Answer<Copied, Copying>`, and `screen!` writes their handlers. A job is mail to no actor, so it reaches no root.
- **A paste types what the clipboard holds at the caret as it stands when the read is answered,** a later turn, through the widget's `typed`: a text edited in between is pasted into as it stands, its `\r\n` and `\r` written `\n` and its other control characters but a tab left out, as typed text holds none. It reaches the widget only while it still has the screen's focus.
- **A cut deletes its selection only once the clipboard holds it,** by typing nothing over the widget's selection then, while it still has the focus, so a write the host refuses loses no text. A copy changes nothing.
- **A refusal, or a host with no clipboard, is logged and changes nothing.** A clipboard that holds no text pastes nothing.
- **A `TextInput` copies, cuts, and pastes with Control or Command and C, X, and V.**
- **`Selectable` is a text its reader selects and copies,** as a transcript's messages and a console's rows are: `Selectable { runs }`, runs in colours of their own, it measures and draws as a `Rich` of its runs that wraps, in the same box. What it selects and copies is its runs' text joined, as their colours are only how it is drawn, so a row of several colours copies as plain text; a text of one colour is one run. A press on it takes the focus, so its keys reach it, and Tab passes it. It is a widget of its own, not a setting of `Text` or of `Rich`, as markup writes every field of an element it does not leave to `..`, so a setting added to `Text` would be a build error in every `Text { "…" }`; and a press on a `Rich` that selected would both follow a link and select.
- **The selection is the screen's, not a widget's, and runs across the texts of one scroll.** It is kept in the screen's table beside its focus (`Selection::{Nothing, Made}`), so it outlives the rows of a windowed scroll that are not built and moves onto new code with the screen: its `scope`, the widget it runs within; its `anchor` and its `caret`, each a `Mark`, the key path of a text and a byte offset into the text it reads, or the `Start` or the `End` of what the scope holds; and whether the press that makes it is held. A widget's state is dropped as its row leaves the window, so a selection held by the texts themselves could not span the rows a window does not build.
  - **A text's scope is the innermost scroll around it that selects it, or a `Selectable` in no scroll itself.** A widget says how it is read, `Widget::reads`: `Reads::Selectable`, selected wherever it stands, as a `Selectable` is; `Reads::Shown`, selected only within a scroll that selects every text, as a `Text` and a `Rich` are; or nothing. A scroll says what it selects, `Scroll { selects }`: `Selects::Selectables`, the default, as a console's scrollback; or `Selects::Texts`, every text, as a transcript of replies built from markdown, whose paragraphs, code, lists, tables, and headings are each a `Rich`. A selection runs within one scope, so a drag never selects across two scrolls.
  - **A press of the main button starts one**: on a `Selectable`; or on a panel, a hit that blocks the pointer with the default cursor, as a scroll's own hit or a row's filled box is, over a text that reads within its scope. The anchor and the caret go to the boundary under the pointer (`Widget::boundary`), or around the word on a double click and the line between breaks on a triple. A press on a panel gives the focus to the scope, so its keys reach it. A press on a link, which a `Rich` blocks with the hand, follows the link and selects nothing, and a press on a button or a text input is theirs. A press that starts no selection clears it, but for one on the scope's bar, outside its content box.
  - **A drag moves the caret** to the boundary nearest the pointer in the text of the scope under it, the pointer held within the scope's view, or, between texts, in the last text that starts above it. While the pointer is held past the view's edge along the scroll's axis, each `Prepare` slides the scroll on by as far as it is past, and the caret follows what slides under it, so a drag reaches what the view does not show.
  - **Each text is told at draw time what part of it is selected,** `Draws::selected`, read from tree order between the anchor and the caret: the anchor's text from its offset, every text of the scope between whole, the caret's text to its offset. It draws that part beneath its text in the colour of its scope's style, at `SELECTION_STRENGTH`, faint, as its runs carry their own colours; so a screen chooses that colour to be seen on what its texts lie on. The part a node is drawn with is what its listing reads, so a selection that moves draws again only the texts whose part changed. It shows whether or not a text in it has the focus.
  - **A windowed list builds the rows the selection's two ends stand in, wherever they stand,** as it builds its focused row, so tree order places them, and a selection whose end's row leaves the list clears. Rows between the two that the window does not build are not drawn, as they do not show.
  - **Control or Command with C copies** the selection, through the clipboard jobs, when it holds some text: the screen's view is built again in the same turn with every row of the scope between the two ends (`Screen::building_selection`, which `rows` reads), and each text's part, its plain text, is joined to the next by a newline, in tree order (`Screen::copy_selection`). So a row a window does not build is copied as the view builds it, from the screen's own data, and no row's text is kept beside it. Markdown is copied as the text it is drawn as, not its source. **Control or Command with A selects all** the scroll at or around the focus holds, from its `Start` to its `End`, so what is added to it after is copied too. Both are heard by a `Selectable` with the focus, and by a scroll while it or a widget within it has the focus (`Input::select_all`, `Input::copy_selection`).
  - **`Selection::selects`, `Screen::selects`,** says a selection stands with some text in it or is being dragged out, for a screen that moves its focus of its own accord, to leave it there.

### Popups draw in one top layer per screen

- **A `Popup` sends its children to the screen's top layer.** The top layer draws after the rest of the screen, is not cut by any ancestor widget, and draws its popups in markup order.
- **A popup is placed against the widget that holds it** (`Side::Below`, `Above`, `Right`, `Left`), flipping or shifting to stay inside its screen, or centered directly against the viewport (`Side::Center`, clamped to viewport bounds, including when mounted as a childless sibling without anchor bounds) for modal dialogs and lightboxes.
- **`modal: true` puts an `Entry::Hit` that blocks the pointer behind the popup,** so the rest of the screen hears no clicks, clears stale focus held by widgets behind the modal, traps `Tab` focus inside the modal, and optionally draws a full-viewport `scrim: Option<Colour>` behind the modal content. Controlled modal popups notify their screen on `Escape` or outside-scrim dismissal via `Widget::dismissed`, and may declare open-modal shortcut keys via `Widget::modal_hears` (delivered after focused/typing widgets and `focus_key` so typing inside a modal and `Escape` dismissal are never preempted).
- **A `Tooltip` is a popup that opens itself** when its anchor has been hovered for a delay. The delay is the tooltip's own state, and the library waits for it with a `Sleep` job.
- **The top layer stays in its screen's place in the draw order.** A screen drawn later can still cover it. A popup that must be above every screen waits for a need.

```rust
Popup { .., side: Side::Below, inside: Inside::Closes,
    Row { style: field, Text { "{self.sort_name()}" } }   // its anchor: what it opens from
    Column { style: menu, /* … */ }                      // its content, in the top layer while it is open
}

Tooltip { ..,
    ItemSlot { item: item }                              // its anchor
    Text { style: tip, "{item.name}" }                   // its content, once the pointer has rested
}
```

- **A popup's first child is its anchor, and the rest is its content.** The anchor, the child at the first place in the markup, is laid out in the popup's box as a `Stack`'s child is, and the popup is the widget that holds it: what its content is placed against. The content is laid out and drawn only while the popup is open, each piece as a root of its own, as wide and tall as it asks within the screen, out of the flow of every box around it. Content of more than one widget lies at one place, as a `Stack`'s children do, so content is one container.
- **The content is placed on the popup's `side`: `Side::Below`, the default, `Side::Above`, `Side::Right`, or `Side::Left`.** Below or above, it starts at the anchor's left edge; right or left, at its top edge. Where it does not fit on its side and the other side has more room, it flips; then it shifts as little as it can to stay within the screen, and one longer than the screen starts at its start. It is placed where the anchor stands once every scroll around the anchor has slid it, so it moves with the scroll, and it is cut by nothing but the screen.
- **Each open popup's content is a layer of its own,** listed after everything else of its screen in markup order, so a popup within another's content draws over it. A popup's content is a surface of its own: the wheel, the keys the widgets around the focus hear, and the scrolls Tab slides to show the focus stop at it, so a popup's content never slides the scroll its anchor stands in.
- **Whether a popup is open is its own state, and `Popup::trigger` picks how it opens (`Trigger::Primary`, `Trigger::Secondary`, or `Trigger::Hover`).** For `Trigger::Primary` (the default), its tint, focus ring, and hit are listed over its anchor's, so a primary click on its anchor opens it and a second shuts it, as Enter and Space do while it has focus. For `Trigger::Secondary` (`Popup::context_menu()`), its hit passes through behind its anchor so normal primary clicks on anchor buttons stay unobstructed, while a secondary (right) click anywhere on its anchor opens it anchored directly at the cursor coordinate in physical screen pixels. For `Trigger::Hover` (`Popup::submenu()`), its hit likewise leaves the anchor unobstructed for primary clicks while hovering either the anchor or its live submenu content keeps the submenu open (e.g. a `Side::Right` effort popout inside a model dropdown). A screen may read `Screen::popup_open(path)` to style its anchor while open, or call `Screen::shut_popups()` when a mode change needs to close all open popups.
- **Its screen shuts it** when a press it hears lands outside it, on anything it lists a hit for, as a press clears focus; when Escape is pressed and it is the topmost open popup, focus within its content going back to it, which the screen declares Escape for while a popup is open; when its anchor goes from the tree, after which it stays shut; and, with `inside: Inside::Closes`, when a click within its content raises an event, after the event is raised. A click that raises nothing, on a nested popup's anchor or on empty space, leaves it open. A press on the game beneath, which the screen does not hear, leaves it open: a popup that must shut on any click is modal.
- **A modal popup's backdrop is a hit over the whole screen, blocking the pointer with the default cursor,** listed in its layer before its content: a press on it shuts the popup and every popup within it. While a modal popup is open, the screen declares Tab and Escape, and Tab moves only through the focusable widgets of the topmost modal popup's content. Controlled modal overlays rendered outside `Popup::modal()` get the same ring via `Screen::trap_focus_within(scope)` (released by `Screen::clear_focus_trap()`): while the trapped `scope` node is mounted and reachable, Tab and Escape are declared modally and Tab moves strictly within `scope`'s focusable descendants.
- **A tooltip is placed as a popup is,** below by default, and opens once the pointer has rested on its anchor for its `delay`, half a second unless it says otherwise. It shuts as the pointer leaves its anchor, and a press while the pointer is on it shuts it until the pointer leaves and comes back.
- **A tooltip never takes focus and never blocks the pointer.** Its own hit, under its anchor's, passes the pointer on with the default cursor, so an anchor that lists no hit of its own is still known to be under the pointer, and a press through it leaves focus where it was. Its content lists no hit, and Tab passes it.
- **A tooltip's wait is a `Sleep` job, matched to its hover by number.** The library keeps the hits the pointer has come onto and not left. At each `Prepare` after one changed, a tooltip whose anchor, or a hit within it, the pointer has come onto takes the next number of its screen's hovers, which never repeats, keeps it in its state as the hover it waits for, and the library runs `Sleep` until the step's time plus its delay, with the tooltip's path and that number as its context. A tooltip the pointer has left goes back to waiting for nothing. When a sleep ends, the tooltip at its path opens only if it still waits for that number, so a hover that ended before its sleep, and a stale sleep ending during a later hover, open nothing. A stale sleep is not cancelled: its id cannot be kept in a widget's plain state, and a sleep costs its host one timer. The hovers are looked at in `Prepare` rather than on each pointer event, so the pointer passing from one hit to another within an anchor, which the window tells as a leave and a come, does not start the wait again.
- **The sleep costs a screen nothing but its answer.** A job is mail to no actor (ADR-0018), and `Orders::send` runs it from the turn that decided it, a `Prepare`. It builds only for an actor that handles its answer, `Answer<Slept, Tipping>`, which `handles!` adds and `screen!` writes the handler of.
- **A popup is known to the library by how it arranges its children, as a scroll is.** A primitive that arranges them as `Arrange::Popup(layer)` claims a layer of its screen, its `Layer` naming the side its content is placed on and what opens it, and the library opens and shuts it as its screen's input says through `Widget`'s methods alone, as it slides a scroll for the wheel. One opened by its own input, `Opens::Pressed { modal, inside }` as `Popup` is, says whether it is open (`open`) and is shut by the library (`shut`). One opened by the pointer resting on its anchor, `Opens::Rested { delay }` as `Tooltip` is, keeps a `Tip` in its state, which the library reads (`tip`) and keeps (`tip_to`) as the pointer comes onto its anchor, rests, leaves, and presses, the hover number in `Tip::Waiting` its screen's to compare. Each method has a default, so a widget that claims no layer says nothing of them, and a program's own primitive claims a layer as the stock ones do.

### Child actors

A panel with a life of its own is a child actor:

- its own data source, such as a minimap following the world or chat following the network;
- its own rate of change;
- able to fail or be published on its own;
- reused across screens.

Everything else is widgets in one actor. An actor per widget would cost a mailbox, a turn, and a copy of its data for every row, and would spread one click across several turns.

```rust
child { actor: self.minimap, area: CallArea::Inherit, style: minimap_slot }
```

- **`child` is a keyword, not a widget type.** It takes a slot in the layout like any widget, sized by its style.
- **The screen spawns and holds its children in Rust.** Markup only places them: `show` hides a child and never stops it.
- **The library calls the child where its slot is,** with `Area::inherit(slot)` or `Area::absolute(slot)`. `area` says which: `CallArea::Inherit` for a child that moves with the screen, and `CallArea::Absolute` for one that needs to know where it is in the window (ADR-0055).
- **The library mails each child its size when it changes.** A child that is a screen lays out to that size. Moving a child sends nothing; only resizing does.
- **The pointer reaches the child directly,** since it drew what is under the pointer. The child talks to its parent by mail, handled by the parent's ordinary handlers, not by markup events.

```rust
// minimap_hud.rs, by hand, in `begin`: the screen spawns its child and keeps what places it, a field `minimap: Called`
let spawned = turn.spawn::<Minimap>(&(), config)?;
let minimap = Called::new(child::<Minimap>(()), spawned);

// what view! writes for child { actor: self.minimap, area: CallArea::Inherit, style: minimap_slot }
Node::call(Segment::Place(2), self.minimap.clone(), CallArea::Inherit, minimap_slot())
```

- **A child a screen places is a `Called`:** where the renderer finds it beneath the screen, a call's `Callee`, and the reference its size and its loss of focus are mailed through, a `ProtocolRef<Tells>`, `Tells` the protocol `(Resize, Unfocus)`. `Called::new(child::<C>(key), reference)` builds only for a type that may stand beneath the screen's and takes both, from the reference its spawn answered. It is a value compared by value, so the view copies it into its slot at each build, and a tree whose children stand as they stood is still skipped.
- **The slot is a leaf that draws nothing of its own,** sized by its style alone. Its style's background and border draw beneath the child, and it is reached by the pointer only where its style fills its box, as a panel is. The library lists the call after the slot's own draws and hit, at the slot's place in the tree's order, placed at the slot's content box, so a slot's border and padding frame its child, and cut to that box within what the slot is cut to. So a child in a scroll slides with it and is cut to it, and one in a popup's content is called in that popup's layer of the top layer while the popup is open. A slot hidden, by `show` or a shut popup, is not called, and nothing is sent to its child.
- **`area: CallArea::Inherit` is `Area::Inherit` at the content box's corner,** in the screen's coordinates. **`area: CallArea::Absolute` is `Area::Absolute`,** the slot's box taken to be in the window's pixels, which holds for a screen that is a root or is itself called in the window's pixels. An absolute child is told its size and never where its slot is, so it is for a child that draws where it is by the window's pixels, as a scene does; a child that is a screen lays out from its own corner, and is called `CallArea::Inherit`.
- **The size is `Resize { viewport }`,** a plain kind, as it carries no reference: the slot's content box's size in pixels, in the screen's frame and at its UI scale. The `Prepare` that lays a slot out mails it when it is not what that child was told by the layout before, so a move sends nothing, and a resize, or a change of the screen's frame or scale, sends one, once. A child shown again after it was left out is told again, as it may have missed a change while it was hidden.
- **A child that is a screen lays out to it, as a root screen lays out to its window's size:** `handles!` lists `Resize`, and `screen!` writes its handler, which hands the viewport to `Screen::resize`, so the screen lays out at its next `Prepare`. `handles!` lists `Unfocus` too, and `screen!` writes its handler, which calls `Screen::clear_focus` and calls the screen's methods with the `blur` that raised. Every screen takes both, so a screen can be placed by another as it is; a root is never sent either. A child that is not a screen handles `Resize` and `Unfocus` itself.
- **What it costs:** every screen handles two kinds more, `Resize` and `Unfocus`, which it sends on to a child of any type through the reference its `Called` holds, as a send through `Tells`; a child of a new type adds nothing. Each press of the main button in a screen mails each child shown and not pressed one `Unfocus`, which a child without focus takes as nothing.
- **Each screen keeps its own focus, and Tab does not cross into a child or out of one.** Tab and Shift-Tab move through the screen's own tree, which holds the slot and not the child's widgets, and the slot cannot hold focus. A press into the child leaves its parent as a press elsewhere in the parent does: the library lists a hit over each shown child, after its call and over what the child is cut to, whose pointer is `Presses` (ADR-0055), so it hears the press alone, passes it on to the child, declares no cursor, and takes no hover, move, wheel, release, or capture. On that press the parent's focus clears, stopping its input method, and each open popup it lands outside of shuts; nothing of the parent's own is raised but the `blur` of the input that lost focus, and the child's own focus is the child's. A press of the main button that lands in the parent outside a child, in the parent itself or in another child, mails that child an `Unfocus`, so a parent and its children, and two children, do not hold focus at once after a click: one caret blinks, in the screen the click chose. The children told are those the list last sent calls. A child in a popup's content has its hit in the top layer with its call, and a hidden child lists none. Keys reach declarations top-down, and a screen lists its keys before its widgets, so a child, called after its parent declared its keys, hears a key first: while both hold focus, as they may when a screen gives focus of its own accord, the child's focused widget takes the keys it hears, and the parent's, a focused text input among them, the keys the child passes.

### Drag and drop is one path

```rust
ItemSlot { item: item, drag: item.id, drop => self.place(item.slot), drop_accepted => self.release(), drop_outside => self.discard() }
```

```rust
fn place(&mut self, turn: &mut Turn<'_, Self>, to: SlotId, dragged: ItemId) -> Result<(), Fault> { … }
fn release(&mut self, turn: &mut Turn<'_, Self>, dragged: ItemId) -> Result<(), Fault> { … }
fn discard(&mut self, turn: &mut Turn<'_, Self>, dragged: ItemId) -> Result<(), Fault> { … }
```

1. **A press on a widget with `drag`, then a move of a few pixels, starts a drag.** The payload is copied when the view is built, as an event's arguments are. The held button keeps every move at the source.
2. **The dragged item is the pointer.** The source declares the item's image as the cursor of the entry the press reached, once its drag begins (ADR-0055), and the window shows the press's cursor wherever the pointer goes while the button is held, so it is always on top and never lags.
3. **On release, the window reports what is under the pointer:** the topmost actor, the entry of its list, and the position in that entry's coordinates.
4. **If that is the source's own actor,** the library finds the widget at the position and calls its `drop` method, with the payload appended as the last argument.
5. **If it is another actor,** the source casts it to the protocol that accepts the payload's kind and mails it the drop: the payload, the entry, and the position. That actor's library finds the widget and calls its `drop` method the same way.
6. **If a target took the payload,** in either actor, the source raises `drop_accepted`, with the payload appended, so it lets go of what moved.
7. **If nothing under the pointer accepts the payload,** the source raises `drop_outside`. Dropping an item on the ground is the game's decision, made in that method.
8. **If the window loses the keyboard with the button held,** the drag ends and the source raises nothing, so the item stays where it was: nobody let go of it (ADR-0055: `Over::Lost`).

- **rustc checks that the payload's type is the `drop` method's last parameter.**
- **A target in another actor does not light up while a drag passes over it,** because it hears nothing until the drop. Targets in the source's own screen can.

**What the markup compiles into.** `drag` and `drop` belong to the element's node, as `items` does, so any widget, a composite's root among them, can be dragged or dropped on; they compare by value with the rest of the tree.

```rust
// ItemSlot { item: item, drag: item.id, drop => self.place(item.slot), drop_accepted => self.release(), drop_outside => self.discard() }
Element::styled(ItemSlot { item: item.clone() }, Segment::Item(ItemKey::from(item.id)), slot_style(), vec![])
    .with_drag(DragSource::new(item.id).accepted(InventoryEvent::Release).outside(InventoryEvent::Discard))
    .with_drop(DropTarget::new(InventoryEvent::Place(item.slot), Self::place))

// in `on`: the payload comes after the arguments the view copied, read as the kind the method takes
Raised::Dropped(InventoryEvent::Place(slot), payload) => aethereal_ui::dropped(turn, &payload, |turn, item| self.place(turn, slot, item)),
Raised::Dropped(InventoryEvent::Release, payload) => aethereal_ui::dropped(turn, &payload, |turn, item| self.release(turn, item)),
Raised::Dropped(InventoryEvent::Discard, payload) => aethereal_ui::dropped(turn, &payload, |turn, item| self.discard(turn, item)),
```

- **A payload is a kind, `Copy` and compared by value,** an id as an event's arguments are, and is held erased: its kind's id and its bytes (`Payload`). It crosses actors, so it is a kind, and it is erased so that one kind of mail carries every program's payloads, one handler takes them, and one send place mails them. A drop kind generic over its payload would be a kind for each payload, which every screen would have to list as a handler and a send place, and the library cannot know them.
- **A target takes the kind its method takes last.** `DropTarget::new(event, Self::place)` names the method its drop calls, and the kind is that method's last parameter's, read by the compiler from its signature (`DropMethod`); nothing calls it there. So the check is rustc's: the macro writes the method's path, and a payload of any other kind is refused at runtime, by its kind's id.
- **The payload is copied from the tree the press reached,** and kept with the drag: a view rebuilt during the drag, its list changed under it, still drops what was pressed.
- **A drag begins past `DRAG_THRESHOLD`, 4 logical pixels** at the screen's UI scale, from where the main button went down on the source, measured on the moves its capture sends through the source's own hit. A press released within it is still a click; one dragged past it is no click, wherever it is released, its release taken as the drop.
- **The drag's cursor is the source's image, or a closed hand.** `DragSource::image` gives a `CursorImage` the program made, fixed when the view builds the source; without one it is `Cursor::Grabbing`. From the first `Prepare` after the drag begins until its release, the hit the press reached declares that cursor in place of its own (ADR-0055), so the window shows it wherever the pointer goes while the button is held, and the source's own cursor before and after.
- **A widget that drags or takes drops is reached by the pointer, though it says nothing of it:** a source that says nothing is listed with a hit that blocks with an open hand, so a press reaches it, and a target with a hit that passes the pointer on with the default cursor, so a release is over it and what is beneath still hears the pointer. A widget that says how the pointer reaches it keeps what it says.
- **A drop on the source's own screen lands on the innermost target that takes its kind,** at or around the widget whose hit the release was over, on that widget's surface as the wheel's scroll is found, so a panel that takes items takes one dropped on a button inside it. The source raises its `drop_accepted` with the payload, then the target its `drop`: the source lets go of what moved before the target takes it in, so an item dropped back on the list it came from moves there rather than being taken in and then let go of with its copy.
- **A drop on another actor is mail, `Dropped`, to the protocol `Drops = (Dropped,)`.** The source casts the actor its release was over to `Drops`, and mails it the payload, as its kind's id and its bytes as a blob (ADR-0042, as bytes between actors are), the entry, the release's place in that entry's coordinates, and the source's key path. An erased reference casts only to a tuple of kinds, never to a named protocol, and only a named protocol can be asked (ADR-0016, ADR-0022), so the drop is a tell, not an ask. A screen's library takes it in as its own drop: the innermost target around the entry's widget that takes the kind raises its `drop`. An actor that is not a screen handles `Dropped` itself.
- **The target replies once, either way, with one kind: `DropAnswered { payload, source, outcome }`,** the payload and the source's path handed back and `outcome` a `DropOutcome`, `Accepted` where a target at the entry takes the payload and `Refused` where none does. The source's one handler matches the outcome: `Accepted` raises its `drop_accepted` with the payload, as the view then builds it, and `Refused` its `drop_outside`. A screen's library writes the answer; an actor that is not a screen replies `dropped.answer(DropOutcome::Accepted)` or `dropped.answer(DropOutcome::Refused)`. So a source learns a drop on another actor was taken as it learns one on its own screen was, and an item that moved leaves it, by its own markup, with no mail of the program's own. A source with no `drop_accepted` ignores the reply. A cast that fails, the actor taking no drops, raises `drop_outside` at once.
- **A target in the source's screen lights up:** while a drag is under way, the target it would land on, found as the drop finds it from the topmost hit the pointer reaches, is drawn with `Draws::drop_over` true, as `Draws::focused` tells focus; the stock widgets show their focus ring then. The pointer coming onto or leaving a hit during a drag lays the screen out at the next `Prepare`.
- **What it costs.** A screen handles two kinds more, `Dropped` and `DropAnswered`, whose handlers call its methods. A drop on another actor costs a blob for its payload, which the answer hands back unchanged, and every drop on another actor is answered, a mail more than a drop taken in silence.

### Stock widgets

| Kind | Widgets |
|---|---|
| Layout | `Row`, `Column`, `Grid`, `Stack` (children layered on one spot) |
| Content | `Text`, `Rich` (runs in colours of their own, wrapped or unbroken, some of them links), `Image` (a texture or a region of one, with nine-slice), `Picture` (decoded pixels the screen makes a texture of), `Bar` (a filled fraction) |
| Interaction | `Button`, `Scroll` (clips; builds only visible rows when given `items`), `TextInput` (`change`, `submit`, `blur`), `Selectable` (runs read, selected, and copied), `Toggle`, `Slider`, `ScrubField` (`change`, `commit`, drag-scrub & click-to-type), `Tabs`, `Popup`, `Tooltip` |

**Text of several colours is `Rich`**: a text in one colour, its style's, is `Text`, and every text whose runs carry colours of their own is a `Rich` of them, read only, or a `Selectable`, read and copied, which draws as one; no program writes a third. A `Rich` with no links raises nothing, so its event type is the unit and its `Default` is that one, `Rich<()>`: markup writes `Rich { .., runs: self.figures(), flow: Flow::Unbroken }`, its links and their event left out, and rustc settles the type from the one `Default` there is. One with links is written whole, its event the screen's, as `Markdown` builds it.

**`Scroll` and `Tabs`**:

- **A primitive that scrolls arranges its children as `Arrange::Scroll(axis)`,** and one that builds only the items of a list that can show declares `Widget::WINDOWS` and takes its window in `Widget::window`: one after another along the axis, never shrunk to fit, cut to its content box, and slid to where it stands. Where it stands is its state; it says where (`stand`), keeps where the library settles it (`stand_at`), and says where it keeps to (`keeps`), and the library settles it at each layout against what it holds, so it never stays past the end when what it holds shrinks. A widget may keep `room` inside its border for what it draws of its own, and its `Laid` says how far the children it built reach, `extent`, and where its view stands within the whole, `bar`.
- **`Scroll`** configures its scrollbar gutter through `scrollbar: Scrollbar` (`Scrollbar::Reserve`, the default 8px gutter; `Scrollbar::Overlay`, 0px gutter painting the bar only while content overflows; or `Scrollbar::Hidden`, 0px gutter with no bar while wheel and keyboard scrolling remain active). Its painted track stays 8px wide while its interactive hit strip widens inward to 14px and its thumb keeps a 28px minimum length so long transcripts remain easy to grab away from OS window edges; hovering the hit strip brightens the thumb and shows `Cursor::Grab` (`Cursor::Grabbing` while dragging). A press on the thumb drags it under capture, held where it was grabbed; a press elsewhere on the bar jumps the thumb's middle there. It can hold focus, and Page Up, Page Down, Home, and End slide it while it or a widget within it has focus, and Control or Command with A and C select all it holds and copy the selection. Its `selects` says what its reader selects of what it holds, the `Selectable`s or every text (see Copy and paste).
- **A `Scroll` can keep to its end**: `keeps: Keeps::End`, where the default `Keeps::Offset` keeps the item at its view's start. Kept to its end, it stands at `Stand::End` while it is there and follows what is added past the end, keeps its item once slid back, and follows again once slid down to the end, as a log, a console's scrollback, or a chat does. One never laid out starts at its end. The window a windowed list builds is worked out from its stand, so items added at the end are built in the same frame they show.
- **A `TextInput` is one widget whether it holds a line or several,** so there is one edit model, one key map, and one state for both: `most_lines`, a setting, at least one, is how far it grows. It supports built-in `placeholder: Str` rendered in muted ink while empty (disappearing during typing or IME composition) and `read_only: bool` allowing selection and copy while blocking edits, paste, cut, and IME input. It wraps its text at its width, as the renderer lays it out (ADR-0052: `text::carets`), and grows from one line to `most_lines`; past that it shows the lines around its caret and slides through the rest as the caret moves, which keys and a drag past its edge both do, so no line is out of reach. A field of one line wraps too, showing the line its caret is on.
- **`Slider` supports live `change` and single-entry `commit: Raises<E>`**, firing `change` on every move during a drag and `commit` once on pointer release (or on keyboard step changes), so screens can record clean single-entry undo commits.
- **`ScrubField` provides compact numeric scrubbing and inline editing** with `EwResize` cursor at rest and `Text` cursor while editing: horizontal drag past `DRAG_THRESHOLD` scrubs `value` by `delta_x * step` (`Shift` = `0.1×` fine precision, `Ctrl`/`Cmd` = `step * 10.0` snapping via `Input::held()`), firing `change` live and `commit` once on release; clicking without dragging enters inline typing with full selection (`Enter`/blur commits, `Escape` cancels, `Tab` commits and advances focus); double-clicking resets to `reset_value`; and arrow keys step when focused. Inline typing is a `TextInput`'s, laid in the value's place with its `Editing` in the field's state, so its moves, deletes, selection, clipboard, history, and composing text are the same there; only a double click differs, taking the whole number, whose point would otherwise part it into words. `Vec2` and `Vec3` implement `Handed` via `Raised::Data` so composite vector scrubbers hand typed vectors directly to screen methods.
- **Theme-free lightbox primitives (`LightboxLayer`, `LightboxCanvas`, `LightboxFrame`, `LightboxButton`, `LightboxState`, `LightboxItem`, `LightboxAction`, `LightboxFitMode`)** provide controlled modal scrim/dismissal/shortcuts (`Widget::{dismissed, modal_hears}`), custom wheel consumption (`Widget::wheel`, stopping scroll propagation even at zoom limits), bounded drag-to-pan, and automatic GPU picture lifecycle (`Widget::picture`) with zero colour taste in `aethereal-ui`; design systems such as `aethereal-lattice` compose their themed `Lightbox` directly over these primitives.
- **`OffscreenViewport` bridges offscreen `Frame::Texture` renders into `Image::whole(...)`** for embedded 3D/SDF viewports inside resizable panels: it tracks desired physical pixels (from logical size and UI scale), coalesces rapid drag-resizes to at most one in-flight `CreateFrame`, swaps atomically on `on_frame_ready`/`on_framed` before returning `Release::Frame(old)` (zero black flash), recovers cleanly from `FrameRefused::Size`, and drains or immediately releases late-arriving frames on teardown.
- **Generalized `..` defaults in `view!` and `widget!`**: stock generic event widgets (`Button`, `Toggle`, `Slider`, `TextInput`, `Tabs`) and `Picture` expand their omitted optional fields directly on `..` (without requiring `Default` on the screen's event enum), while non-generic stock widgets (`Popup`, `Tooltip`, `Svg`, `Scroll`) and custom widgets implementing `Default` use `..Default::default()`.
- **Enter submits and Shift-Enter breaks the line, or the other way round,** as its `enter` setting says: `Enter::Submits`, the default, for a chat's line, and `Enter::Breaks` for an editor.
- **A `TextInput` moves its caret** a character with Left and Right, and a word with Control or, on a Mac, Option: a word is a run of letters and digits, or a run of other marks, and spaces and line breaks lie between words. Up and Down move a line, keeping the place along the line where a run of them began, and pass the key on from the first line up and the last line down, so a console steps its history there. Home and End, or Command with Left and Right, go to the ends of the line as drawn; Control with Home and End, or Command with Up and Down, to the ends of the text. Shift with any move takes the selection with it, Control or Command with A selects the whole, and Backspace and Delete delete a character, or a word with Control or Option. The library cannot tell a Mac's keyboard from another's, so both maps are read at once: Control's and Option's word moves never meet Command's line moves.
- **A press on a `TextInput` puts its caret, a drag selects, a double click selects the word, and a triple click the line between breaks.**
- **What the input method composes shows at the caret, underlined, until it closes,** as the input's own state (ADR-0051: `Composing`), drawn into its text without being part of it.
- **A `TextInput` keeps a bounded, coalescing undo/redo history in its widget state (`Editing::history`, capped at 128 snapshots):** Control/Command+Z undoes and Control/Command+Shift+Z or Y redoes, restoring text, caret, and selection; programmatic text replacements from the screen clear the history so recalled or cleared lines never resurrect stale edits.
- **A `TextInput` whose text its screen sets puts its caret at the end**. Its state keeps the text as it last edited it, `Editing::edited`, beside its caret; a text that differs was set by the screen, a line recalled from a history or completed, so typing goes on from its end rather than from where the caret stood in the old text. A screen reads the caret by the same rule, `Editing::caret_in(text)` on the state it reads at its input's name, as a console completes the word before it.
- **`Tabs` takes the open tab as a param and raises `change` with the tab chosen, counted from zero, as `Raised::Index`:** which tab is open is game state, so it never opens one itself. It is one stop of the focus, its ring on the open header, and the arrows choose the tab beside the open one, Home and End the first and the last. Its headers are its own drawing, in its room above its panel.

```rust
Tabs { selected: self.tab, change => self.open(),
    Tab { title: "Items", /* … */ }
    Tab { title: "Skills", /* … */ }
}
```

```rust
// Tabs { titles, selected, change } over the open tab's panel alone, at that tab's place, so each panel keeps its keys
let panels = match self.tab { 0 => vec![items_panel], 1 => vec![skills_panel], _ => Vec::new() };
Node::new(Segment::Place(3), Tabs::new(&["Items", "Skills"], self.tab, InventoryEvent::Open), tabs_style(), panels)
```

Dropdowns, action menus, context menus, and modal dialogs are written as `widget!` composites over `Popup` and `Button` using `widget!` 2.0's `children` placement slot, default prop values (`open: bool = false`), and parameterized `raises choose(T);` (which relays a typed `Handed` payload without requiring a stateful `part!`).

### Markdown

An agent's replies are markdown, and a screen that talks with one shows them. The library builds markdown into its own widgets, so a reply is laid out, drawn, kept, and reached by input as any other part of a screen.

```text
markdown ──> Document (read again only from its last blocks as it grows) ──> Blocks, each keyed by its place
         ──> Column { items: blocks as block key block.index,
                      MarkdownBlock { memo, block: block, prose: …, link => … } } ──> each block kept while it stands
```

- **A `Document` reads markdown into its top-level blocks** with `pulldown-cmark`: CommonMark with GitHub's tables and strikethrough. The events it gives, a flat stream of starts, ends, and text, are folded into blocks with one stack of the containers open, never by recursion, so a reply nested deeply cannot overflow the stack.
- **Nesting is capped.** Containers, a list, its item, a quote, and a table, nest at most `MOST_NESTING`, eight, deep; one nested deeper is read as plain text, each of its blocks on a line of its own, in a paragraph of the container at the cap. Each level is a few levels of the screen's tree, so a reply stands well within `MOST_DEPTH`.
- **Nothing in it panics on any input.** A reply is untrusted, so an unfinished construct, an open fence or half a table, closes where the text stops, and arbitrary markdown is tested to read, build, and stream.
- **A reply grows token by token, and only its end is read again.** A document keeps each block with the byte it starts at; text added is read again from the start of the line of its last block, or of the blocks before it while a line added could join them: one no blank line parts from it, or a list or code, which a blank line does not end. Each block before that is kept as the same shared value, and a block read again equal to the one it replaces keeps it too. A definition of a link by reference, which a block before it may use, makes the document read whole from then on. A document is written as its markdown, so a screen that holds one keeps it across a move onto new code.
- **One style set, `Prose`, styles every block,** shared so a block compares it with the last at once: the document's column, a paragraph, three headings (deeper ones are styled as the third), a code block's panel, its code, and its language's label, a list, its item, its marker, and its blocks, a quote, its bar, and its blocks, a table, its header's cells and its rows', a rule, a colour for each look of a span and for a link, and a `Syntax`: a `Tint`, a colour, a weight, and a slant, for each role of a token in highlighted code.
- **Each block builds widgets of the library's own,** with one stack of the boxes still open:
  - a paragraph, a heading, and a table's cell are each one `Rich`, its emphasised, strong, struck, code, and linked spans runs of it. The renderer draws a text's runs in colours alone, in one font, so a span's look is its colour; inline code is coloured, not set in the monospace font;
  - a code block is its code in a monospace `Rich`, unbroken, in a `Scroll` across, on a panel, its tokens highlighted when its fence names a language the library knows. A fence that names a language, known or not, its first word cut before any comma (`rust,ignore` names `rust`), shows it in lower case as a quiet `Text` above the code, apart from the code's text so a selection within the code never takes it; one that names none has no label and takes no room for one;
  - a list is a column of rows, each its marker and a column of its blocks, so a nested list stands within its item; a quote is a row of a bar and a column of its blocks;
  - a table is a `Grid` with a column of `Track::Auto` for each cell across, so its columns are as wide as their content within the width there is and its cells wrap; a short row is filled with empty cells;
  - a rule is an empty box its style sizes;
  - an image on a line of its own is a block of its own, keeping its source: a `Picture` of the pixels the caller decoded for that source, handed in as `Images`, or its alt text, in the image colour, until it has them. One within a line of text is its alt text. `Document::images` lists the sources to fetch; the library never fetches one or reads a file.
- **Code is highlighted by the library's own lexical scanners,** with no dependency, so a guest carries them at the cost of their tables. The fence's language, read whatever its case and by any of its usual names, picks one: a scanner shared by the C-like, scripting, data, and style sheet languages (Rust, TypeScript and JavaScript, Python, JSON, TOML, YAML, SQL, C, C++, Java, Go, WGSL, GLSL, CSS), read as each language's profile says, its keyword tables and comments and strings, with a dialect for what is its own; and one each for a shell's commands, for markup (HTML, XML, SVG), and for a diff's lines. Each token has a role, a keyword, a type, a function, a string, a comment, a diff's added line, and so on, which `Syntax` sets in its tint, so a style set sets keywords bold and comments italic in the faces runs carry. Tokens set alike, and the blanks after them, are one run, so a block is a few runs a line. A language not known, or none, leaves the code whole in the code's colour, so a plain fence's text, ASCII art among it, is never cut into tokens.
- **Highlighting is lexical, in one pass, and never panics.** A scanner reads a token from where the last ended, by what starts it and a little state, never by recursion or a parse, and compares bytes with ASCII alone; each token is cut where the next character begins. A string or comment left open runs to the end of the code, so a block streaming in reads as it will once closed, and arbitrary code, cut anywhere, is tested to read back whole in every language.
- **A link raises the composite's `link` with its target** when a press and a release of the main button are both on it, and shows the hand while the pointer is over it. Nothing is opened: the screen's method decides. `Rich` finds the run under the pointer by laying its text out as it was drawn, each run's colour standing in for its place, through `Measuring::laid`.
- **Two composites build it.** `Markdown { blocks, prose, images, link => … }` builds a whole document, a column of its blocks keyed by their places. A screen showing a reply as it streams builds each block on its own, `MarkdownBlock { memo, block: block, prose: …, images: …, link => … }` in a column of the document's blocks, so a block that stands is kept by `memo` and compares equal in the tree comparison, neither laid out nor drawn again. Each is written in Rust, implementing `Element` and `Composite`, as its tree depends on its input in a way markup cannot write.
- **Each reply in a windowed transcript has a least length** (Lists and conditions are settings): a text holds one line, and a rule its style's height and margins, so a reply of only a rule, or only an image's alt text, still bounds how many replies fill the view.

### Pictures

- **A `Picture` draws an image from pixels the caller decoded,** `Pixels`: RGBA in sRGB, shared, and named by a `PictureId`, its size and a digest of its bytes, so a picture compares with the last at the cost of a few numbers.
- **Decoding is the caller's, once, as the bytes arrive:** `Pixels::decode` reads a PNG (`png`) or a JPEG (`zune-jpeg`), told apart by how they start, widened to RGBA. Images are untrusted: a side past 8,192 pixels or more than 16 Mi pixels is refused from the header, before the pixels are decoded, and nothing panics on any bytes. Nothing is decoded per frame.
- **Its box keeps the image's proportions:** its content is the image's size, a pixel to each logical pixel, shrunk to the width it is offered with its height in proportion and never enlarged; a box its style sizes shows the whole image within it, centred. It is never shorter than 16 logical pixels, or the image's own height when less, which is its least length, so a transcript of pictures alone still windows.
- **The screen makes one texture for each picture its tree shows,** discovered generically through `Widget::picture` (implemented by `Picture`, `LightboxCanvas`, and any custom pixel widget), the first time a layout meets it: that layout waits, drawing nothing, as one that meets a font whose metrics have not come does, and the next after the texture is made lays out again. A picture's quads bind the texture made of it; one the renderer refused binds the white pixel and is logged.
- **A texture is released once no widget shows its picture,** after the list that last named it is replaced, as a retired draw is. The textures are kept with the screen's state, so they survive a move onto new code.
- **The white pixel and a picture's texture are asked for under one context, `Texturing`,** as an actor answers one kind of answer with one kind of context.

### Expanded by a macro, never read at runtime

- **Each screen's markup is in its own `.rs` file, in `view!`; each composite is in a `widget!`, and each set of styles in a `style!`**. There is no build script, no `include!`, no output directory, and no `.xml` file.
- **`view!` emits the screen's event enum, its node enum when its markup names a node, one `impl View`, and the call of `screen!`.** `style!` emits one function for each style, and `widget!` the composite's type.
- **The macro reports what it checks itself with `compile_error!` at the offending token:** malformed markup, a reference outside the subset, a node's name given twice or within a `widget!`, and, within a `widget!`, which sees its own declarations, a name the composite does not declare. A setting a screen gives a composite that the composite does not declare is rustc's error, an unknown field of the composite's type, since `view!` cannot see into a `widget!`.
- **Generated code carries the spans of the markup's tokens,** so a rustc error on it points at the markup that wrote it. Names the macro cannot see, such as Rust primitives, styles, and the screen's methods, are checked by rustc that way.
- **One limit: an error inside a text's `{…}` marks the whole string literal,** since stable Rust cannot point inside a literal.
- **No markup, style, or name is read, parsed, or looked up at runtime.** A misspelled reference is a build error, never a blank label in a running game.

### Found, read, and pressed by tools

- **Every widget can be found, read, and pressed from outside, so agents can test screens through hub tools.** A screen built with the library answers a request for its widget tree with each widget's key path, type, rect in window pixels, text, and interaction state. It accepts a press by key path, which the library delivers as the pointer would.
- **These are one request and one tell that the library adds to the screen it builds,** not new machinery in the actor framework.

## Consequences

- **Screens read as their structure.** The markup in `view!` shows what a screen is, the methods beside it hold what it does, and a reviewer reads one without the other.
- **A screen is one file and no extra build step.** Its markup, its own styles, and its methods sit together, and a crate with screens has no build script for them.
- **A screen cannot break the game.** It holds only its own copy of what it shows and acts only by mail, and it can be published onto new code alone (ADR-0054).
- **Mistakes are build errors, each pointed at its markup:** an unknown element, setting, style, or reference, a wrong type, an event's signature, or a drop's payload type.
- **The library adds nothing to the actor framework of its own.** It names its kinds and roots, and is told of its actor's turns, through the `with(…)` every library has (ADR-0059), draws through its actor's list, receives input that already exists, and uses the window, the renderer, and jobs as any actor does.
- **Two crates are added.**
  - `aethereal-ui` is the runtime: widgets, the widget table, layout, input routing, and diffing. It compiles into guests, so it cannot live in `aethereal-render` (native, wgpu) or `aethereal-actor` (the framework, which this library must not touch), and it is not the overlay, which is one of its users.
  - `aethereal-ui-macros` is the proc-macro crate of `view!`, `part!`, `style!`, and `widget!`, and of the attribute `#[events]`, over `syn`, `quote`, and `proc-macro2`, with no XML parser. `aethereal-ui` re-exports it, so a screen writes `aethereal_ui::view!`. A proc-macro crate runs on the build machine only, so `syn` still never enters a guest.
- **Taffy becomes a dependency of `aethereal-ui`,** pinned exactly, without default features, and checked in CI for supply-chain changes.
- **So do `png` and `zune-jpeg`,** which decode pictures: `png` at the version the renderer already pins (MIT OR Apache-2.0), and `zune-jpeg` (MIT OR Apache-2.0 OR Zlib), pinned exactly without its SIMD paths, so it is plain Rust on every host.
- **So does `pulldown-cmark`,** which reads markdown (MIT, maintained, forbidding unsafe code without its SIMD feature), pinned exactly and without default features, so neither its HTML writer nor its command line is built; it adds `bitflags`, `memchr`, and `unicase`, and builds for the browser's host.
- **The window gives the library two things** (ADR-0055, ADR-0024):
  - a release under a held button reports the topmost actor under the pointer, its entry, and the position in that entry's coordinates;
  - an actor can show an image as the window's cursor, and the default again, as a declaration, not a message that sets it (ADR-0055): each `Draw` and `Hit` entry the pointer reaches carries a `Cursor` in its `Pointer`, an icon or an image whose pixels are a blob, and the window shows the topmost reached entry's, or the press's while a button is held. A message would let whichever actor set it last win over the others sharing the window.
- **Text is measurable in the actor** (ADR-0052: *Metrics and measuring*), as layout needs it in the same turn.
  - A font is supplied by an actor and kept by the renderer, and other actors hold only its `FontId`.
  - A screen asks the renderer once for each `FontId` it meets. The renderer answers with the font's metrics (its glyph map, advances, kerning, and line height), which is the same value the renderer lays out with. The metrics come as a blob the renderer keeps for the font's life (ADR-0042), since they are far larger than a piece of mail.
  - The screen then measures every string itself, in the same turn, with the same layout code, so a measured size is exactly the drawn size.
  - This is one round trip per font, never per string.
  - A font is made from a source (a built-in, or a font file's bytes) and names its fallbacks when it is made, rather than reading one renderer-wide list. So a `FontId`'s metrics never change: a screen keeps them for good, and nothing is ever sent to update them.
  - A text's outline draws outside its measured box, so `Text` pads its layout size by the outline's width.
  - A text's measured width is its widest line, so `Text` makes the text wrap at that width and it fills exactly its box (ADR-0052). A word too long to break measures wider than the width offered. `Text` then draws at the offered width, and its box cuts the word.
- **A child actor learns a new size a turn after its parent decides it, and lays out to it at its own next `Prepare`, a frame later:** the `Prepare` that lays its slot out mails it. The clip contains the mismatch for that frame, and moves cost nothing. Content whose size changes every frame, such as a window being resized by dragging, belongs in widgets in one actor.
- **The dev overlay moves onto the library,** as its first user.
- **A text input shows what an input method is still composing,** as the window sends it (ADR-0051: `Composing`), at its caret, as its own state.
- **Follow-on work, each waiting for a need:**
  - drags between actors that light up targets in other actors;
  - popups above every screen, as a window-wide overlay actor;
  - focus moved by direction;
  - focus that crosses into a child, so Tab walks from a screen into its child and out again (a press into a child already makes its parent leave its own focus);
  - a child screen placed in the window's pixels that is told where its slot is, and so moves by mail;
  - themes switched while running, with style values as named tokens that a theme actor mails;
  - dropdowns, trees, and colour pickers;
  - animation and transitions.

## Alternatives considered

- **A Rust builder API:** structure is buried in calls and closures, and is hard to read. Bevy's UI and Unreal's Slate show the cost.
- **An `rsx!` or `view!` macro holding builder calls and closures, as most do:** the same cost. This one takes the shape of `rsx!` and holds neither: its elements are widgets and its values are literals and references.
- **XML files compiled by a build script:** a second file for every screen and a build script in every crate with screens, with the generated Rust included from the build's output. Its gains are text and tooling, but the extra step is not worth them, and markup in a macro is text too, with each error pointed at its exact token.
- **Elm-style message enums, or immediate-mode closures as in egui:** logic mixes with structure, and a screen reads as control flow.
- **Templates with expressions, as in Vue, Svelte, and RmlUi:** the view grows logic. Here it holds only paths and calls.
- **KDL, YAML, RON, or Pug:** markup in a macro must be Rust tokens, which settles the format.
- **Markup loaded and resolved at runtime, as in Panorama, Unity, and XAML:** a typo becomes a blank label in a running game rather than a build error.
- **A visual designer saving binary assets, as in Unreal's UMG:** the assets do not diff or merge, and agents cannot write them.
- **`for` and `if` inside the tree:** they would be the only elements that are not widgets, and a scroll area could not tell which of its children were rows.
- **Sheets layered in order, the later winning:** one macro cannot read another macro's contents, so a screen's `view!` cannot see the sheets it lists, and layering them would move into generated code that merges them at runtime. A style that starts from one other style, named by path, is plainer, and go-to-definition finds every source of a look.
- **Class lists, properties set on an element beside its style, a CSS cascade, or a theme actor:** each gives a widget's look a second source, or does work at runtime that the build can do. An element's own extension of a style, `style: grid { columns: 6 }`, is one style that starts from another, so the look still has one source.
- **Composites with their own state:** changing it would need logic in markup.
- **A part placed by its field alone, `self.paint { … }`:** the holder's event enum holds the part's event, which must be named, and no macro sees the field's type; an erased event, as a tree holds one, is not `Copy`, and reading the struct's fields would need a derive on every screen. Naming the type once where it is placed is the cost.
- **Every panel with state a child actor:** a mailbox, a turn, and a copy of its data for a tag editor that only its screen uses, and its events cross by mail. A part is plain code in its screen's actor, as a widget is.
- **Keeping a subtree by inputs its author names,** `keep: (message.id, message.edited)`: a forgotten input leaves the subtree silently stale, as marking changes by hand does. `memo` compares everything the markup writes into the composite, so what decides a subtree is unchanged is its inputs being equal.
- **Keeping every composite without markup:** a composite would need its params to be `PartialEq` to be placed at all, so existing screens and composites would stop building, and a screen would pay the comparison for composites that change at every view.
- **Nodes named by strings and looked up at runtime,** `name: "prompt"` and `Screen::find("prompt")`: a misspelled name is a missing widget in a running game rather than a build error, two nodes given one name are found only as the tree is built, and each lookup walks an index the screen keeps beside its tree and rebuilds as it changes. The macro already knows each node's path as it writes it, so the name is a variant and its path is written out, with no index at all.
- **Paths counted by hand from the markup,** `KeyPath::of(&[Place(0), Place(1), Place(5)])`: any edit to the markup before the widget moves it, and the path then names another widget, or none, with nothing to say so.
- **An actor for each widget:** a mailbox, a turn, and a copy of its data for every row, and a click spread across several turns.
- **Child actors placed only in absolute window pixels:** every move would cascade down the subtree as mail, a turn per level, so children would trail their parents. Each call states its mode instead (ADR-0055).
- **Drag payloads carried by the window:** the window would need to know every payload kind. Reporting what is under the pointer is enough, and the actors use mail.
- **A drop kind generic over its payload,** `Dropped<ItemId>`: a kind and a handler for every payload kind a program drags, which each screen would list, though the library cannot know them. One erased kind serves them all, and the target compares kind ids.
- **A drop asked of its target:** an erased reference casts only to a tuple of kinds, not a named protocol, and only a named protocol can be asked (ADR-0016, ADR-0022), so a drop to an actor the source knows only from `over` is a tell; the target replies to it either way, with what the source needs handed back, as an answer would.
- **Two reply kinds, one for a drop taken and one for a drop refused:** one drop gets exactly one answer, so it is one kind, its `DropOutcome` matched in one handler; two kinds would be two handlers on every screen for that one answer.
- **A target that replies only to refuse:** a drop taken would be answered with nothing, so a source could not let go of an item that moved to another actor without a mail of the program's own, from target to source, which every program that moves items between actors would write again.
- **The source assuming every drop on another actor is taken:** an item dropped on a panel that takes only spells would vanish, never put back nor dropped on the ground.
- **Writing our own flex and grid layout:** Taffy already does it, and is used by Bevy, Zed, Dioxus, and Lapce's UI library.
- **Marking changes by hand,** a call that tells the library a screen changed: one forgotten call leaves a screen silently stale.
- **A hook in the actor framework after every batch of a screen's turns:** nothing may be added to the framework, and a shared stage between `Tick` and `Render` gives the same point in the frame to every actor that draws.
