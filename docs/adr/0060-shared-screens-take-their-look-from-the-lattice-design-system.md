# ADR-0060: Shared screens take their look from the lattice design system

- **Status:** Proposed
- **Date:** 2026-12-02

## Context

The widget library (ADR-0056) gives a screen its mechanism: markup, layout, input, focus, and drawing. It decides nothing about how a screen looks; a screen names its own styles (ADR-0056: Styles are Rust items) and draws what no stock widget does as primitives of its own (ADR-0056: Your own widgets).

The dev overlay (ADR-0053) grew the only look the engine has: one palette of greys and accents worked out from a theme and an opacity (ADR-0053: Colours, `Palette`, `Theme`, `Opacity`, `Surface`, `Ink`), primitives that paint what it works out (`Fill`, `paint`, `Tint`), a seam a drag moves (`Grip`), status shapes (`StatusIcon`), and themed chrome, buttons, chips, tags, inputs, rules, each coloured by a `Tone`. All of it lived in `aethereal-overlay`, which depends on the sessions, the link, the tools, and the substrate. A second screen in another crate, a review tool or a game's own panel, could take none of it without taking the overlay's dependencies with it, and would copy the palette instead, so two screens would drift apart in look.

Within the overlay the look was also repeated: every text and panel extended a style to write its colours, `mono_small { colour: palette.ink(Ink::Dim) }` and `{ background: palette.surface(Surface::Sheet), border: palette.border(Ink::Divider) }`, because a style could not take the palette. Styles now take parameters (ADR-0056: Styles are Rust items, `style!`), so a style can name the role it colours by.

## Decision

**The engine's look is a crate of its own, `aethereal-lattice`, above the widget library and below every crate whose screens share it.**

### What it holds

- **`palette`**: `Palette`, worked out once from a `Theme` and an `Opacity`, answering each role, a `Surface` or an `Ink`, as ADR-0053's Colours describes. Its kinds keep the names they were first saved under, `aether.overlay.theme` and `aether.overlay.opacity`, as do a grip's `aether.overlay.gripping` and the parts lifted from the overlay (`aether.overlay.confirm_button`, `aether.overlay.tag_editor`, `aether.overlay.tag_suggestion`, `aether.overlay.lightbox`), so a screen's saved state and a guest's still read.
- **`styles`**: styles that take the palette and the role they colour by, so a screen writes `style: mono_small(&self.palette, Ink::Dim)` and `style: button(&palette, tone)`: monospace text in an ink, and proportional text (`title`, `heading`, `body`, `body_small`, `caption`), with `figure` for numbers that line up down a column; a panel on a surface edged in an ink (`surfaced`), and the panels built on it (`panel`, `inset_panel`); a control's face and edge in a tone (`toned`), and the buttons and chips built on it; rules; the measures (`pad`, `gap`, `margin`, `DIVIDER_PIXELS`) and row layouts its screens share; and `prose`, the style set markdown is built with in the palette. A screen's own style starts from one of them and adds its layout: `tray_shell(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) { radius: 6.0 }`.
- **`controls`**: the primitives no stock widget draws (`Fill`, `paint`, `Tint`, `Grip`, `StatusIcon` and its `Shape`, `TabButton`, `MeterBar` and its `Budget`), and `Tone`; the themed chrome written in markup (`ChromeButton`, `ChromeTab`, `PrimaryButton`, `ChipButton`, `TagChip`, `TagBadge`, `InlineTagInput`, `InputBox`, `GripBar`, `TooltipBox`, `RuleH`, `RuleV`); the rows and structural containers built with `widget!` (`SectionHeader`, `LabeledToggle`, `LabeledSlider`, `KeyValueRow`, `Disclosure`, `HeaderBar`, `ListRow`, `HoverCard`, `InlineAlert`); the overlay composites built with `widget!` and parameterized `raises` (`Dropdown`, `ActionMenu`, `ContextMenu`, `ModalDialog`, `PopoverSurface`, `ModalSurface`); and the parts with state of their own (`ConfirmButton`, `TagEditor`, `Lightbox`). Where a stock widget does the work, the control is that widget themed, never a second one: a labelled toggle is the library's `Toggle`, a dropdown its `Popup` shut by a choice, a tooltip its `Tooltip`.
- **`icons`**: `Icon`, the icons every screen shares, each a small SVG document of filled shapes drawn as a mark (ADR-0061) at any size in its style's colour: the actions a toolbar takes (`Send`, `Pen`, `Arrow`, `Box`, `Pick`, `Clear`, `Inspect`), navigation and disclosure (`ChevronUp`, `ChevronDown`, `ChevronLeft`, `ChevronRight`, `ArrowLeft`, `ArrowRight`), common actions (`Copy`, `Check`, `Plus`, `Minus`, `Search`, `Refresh`, `Settings`, `Trash`, `Pin`, `ExternalLink`), and status (`Info`, `Warning`, `Error`). Each is drawn on a 24-unit `viewBox` with bars of one weight, so icons side by side read as one family; `Icon::ALL` lists them, `Icon::source` hands out its document shared, digested once, and `Icon::svg` an `Svg` of it. A screen's own marks, a brand's seal, stay with the screen.
- **A grip runs along either axis.** `Grip` and `GripBar` take the widget library's `Axis`, the one the container they sit in runs along: `Axis::Column` sets the height of panels stacked down (showing `Cursor::NsResize`), `Axis::Row` the width of panels side by side (showing `Cursor::EwResize`), and the change a drag raises is measured along it. One seam serves a console's height and a sidebar's width, so a screen never draws a second.

### Its boundary

- **It depends on `aethereal-ui`, `aethereal-render`, `aethereal-math`, `aethereal-data`, and `aethereal-window` alone.** Never the sessions, the link, the tools, the substrate, or a capability's host side: a screen in any crate takes it in without taking an engine's services, and it builds for a browser's host and inside a guest as the widget library does (ADR-0001). Its `sampler` example alone, a native program, takes a chassis, the link, and the tools, as dev-dependencies the crate's own code never sees; its tests alone take the substrate's harness, to ask a renderer for each icon's mark.
- **What enters is what a screen already uses**, lifted from that screen in its final shape, with the screen moved onto it in the same change, or what the crate's `sampler` example shows: a window of every control, to see and press each in every theme and opacity, which is the design system's own screen. A widget neither uses does not enter ahead of its first user.

### What belongs where

- **`aethereal-ui`, the mechanism:** markup, layout, input, focus, drawing, and the stock widgets every interface needs whatever it looks like. It names no colour of its own and no role.
- **`aethereal-lattice`, the look:** the palette, the styles that colour by its roles, and the controls drawn in it. Anything whose reason is "so these screens look alike" belongs here.
- **An app crate, its domain:** a screen's own widgets and parts that know its domain (the overlay's console hint and session tabs, its charts, its ticket editor), its layouts, and its own styles started from the lattice's. A domain-agnostic piece an app crate grew moves down into the lattice when a second screen needs it.

## Consequences

- `aethereal-overlay` depends on `aethereal-lattice` and keeps only what knows its domain. Its ticket bar's texts and panels name roles through the lattice's styles, and its colour helpers that only restated the palette are gone.
- The overlay's parts that know nothing of its domain, `ConfirmButton`, `Lightbox`, `TagEditor`, and `TabButton`, and its markdown style set, are the design system's, with their saved kinds' names kept, so a ticket editor's saved state still reads.
- A new screen in any crate draws in the engine's look by depending on one crate, and a change of the palette or a control reaches every screen at once, and shows first in the `sampler` example.
- Composites place caller-supplied children at a designated `children` slot (including behind `show: open` or `show: !children.is_empty()`), declare default prop values (`open: bool = false`), and emit typed event payloads (`raises choose(Chosen);`, `raises choose(MenuChosen);`, `raises action(ModalAction);`), so `Disclosure`, `HoverCard`, `HeaderBar`, `ListRow`, `Dropdown`, `ActionMenu`, `ContextMenu`, and `ModalDialog` are pure `widget!` composites with no zero-sized `part!` state fields.
- Studio inspector and workspace primitives live in `aethereal-lattice::controls`: `NumberField`, `Vec2Field`, and `Vec3Field` (themed `ScrubField` wrappers with subtle `X`/`Y`/`Z` axis pips and `change`/`commit` undo hooks), `SegmentedControl` (horizontal mutually-exclusive selector with restrained active pill, disabled item skipping, and arrow-key navigation), `Checkbox` (MSDF `Icon::Check`, focus ring, Space/Enter toggle, stable layout), `SplitPane` (`Axis::Row`/`Axis::Column` resizable two-pane layout with directional `EwResize`/`NsResize` `SplitterHandle`, ratio and minimum-pixel clamping, `SplitCollapse`, double-click reset, and `change`/`commit`), and `TreeView`/`TreeRow` (flat pre-flattened `TreeItem` outliner with single-node `IndentGuides`, clickable chevron, modifier-aware `TreeSelect`, optional visibility/lock badges, `tree_navigate` keyboard helper, and `Scroll` windowed virtualization for 1,000+ node hierarchies).
- The palette's inks still include the overlay's chart roles (`Fast`, `Median`, `Slow`, `Pass1` to `Pass3`): one palette, one set of roles, worked out together.

## Alternatives considered

- **Keep the look in `aethereal-overlay` and depend on it:** every user would take the overlay's sessions, link, tools, and substrate for a palette.
- **Put the look in `aethereal-ui`:** the mechanism would carry one program's taste, and a screen that wants another look would carry both.
- **Copy the palette into each crate that needs it:** the copies drift, and a theme changed in one place is changed in one screen.

## Amendment (2026-12-22): Universal Overlay Elevation & Behavioral Contracts

To eliminate cross-screen drift in popovers, context menus, modal dialogs, and restrained secondary actions:

- **`Surface::Popover`** joins the `Surface` elevation ladder strictly above `Surface::Raised` (and always at `100%` opacity regardless of the screen's `Opacity` preset), paired with `Ink::Faint` borders and `Shadow::POPUP` in `popover_surface` and `modal_surface` alongside shared corner-radius tokens (`RADIUS_CONTROL_PIXELS`, `RADIUS_PANEL_PIXELS`, `RADIUS_POPOVER_PIXELS`, `RADIUS_MODAL_PIXELS`, `RADIUS_PILL_PIXELS`).
- **`Tone::Ghost`** and **`Tone::Disabled`** provide restrained borderless controls that fill cleanly on hover/press (`Ghost`) and keep persistent controls in stable layout positions without hover flash (`Disabled`).
- **`ActionMenu`, `ContextMenu`, `ModalDialog`, `PopoverSurface`, and `ModalSurface`** join `Dropdown` in `aethereal-lattice::controls` so every screen and project inherits uniform open/close, outside-click dismissal, `Escape` dismissal, `ArrowDown`/`ArrowUp`/`Home`/`End` + `Enter`/`Space` keyboard menu navigation (skipping disabled items and auto-closing `Inside::Closes` menus), disabled-item layout stability, centered viewport placement (`Side::Center`) with theme-tuned modal scrim (`Palette::modal_scrim`), modal backdrop click blocking, and contrast/elevation separation.
- **`aethereal-lattice` verifies these behavioral and visual invariants across every `Theme` via `Screen::inspect` (`PopupSurfaceBlend`, `LowContrastText`) and `SandboxInput`.**
