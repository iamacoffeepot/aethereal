//! The widget library (ADR-0056): the runtime of a screen, which is an actor whose view builds a tree of widgets. It
//! is plain code inside the screen's actor and adds nothing to the actor framework: it subscribes the screen to
//! `Prepare`, lays its tree out with Taffy, draws through the screen's own draw list, with the renderer's meshes and
//! texts, and takes in the input that list reaches (ADR-0020, ADR-0055, ADR-0052).
//!
//! ```text
//! Prepare ──> view: Tree ──> same as the last, nothing outside it changed? ──> nothing sent
//!                                     └─> otherwise: widget table ──> Taffy ──> draws, hits, keys ──> what changed
//! Pointed / Keyed ──> widget by entry ──> its state, the focus ──> raised events ──> View::on ──> the screen's method
//!                                                              └─> keys left over ──> Controls::key
//! ```
//!
//! - [`Tree`] and [`Node`]: what a view builds, each node a widget, its style, and its children, compared by value; a
//!   child a widget's `items` repeats is told apart by its [`ItemKey`], and a list in a widget that declares it windows
//!   its items ([`Widget::WINDOWS`]), a [`Scroll`](widgets::Scroll) or a program's own, builds only the items its
//!   [`Rows`] say can show, from the item it [stands](Stand) at.
//! - [`Widget`]: a primitive. It arranges its children, measures itself as a leaf, draws itself, and takes in input;
//!   its state is kept by key in the screen's [`Table`], with the screen's focus.
//! - [`Style`]: every property a style sets, resolved.
//! - [`View`] and [`Controls`]: what a screen's markup compiles into, its event enum, its view, and the call of each
//!   event's method; and what is written by hand beside those methods, its sends and its hotkeys.
//! - [`Element`] and [`Method`]: what markup's elements and events are built and called through: an element a
//!   primitive's own node or the tree a composite builds, and an event's method called with the arguments its view
//!   copied and, when it takes one, what its widget handed, by the method's own signature; or an inline closure run
//!   in the screen's place through [`plain`], or [`handed`] with what its widget handed. An event a widget must
//!   raise is its event type, `E`, and one it may is a [`Raises<E>`](Raises); markup sets both through `Into`, the
//!   widget naming its event type through [`Raising`].
//! - [`Screen`]: what the library keeps in the screen's actor, and what it does in the screen's turns, as
//!   [`screen!`] writes the screen's handlers: among them, the content of each open widget that arranges its children
//!   as a popup, a [`Popup`](widgets::Popup) or a program's own, drawn in the screen's top layer, and the wait of each
//!   opened by the pointer resting, a [`Tooltip`](widgets::Tooltip), a `Sleep` job.
//! - [`Part`]: a part of a screen with state of its own, written in [`part!`], which the screen holds as a field and
//!   places in its markup, `self.paint: Paint { palette: self.palette }`: its events wrapped in one variant of the
//!   screen's, taken by its methods through [`PartMethod`] with no turn, and what it hands up, read by [`PartResult`],
//!   handed to the screen's method its `out` names.
//! - [`Called`] and [`Node::call`]: a child actor the screen spawns and holds, placed in a slot of its tree, called
//!   there in the area [`CallArea`] names, and mailed its size, a [`Resize`], whenever it changes, and an [`Unfocus`]
//!   when a press lands in the screen outside it; a child that is a screen lays out to the one and clears its focus on
//!   the other.
//! - [`DragSource`] and [`DropTarget`]: a widget a press and a move past [`DRAG_THRESHOLD`] drag, carrying the
//!   [`Payload`] its view copied, and one that takes a payload of the kind its drop's method takes last. A drop on the
//!   screen's own widget raises that widget's drop; one on another actor mails it [`Dropped`], which a screen's library
//!   takes in the same way and answers with one [`DropAnswered`], its [`DropOutcome`] saying whether a target took it;
//!   a drop taken, wherever, raises the source's `drop_accepted`, and one nothing takes its `drop_outside`.
//!
//! A screen is written in markup (ADR-0056: Markup): its view in [`view!`], its styles in [`style!`], its own
//! composites in [`widget!`], and, on the impl of the methods its events call, [`events`](macro@events), which declares
//! the types of what those events copy, since the markup writes only their values:
//!
//! ```
//! use aethereal_actor::{Beginning, Fault, Turn, actor};
//! use aethereal_data::Bound;
//! use aethereal_render::frame::Frame;
//! use aethereal_render::pass::Interface;
//! use aethereal_ui::prelude::*;
//!
//! #[derive(Bound)]
//! #[kind(name = "aether.example.hud")]
//! pub struct Hud {
//!     gold: u32,
//!     price: u32,
//!     ui: Screen,
//! }
//!
//! aethereal_ui::style! {
//!     pub panel { padding: 8, gap: 4, background: rgb(28, 24, 20) }
//!     pub label: panel { font_size: 20, colour: "#e8d9a0" }
//! }
//!
//! aethereal_ui::widget! {
//!     /// A button that spends `amount`, labelled with it.
//!     pub struct Coin { amount: u32 }
//!     raises click;
//!
//!     Button { click => click,
//!         Text { "Spend {amount}" }
//!     }
//! }
//!
//! aethereal_ui::view! { Hud, ui,
//!     Column { style: panel,
//!         Text { style: label, "Gold: {self.gold}" }
//!         Coin { amount: self.price, click => self.spend(self.price) }
//!     }
//! }
//!
//! /// What the HUD's methods send: none of their own.
//!
//! impl Controls for Hud {
//! }
//!
//! #[aethereal_ui::events]
//! impl Hud {
//!     fn spend(&mut self, _: &mut Turn<'_, Self>, amount: u32) -> Result<(), Fault> {
//!         self.gold = self.gold.saturating_sub(amount);
//!         Ok(())
//!     }
//! }
//!
//! // The screen's actor: its own handlers, none here, and the library's, which `view!` writes (ADR-0059).
//! #[actor(with(aethereal_ui::screen))]
//! impl Hud {
//!     fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
//!         let target = Target::of::<Interface>(frame);
//!         let ui = Screen::begin(target, Viewport::window(1, 1, 1.0), turn)?;
//!
//!         Ok(Self { gold: 100, price: 5, ui })
//!     }
//! }
//! ```

#![forbid(unsafe_code)]

// The macros name the library from the root, `::aethereal_ui::…`, as a screen's crate does; its own tests are written
// in them too.
#[cfg(test)]
extern crate self as aethereal_ui;

mod board;
mod child;
mod drag;
mod draw;
mod edit;
mod fonts;
#[cfg(all(any(test, feature = "harness"), not(target_arch = "wasm32")))]
pub mod harness;
mod input;
mod layout;
mod literal;
pub mod markdown;
mod marks;
pub mod math;
mod part;
mod pin;
pub mod pixels;
mod sandbox;
pub mod screen;
mod style;
pub mod svg;
mod table;
mod tree;
mod view;
mod viewport;
mod widget;
pub mod widgets;

/// Retained text (ADR-0062), which a text's string, its runs, and markdown hold, and `view!` makes its texts as: named
/// here so a screen's crate and the markup's macros reach it through the library.
pub use aethereal_data::{Rope, Str, text};
pub use aethereal_render::inspect::SourceLocation;
pub use aethereal_ui_macros::{events, part, style, subview, view, widget};
pub use board::{
    BoardControl, BoardDriveReply, BoardEvent, BoardInspectReply, BoardPinFilter, BoardReply, BoardSubscribe,
    DefaultPins, DefaultSpec, DriveBoardScreen, InspectBoardScreen, ListScreens, PinScreen, PinnedScreen,
    ReorderScreen, ScreenList, Screens, SetActiveBoardPin, SetBoardViewport, UnpinScreen,
};
#[cfg(feature = "board")]
pub use board::{BoardDriving, BoardInspecting, Defaulting, ScreensConfig, ScreensTools, ScreensToolsConfig};
pub use child::{CallArea, Called, Resize, Tells, Unfocus};
pub use drag::{
    Carried, DRAG_THRESHOLD, DragSource, DropAnswered, DropMethod, DropOutcome, DropTarget, Dropped, Drops, Payload,
    dropped,
};
pub use fonts::{Measuring, Unmeasured};
pub use input::{
    Clip, DefaultWith, Erased, Event, First, Hears, Held, Input, Key, KeyCode, MAX_SHORTCUT_CODE_BYTES, Pointing,
    Raised, Raises, Raising, Selecting, Shortcut, ShortcutBinding, ShortcutConflict, ShortcutMap, ShortcutModifiers,
    ShortcutStyle, Used, is_carry_tag, raising,
};
#[doc(hidden)]
pub use part::{Given, Maybe, Nothing};
pub use part::{Part, PartMethod, PartResult, part_handed, part_plain};
pub use pin::{DefaultPin, PinConfig, PinLayer, PinName, Pinned, Unpin};
pub use sandbox::{
    CaptureUiSandbox, CloseUiSandbox, DEFAULT_SANDBOX_HEIGHT, DEFAULT_SANDBOX_SCALE, DEFAULT_SANDBOX_WIDTH,
    DriveUiSandbox, InspectUiSandbox, ListUiSandboxes, MAX_SANDBOX_DIMENSION, OpenUiSandbox, OpenUiSandboxBlob,
    SandboxInfo, SandboxScreen, UiSandboxCaptureReply, UiSandboxControl, UiSandboxDriveReply, UiSandboxInspectReply,
    UiSandboxList, UiSandboxReply,
};
#[cfg(feature = "board")]
pub use sandbox::{
    DEFAULT_MAX_SANDBOXES, SandboxHost, SandboxHostConfig, SandboxOrigin, SandboxSetupReply, SetupSandbox,
    ShutdownSandbox, UiSandbox, UiSandboxConfig, UiSandboxTools, UiSandboxToolsConfig,
};
pub use screen::{
    AnimChannel, AuditLevel, Clipping, Copying, DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS, DrawKey, Heard, HoldsScreen,
    ImeAsked, InspectScreen, InspectedNode, Instancing, Landing, LayoutFinding, LayoutFindingKind, LayoutSeverity,
    LayoutShift, LayoutShiftKind, Marking, Meshing, MetricsAsked, NodeVisibility, Ordering, Orders, Outcome, Pasting,
    Picturing, Placing, PopupDismiss, Prepared, Programming, RowPlaces, Rows, SandboxAction, SandboxInput,
    SandboxInputApplied, Sandboxable, Screen, ScreenDriver, ScreenInspected, Shaping, Target, TextPlacing, TextStats,
    Texting, Texturing, Tipping, Turned, UiInvariantError, Uniforming, Viewport, Whitening, assert_disabled_inert,
    assert_focus_shown, assert_interactive_hover, assert_lands, assert_no_layout_shift, assert_popup_dismisses,
    assert_screen_clean, check_disabled_inert, check_focus_shown, check_interactive_hover, check_lands,
    check_no_layout_shift, check_popup_dismisses, check_screen_clean,
};
pub use style::{
    Alignment, Border, Cycle, Distribute, Easing, Edges, Gap, Length, MAX_SPRING_STEP_SECONDS, Motion, MotionPolicy,
    Overflow, Placed, SelfAlign, Shadow, Space, Spring, Style, Track, Transition, composite_over, contrast_ratio,
    lerp_colour, perceptual_distance, relative_luminance, rgb, rgba,
};
pub use svg::{SvgId, SvgSource};
pub use table::{Dragging, Focus, Made, Mark, Selection, Table};
pub use tree::{
    Composite, Element, ItemKey, KeyPath, MOST_DEPTH, Node, Segment, SourceSpan, Tree, TreeRefused, node_in_screen,
    section_axis, styled_in_screen, whole, windows,
};
#[doc(hidden)]
pub use tree::{Look, node_in_screen_sourced, node_sourced, same, styled_in_screen_sourced, styled_sourced};
pub use view::{
    Controls, EventData, Handed, Method, Subview, SubviewNode, Took, View, ended, handed, output, plain, take_in,
    unmatched,
};
pub use viewport::{
    ActiveViewport, DEFAULT_MAX_VIEWPORT_PIXELS, LogicalViewportSize, OffscreenViewport, PendingViewport,
    ViewportAction, ViewportPixels, ViewportReply,
};
pub use widget::{
    Anchor, Arrange, Axis, Capsule, Draws, Inside, Jump, Keeps, Laid, Layer, Lines, MarkDraw, Offer, Offered, Opens,
    Quad, Reads, Sample, Selected, Selects, ShadowDraw, Side, Slices, Span, Stand, Stateless, TextDraw, Tip, Widget,
};

/// What a screen's code names: the tree, the stock widgets, the style, the screen, and what its markup and its
/// controls are written as.
pub mod prelude {
    pub use crate::widgets::{
        Bar, Button, Column, Enter, Fill, Flow, Grid, Image, Keeps, LightboxAction, LightboxFitMode, LightboxItem,
        LightboxState, Modal, Picture, PictureFit, Popup, Region, RopeText, Row, Scroll, Scrollbar, ScrubField,
        Selectable, Slider, Stack, Svg, Tab, Tabs, Text, TextInput, Texture, Toggle, Tooltip, Trigger, ViewportTexture,
    };
    pub use crate::{
        Alignment, AnimChannel, Border, CallArea, Called, Controls, Cycle, DefaultWith, Distribute, DragSource,
        DropTarget, Easing, Edges, EventData, Gap, Inside, ItemKey, Key, KeyCode, KeyPath, Length, Motion,
        MotionPolicy, Node, Overflow, Part, Payload, PinConfig, PinName, Pinned, Placed, Raised, Raises, Resize, Rope,
        Rows, Screen, Segment, Selects, SelfAlign, Shadow, Shaping, Shortcut, ShortcutBinding, ShortcutConflict,
        ShortcutMap, ShortcutModifiers, ShortcutStyle, Side, Space, Spring, Str, Style, Subview, SubviewNode,
        SvgSource, Target, Track, Transition, Tree, Unfocus, Unpin, View, Viewport, rgb, rgba, text,
    };
}

/// What [`screen!`] and [`handles!`] name, so a screen's crate need not.
#[doc(hidden)]
pub mod __private {
    pub use crate::drag::Lent;
    pub use crate::input::{CarryTag, Erased, erase_raised};
    pub use crate::literal::{Literal, Template};
    pub use crate::tree::next_slot_token;
    pub use crate::view::{EventArg, assert_handed};
    pub use aethereal_actor::{
        Answer, Answered, Anyone, Carries, Fault, Handles, On, Path, Prepare, ProtocolRef, Receives, Slept, Speaks,
        Takes, Turn, Watched,
    };
    pub use aethereal_math::Vec2;
    pub use aethereal_render::Renderer;
    pub use aethereal_render::frame::Shaped;
    pub use aethereal_render::inspect::{DescribeEntry, EntryDescribed};
    pub use aethereal_render::instances::Instanced;
    pub use aethereal_render::mark::Marked;
    pub use aethereal_render::mesh::Meshed;
    pub use aethereal_render::placement::Placed;
    pub use aethereal_render::program::Programmed;
    pub use aethereal_render::text::{FontMetrics, TextMade, TextPlaced};
    pub use aethereal_render::texture::Textured;
    pub use aethereal_render::uniforms::Uniformed;
    pub use aethereal_window::{AllowIme, Copied, Hearer, ImeAllowed, Keyed, Pasted, Pointed, Windows};
}

/// A screen's `Handles`: what the library handles, `Prepare`, the pointer and the keys its list reaches, the answer to
/// each of its asks with the ask's context, the end of a tooltip's sleep with the tooltip and its hover, the clipboard's
/// answers to a paste and a copy with the widget that asked, the size a
/// screen that places it as a child mails it and that it lost focus, a drag another actor dropped on it, and the answer, taken or refused, to
/// one it dropped on another, one kind with its outcome; then each of `$own`, what the screen handles of its own. An
/// actor block writes it from `#[actor(with(aethereal_ui::screen))]`, of the kinds its own handlers take, in order
/// (ADR-0059).
#[macro_export]
macro_rules! handles {
    ($($own:ty),* $(,)?) => {
        $crate::__private::Watched<$crate::Turned, (
            $crate::__private::On<$crate::__private::Prepare>,
            $crate::__private::Pointed,
            $crate::__private::Keyed,
            $crate::__private::Answer<$crate::__private::Shaped, $crate::Shaping>,
            $crate::__private::Answer<$crate::__private::Meshed, $crate::Meshing>,
            $crate::__private::Answer<$crate::__private::Programmed, $crate::Programming>,
            $crate::__private::Answer<$crate::__private::Uniformed, $crate::Uniforming>,
            $crate::__private::Answer<$crate::__private::Textured, $crate::Texturing>,
            $crate::__private::Answer<$crate::__private::Marked, $crate::Marking>,
            $crate::__private::Answer<$crate::__private::FontMetrics, $crate::MetricsAsked>,
            $crate::__private::Answer<$crate::__private::Instanced, $crate::Instancing>,
            $crate::__private::Answer<$crate::__private::Placed, $crate::Placing>,
            $crate::__private::Answer<$crate::__private::TextMade, $crate::Texting>,
            $crate::__private::Answer<$crate::__private::TextPlaced, $crate::TextPlacing>,
            $crate::__private::Answer<$crate::__private::ImeAllowed, $crate::ImeAsked>,
            $crate::__private::Answer<$crate::__private::Slept, $crate::Tipping>,
            $crate::__private::Answer<$crate::__private::Pasted, $crate::Pasting>,
            $crate::__private::Answer<$crate::__private::Copied, $crate::Copying>,
            $crate::Resize,
            $crate::Unfocus,
            $crate::Dropped,
            $crate::DropAnswered,
            $crate::__private::DescribeEntry,
            $crate::InspectScreen,
            $crate::SandboxInput,
            $($own,)*
        )>
    };
}

/// A screen's `Depends`: the roots the library reaches by typed path, the renderer, which makes and draws what the
/// screen shows, and the windows, whose input method it stops; then each of `$own`, the types the screen's event
/// methods and its `key` reach by typed path of their own, none of the renderer's or the windows' trees (ADR-0059). An
/// actor block writes it from `#[actor(with(aethereal_ui::screen), depends(…))]`, of the types its `depends` names.
#[macro_export]
macro_rules! depends {
    ($($own:ty),* $(,)?) => {
        ($crate::__private::Renderer, $crate::__private::Windows, $($own,)*)
    };
}

/// Writes a screen's handlers of what is the library's, for the screen `$screen`, whose [`Screen`] is in its `$field`:
/// its `Prepare`, which builds the tree with its [`View`], when the screen wants it ([`Screen::wants_view`]), and hands
/// it to the screen with its [`Controls::HOTKEYS`], once it has said whether it takes every key
/// ([`Controls::takes_every_key`]); the pointer and the keys its list reaches, whose raised events call its methods
/// through [`View::on`] and whose keys left over call [`Controls::key`], after which its view is built again for the
/// next input to reach; each answer the library's asks bring; the end of each tooltip's sleep; the clipboard's answers,
/// which paste into the widget that asked, or cut its selection, and call its methods with what that raises; the size a
/// screen that places it as a child mails it, which it lays out to as a root screen lays out to its window's, and that
/// it lost focus, which clears its focus and calls its methods with the `blur` that raises; and a drag dropped on it by
/// another actor, which raises its target's drop as a drop of its own does and is answered once, taken or refused, and
/// the answer to one it dropped, whose outcome raises its source's `drop_accepted` or `drop_outside`. A screen's markup
/// compiles into a call of it.
#[macro_export]
macro_rules! screen {
    ($screen:ty, $field:ident) => {
        impl $crate::__private::Receives<$crate::__private::On<$crate::__private::Prepare>> for $screen {
            fn handle(
                &mut self,
                _: $crate::__private::Prepare,
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let every = <Self as $crate::Controls>::takes_every_key(self);
                self.$field.take_keys(every);
                let hotkeys = <Self as $crate::Controls>::HOTKEYS;
                let prepared = if self.$field.wants_view() {
                    let tree = <Self as $crate::View>::view(self);
                    self.$field.prepare_at(tree, hotkeys, turn.now())
                } else {
                    self.$field.prepare_last_at(hotkeys, turn.now())
                };

                prepared.orders.send(turn)
            }
        }

        impl $crate::HoldsScreen for $screen {
            fn screen_mut(&mut self) -> &mut $crate::Screen {
                &mut self.$field
            }
        }

        impl $crate::__private::Takes<$crate::__private::Pointed> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::__private::Pointed> for $screen {
            type Answers = ();
        }

        impl $crate::__private::Handles<$crate::__private::Pointed> for $screen {
            type Returns = ();

            fn handle(
                &mut self,
                pointed: $crate::__private::Pointed,
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let heard = self.$field.pointed(pointed, turn.me().id(), turn.now());
                $crate::screen!(@take $field, self, heard, turn)
            }
        }

        impl $crate::__private::Takes<$crate::__private::Keyed> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::__private::Keyed> for $screen {
            type Answers = ();
        }

        impl $crate::__private::Handles<$crate::__private::Keyed> for $screen {
            type Returns = ();

            fn handle(
                &mut self,
                keyed: $crate::__private::Keyed,
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let heard = self.$field.keyed(keyed, <Self as $crate::Controls>::FIRST);
                $crate::screen!(@take $field, self, heard, turn)
            }
        }

        impl $crate::__private::Receives<$crate::__private::Answer<$crate::__private::FontMetrics, $crate::MetricsAsked>>
            for $screen
        {
            fn handle(
                &mut self,
                (answered, asked): ($crate::__private::Answered<$crate::__private::FontMetrics>, $crate::MetricsAsked),
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let orders = self.$field.metrics(answered, asked, |blob| turn.read(blob));
                orders.send(turn)
            }
        }

        $crate::screen!(@answer $screen, $field, Shaped, Shaping, shaped);
        $crate::screen!(@answer $screen, $field, Meshed, Meshing, meshed);
        $crate::screen!(@answer $screen, $field, Programmed, Programming, programmed);
        $crate::screen!(@answer $screen, $field, Uniformed, Uniforming, uniformed);
        $crate::screen!(@answer $screen, $field, Textured, Texturing, textured);
        $crate::screen!(@answer $screen, $field, Marked, Marking, marked);
        $crate::screen!(@answer $screen, $field, Instanced, Instancing, instanced);
        $crate::screen!(@answer $screen, $field, Placed, Placing, placed);
        $crate::screen!(@answer $screen, $field, TextMade, Texting, text_made);
        $crate::screen!(@answer $screen, $field, TextPlaced, TextPlacing, text_placed);
        $crate::screen!(@answer $screen, $field, ImeAllowed, ImeAsked, ime_answered);
        impl $crate::__private::Receives<$crate::__private::Answer<$crate::__private::Slept, $crate::Tipping>>
            for $screen
        {
            fn handle(
                &mut self,
                (answered, tipping): ($crate::__private::Answered<$crate::__private::Slept>, $crate::Tipping),
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                if let $crate::Tipping::ActorTimer { token } = tipping {
                    return <Self as $crate::Controls>::timer(self, turn, token, answered);
                }
                self.$field.slept_at(answered, tipping, turn.now()).send(turn)
            }
        }

        impl $crate::__private::Receives<$crate::__private::Answer<$crate::__private::Pasted, $crate::Pasting>>
            for $screen
        {
            fn handle(
                &mut self,
                (answered, pasting): ($crate::__private::Answered<$crate::__private::Pasted>, $crate::Pasting),
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let heard = self.$field.pasted(answered, pasting, |blob| turn.read(blob));
                $crate::screen!(@take $field, self, heard, turn)
            }
        }

        impl $crate::__private::Receives<$crate::__private::Answer<$crate::__private::Copied, $crate::Copying>>
            for $screen
        {
            fn handle(
                &mut self,
                (answered, copying): ($crate::__private::Answered<$crate::__private::Copied>, $crate::Copying),
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let heard = self.$field.copied(answered, copying);
                $crate::screen!(@take $field, self, heard, turn)
            }
        }

        impl $crate::__private::Takes<$crate::Resize> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::Resize> for $screen {
            type Answers = ();
        }

        impl $crate::__private::Handles<$crate::Resize> for $screen {
            type Returns = ();

            fn handle(
                &mut self,
                resize: $crate::Resize,
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                self.$field.resize(resize.viewport).send(turn)?;
                <Self as $crate::Controls>::resized(self, turn)
            }
        }

        impl $crate::__private::Takes<$crate::__private::DescribeEntry> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::__private::DescribeEntry> for $screen {
            type Answers = ($crate::__private::EntryDescribed,);
        }

        impl $crate::__private::Handles<$crate::__private::DescribeEntry> for $screen {
            type Returns = $crate::__private::EntryDescribed;

            fn handle(
                &mut self,
                describe: $crate::__private::DescribeEntry,
                _turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<$crate::__private::EntryDescribed, $crate::__private::Fault> {
                ::core::result::Result::Ok(self.$field.describe_entry(describe.entry))
            }
        }

        impl $crate::__private::Takes<$crate::InspectScreen> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::InspectScreen> for $screen {
            type Answers = ($crate::ScreenInspected,);
        }

        impl $crate::__private::Handles<$crate::InspectScreen> for $screen {
            type Returns = $crate::ScreenInspected;

            fn handle(
                &mut self,
                inspect: $crate::InspectScreen,
                _turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<$crate::ScreenInspected, $crate::__private::Fault> {
                ::core::result::Result::Ok(self.$field.inspect(&inspect))
            }
        }

        impl $crate::__private::Takes<$crate::SandboxInput> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::SandboxInput> for $screen {
            type Answers = ($crate::SandboxInputApplied,);
        }

        impl $crate::__private::Handles<$crate::SandboxInput> for $screen {
            type Returns = $crate::SandboxInputApplied;

            fn handle(
                &mut self,
                input: $crate::SandboxInput,
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<$crate::SandboxInputApplied, $crate::__private::Fault> {
                let me = turn.me().protocol::<$crate::__private::Hearer>();
                let (applied, steps) = self.$field.sandbox_input(
                    input,
                    <Self as $crate::Controls>::FIRST,
                    me,
                    turn.now(),
                );
                for heard in steps {
                    $crate::screen!(@take_one $field, self, heard, turn)?;
                }

                ::core::result::Result::Ok(applied)
            }
        }

        impl $crate::__private::Takes<$crate::Unfocus> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::Unfocus> for $screen {
            type Answers = ();
        }

        impl $crate::__private::Handles<$crate::Unfocus> for $screen {
            type Returns = ();

            fn handle(
                &mut self,
                _: $crate::Unfocus,
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let heard = self.$field.clear_focus();
                $crate::screen!(@take $field, self, heard, turn)
            }
        }

        impl $crate::__private::Takes<$crate::Dropped> for $screen {
            type From = $crate::__private::Speaks<($crate::DropAnswered,)>;
        }

        impl $crate::__private::Carries<$crate::Dropped> for $screen {
            type Answers = ();
        }

        impl $crate::__private::Handles<$crate::Dropped> for $screen {
            type Returns = ();

            fn handle(
                &mut self,
                dropped: $crate::Dropped,
                turn: &mut $crate::__private::Turn<'_, Self, $crate::__private::Speaks<($crate::DropAnswered,)>>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let payload = dropped.payload.payload(|blob| turn.read(blob));
                match self.$field.dropped(dropped.entry, &payload) {
                    $crate::Landing::Taken(heard) => {
                        dropped.answer_source(turn, $crate::DropOutcome::Accepted)?;
                        $crate::screen!(@take $field, self, heard, turn)
                    }
                    $crate::Landing::Refused => dropped.answer_source(turn, $crate::DropOutcome::Refused),
                }
            }
        }

        impl $crate::__private::Takes<$crate::DropAnswered> for $screen {
            type From = $crate::__private::Anyone;
        }

        impl $crate::__private::Carries<$crate::DropAnswered> for $screen {
            type Answers = ();
        }

        impl $crate::__private::Handles<$crate::DropAnswered> for $screen {
            type Returns = ();

            fn handle(
                &mut self,
                answered: $crate::DropAnswered,
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                let payload = answered.payload.payload(|blob| turn.read(blob));
                let heard = self.$field.answered(&answered.source, payload, answered.outcome);
                $crate::screen!(@take $field, self, heard, turn)
            }
        }
    };
    (@take_one $field:ident, $this:ident, $heard:ident, $turn:ident) => {{
        let mut $heard = $heard;
        if $heard.copies_selection() {
            $this.$field.building_selection();
            let built = <Self as $crate::View>::view($this);
            $this.$field.copy_selection(&built, &mut $heard);
        }
        let took = $crate::take_in($this, $heard, $turn)?;
        if took == $crate::Took::Called {
            let tree = <Self as $crate::View>::view($this);
            $this.$field.rebuilt(tree);
        }

        ::core::result::Result::<(), $crate::__private::Fault>::Ok(())
    }};
    (@take $field:ident, $this:ident, $heard:ident, $turn:ident) => {{
        $crate::screen!(@take_one $field, $this, $heard, $turn)
    }};
    (@answer $screen:ty, $field:ident, $answer:ident, $context:ident, $method:ident) => {
        impl $crate::__private::Receives<$crate::__private::Answer<$crate::__private::$answer, $crate::$context>>
            for $screen
        {
            fn handle(
                &mut self,
                (answered, context): ($crate::__private::Answered<$crate::__private::$answer>, $crate::$context),
                turn: &mut $crate::__private::Turn<'_, Self>,
            ) -> ::core::result::Result<(), $crate::__private::Fault> {
                self.$field.$method(answered, context).send(turn)
            }
        }
    };
}
