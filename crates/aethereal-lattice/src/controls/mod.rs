//! Controls the design system draws (ADR-0060), each laid out by the widget library and drawing into the box it was
//! given (ADR-0056: Your own widgets):
//!
//! - primitives no stock widget draws: [`Tint`], a box filled with its style's colour that the pointer passes through,
//!   where a style's background would block the pointer from what is beneath; [`Grip`], a seam a drag moves along
//!   either axis; [`StatusIcon`], a small [`Shape`] marking a status, which [`pulse`]s while what it marks is under
//!   way; [`TabButton`], a tab lit while it is open;
//!   [`MeterBar`], a fraction filled against a [`Budget`]; [`Spinner`], a self-animating circular loading indicator;
//!   and [`paint`], which draws the [`Fill`]s a primitive works
//!   out;
//! - themed chrome, written in markup: buttons, chips, tags, inputs, a grip bar, a tooltip, and rules, each taking the
//!   [`Palette`](crate::palette::Palette) and, where it is pressed, a [`Tone`];
//! - semantic actions, structural layout, and communication controls: [`ActionButton`], [`IconButton`], [`HeaderBar`],
//!   [`ListRow`], [`InlineAlert`], and [`HoverCard`];
//! - the rows a panel is built from, written in markup: a section's header, a labelled toggle and slider, a name and its
//!   value, and a disclosure;
//! - parts (ADR-0056: Parts), with state of their own: [`ConfirmButton`], a danger button that asks before it acts;
//!   [`Dropdown`], a menu of options; [`TagEditor`], a list of tags with its suggestions and an inline input; and
//!   and [`Lightbox`], a modal zoom-and-pan picture viewer with deck stepping.

mod action;
mod checkbox;
mod chrome;
mod color_picker;
mod combobox;
mod confirm;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod driving;
mod dropdown;
mod feedback;
mod grip;
mod icon;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod kit_tests;
mod lightbox;
mod menu;
mod meter;
mod modal;
mod number;
mod popover;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod power_tests;
mod rows;
mod segmented;
mod spinner;
mod split_pane;
mod structure;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod studio_tests;
mod tab;
mod tag_editor;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod toast;
mod tone;
mod tree;

pub use action::{ActionButton, ActionRole, ActionState, IconButton};
pub use checkbox::Checkbox;
pub use chrome::{
    ChipButton, ChromeButton, GripBar, InlineTagInput, InputBox, PrimaryButton, RuleH, RuleV, TagBadge, TagChip,
    TooltipBox, input_box_field,
};
pub use color_picker::{
    ColorAlphaBar, ColorDragging, ColorHueBar, ColorPicker, ColorPickerState, ColorPlane, ColorPresets, ColorSwatch,
    ColorSwatchPicker, Hsva, colour_to_hsv, colour_to_srgb_bytes, format_hex_colour, hsv_to_colour, parse_hex_colour,
};
pub use combobox::{
    Combobox, ComboboxEntries, ComboboxEntry, ComboboxState, CommandEntries, CommandEntry, CommandPalette,
    CommandPaletteState, DEFAULT_MAX_VISIBLE_RESULTS, ListNav, SearchInput, filter_commands, filter_entries,
    fuzzy_score,
};
pub use confirm::{ConfirmButton, ConfirmButtonProps, Confirmed};
pub use dropdown::{Choice, Chosen, Dropdown, Options};
pub use feedback::{AlertTone, HoverCard, InlineAlert};
pub use grip::{Grip, Gripping};
pub use icon::{Shape, StatusIcon, pulse};
pub use lightbox::{Lightbox, LightboxAction, LightboxFitMode, LightboxItem, LightboxState};
pub use menu::{ActionMenu, ContextMenu, MenuChosen, MenuItemSpec, MenuItems};
pub use meter::{Budget, MeterBar};
pub use modal::{Modal, ModalAction, ModalDialog};
pub use number::{NumberField, Vec2Field, Vec3Field};
pub use popover::{ModalSurface, PopoverSurface};
pub use rows::{Disclosure, KeyValueRow, LabeledSlider, LabeledToggle, SectionHeader};
pub use segmented::{SegmentItem, SegmentItems, SegmentedControl};
pub use spinner::{SPINNER_PERIOD_MILLIS, Spinner, SpinnerSize};
pub use split_pane::{
    SPLITTER_THICKNESS_PIXELS, SplitCollapse, SplitDrag, SplitPane, SplitterHandle, Splitting, clamp_split_ratio,
};
pub use structure::{HeaderBar, ListRow};
pub use tab::TabButton;
pub use tag_editor::{TagEditor, TagEditorOut, TagEditorProps, TagSuggestion, tag_key};
pub use toast::{
    DEFAULT_MAX_QUEUED_TOASTS, DEFAULT_MAX_VISIBLE_TOASTS, DEFAULT_TOAST_DURATION_MILLIS, ToastItem, ToastQueue,
    ToastStack, ToastTone,
};
pub use tone::Tone;
pub use tree::{
    TREE_INDENT_PIXELS, TREE_ROW_HEIGHT_PIXELS, TreeItem, TreeNavKey, TreeNavOutcome, TreeRow, TreeSelect, TreeView,
    tree_navigate, tree_scroll_style,
};

use aethereal_math::Rect2;
use aethereal_render::text::Colour;
use aethereal_ui::{Arrange, Draws, Laid, Quad, Sample, Stateless, Style, Widget};

/// One box a primitive fills, in the window's pixels, and its colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub area: Rect2,
    pub colour: Colour,
}

/// Its box filled with its style's colour, over its style's background, the pointer passing through to what is
/// beneath where its style fills nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tint;

impl Widget for Tint {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        paint(draws, [Fill { area: laid.rect, colour: style.colour }], laid.clip);
    }
}

/// Draws each of `fills` as a square-cornered quad of its colour, cut to `clip`.
pub fn paint(draws: &mut Draws<'_, '_>, fills: impl IntoIterator<Item = Fill>, clip: Rect2) {
    for Fill { area, colour } in fills {
        draws.quad(Quad {
            rect: area,
            clip,
            colour,
            border_width: 0.0,
            border_colour: colour,
            radius: 0.0,
            sample: Sample::Solid,
        });
    }
}
