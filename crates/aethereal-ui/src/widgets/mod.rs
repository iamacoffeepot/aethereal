//! The stock widgets (ADR-0056: Stock widgets): the containers `Row`, `Column`, `Grid`, and `Stack`; the content
//! `Text`, `Rich`, `Image`, `Picture`, `Svg`, and `Bar`; and the interaction `Button`, `Scroll`, `TextInput`, `Selectable`, `Toggle`, `Slider`, `Tabs` with
//! its `Tab`, and `Popup` and `Tooltip`, whose content draws in their screen's top layer. Each is a primitive written as a program's own would be, and a screen brings them in with the prelude.

mod bar;
mod button;
mod containers;
mod image;
mod lightbox;
mod modal;
mod picture;
mod popup;
mod press;
mod rich;
mod scroll;
mod scrub;
mod selectable;
mod slider;
mod svg;
mod tabs;
mod text;
mod text_input;
mod toggle;
mod tooltip;
mod viewport;

pub use crate::widget::Keeps;
pub use bar::{Bar, Fill};
pub use button::Button;
pub use containers::{Column, Grid, Row, Stack};
pub use image::{Image, Region, Texture};
pub use lightbox::{
    CanvasDrag, LIGHTBOX_MAX_PAN_PIXELS, LIGHTBOX_MAX_ZOOM, LIGHTBOX_MIN_ZOOM, LIGHTBOX_MODAL_KEYS,
    LIGHTBOX_PAN_EPSILON_PIXELS, LIGHTBOX_ZOOM_EPSILON, LIGHTBOX_ZOOM_STEP_FACTOR, LightboxAction, LightboxButton,
    LightboxCanvas, LightboxCanvasState, LightboxFitMode, LightboxFrame, LightboxItem, LightboxLayer, LightboxState,
    clamp_pan_to_stage, clamp_zoom, displayed_size, max_pan_extent, sanitize_pan,
};
pub use modal::Modal;
pub use picture::{Picture, PictureFit};
pub use popup::{Opened, Popped, Popup, Trigger};
pub use press::{Press, ring};
pub use rich::{AtLink, Flow, Link, Reading, Rich};
pub use scroll::{Drag, Scroll, Scrollbar, Scrolling};
pub use scrub::{ScrubField, ScrubMode, Scrubbing};
pub use selectable::{SELECTION_STRENGTH, Selectable};
pub use slider::{Slider, Sliding};
pub use svg::Svg;
pub use tabs::{Header, Tab, Tabbing, Tabs};
pub use text::{RopeText, Text};
pub use text_input::{Along, Composing, Editing, Enter, TextInput};
pub use toggle::Toggle;
pub use tooltip::{DELAY, Tooltip};
pub use viewport::ViewportTexture;
