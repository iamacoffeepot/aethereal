//! Interactive drag, rail-resize, and borderless window-chrome hit-strip widgets for `Desk`.

use super::{DragAction, ResizeAction, WindowChromeAction};
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_ui::{Arrange, Draws, Event, Input, Laid, Pointing, Quad, Raised, Raising, Sample, Style, Widget};
use aethereal_window::{Button as MouseButton, Cursor, ResizeDirection};

/// Interactive hover/drag state for [`GripHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.grip_state")]
pub enum GripState {
    #[default]
    Idle,
    Hovered,
    Dragging,
}

/// Tactile 3-dot drag handle along the rim of the floating Void card: drag to magnetically snap across the six
/// flex-grid anchors, double-click to reset to the centered/default anchor.
#[derive(Debug, Clone, PartialEq)]
pub struct GripHandle<E> {
    pub colour: Colour,
    pub hover_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for GripHandle<E> {
    type Event = E;
}

impl<E: Event> Widget for GripHandle<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &GripState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let col = match state {
            GripState::Idle => self.colour,
            GripState::Hovered | GripState::Dragging => self.hover_colour,
        };
        let cx = (laid.rect.min.x + laid.rect.max.x) * 0.5;
        let cy = (laid.rect.min.y + laid.rect.max.y) * 0.5;
        let dot = 1.25 * scale;
        let step_x = 6.5 * scale;
        for idx in [-1.0_f32, 0.0, 1.0] {
            let x = cx + idx * step_x;
            draws.quad(Quad {
                rect: Rect2 { min: Vec2::new(x - dot, cy - dot), max: Vec2::new(x + dot, cy + dot) },
                clip,
                colour: col,
                border_width: 0.0,
                border_colour: col,
                radius: dot,
                sample: Sample::Solid,
            });
        }
    }

    fn pointer(&self, _state: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::EwResize)
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
            }
            Pointing::Down { at, button: MouseButton::Main, presses } => {
                if presses >= 2 {
                    *state = GripState::Hovered;
                    input.raise(Raised::data(self.action, &DragAction::Reset));
                    return;
                }
                let pt = input.screen_logical(at);
                *state = GripState::Dragging;
                input.raise(Raised::data(self.action, &DragAction::Down(pt)));
            }
            Pointing::Moved { at } => {
                if *state == GripState::Dragging {
                    let pt = input.screen_logical(at);
                    input.raise(Raised::data(self.action, &DragAction::Move(pt)));
                }
            }
            Pointing::Up { at, button: MouseButton::Main, over } if *state == GripState::Dragging => {
                let pt = input.screen_logical(at);
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                input.raise(Raised::data(self.action, &DragAction::Up(pt)));
            }
            _ => {}
        }
    }
}

/// Interactive vertical edge resize handle for the docked Studio rail: drag left/right to widen or narrow the rail
/// (clamped to a minimum of `SIDEBAR_WIDTH_PIXELS`), or double-click to reset to default width.
#[derive(Debug, Clone, PartialEq)]
pub struct ResizeHandle<E> {
    pub colour: Colour,
    pub hover_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for ResizeHandle<E> {
    type Event = E;
}

impl<E: Event> Widget for ResizeHandle<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &GripState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let active = matches!(state, GripState::Hovered | GripState::Dragging);
        let col = if active {
            self.hover_colour
        } else {
            self.colour
        };
        let cx = (laid.rect.min.x + laid.rect.max.x) * 0.5;
        let half_w = if active {
            1.25 * scale
        } else {
            0.5 * scale
        };
        draws.quad(Quad {
            rect: Rect2 { min: Vec2::new(cx - half_w, laid.rect.min.y), max: Vec2::new(cx + half_w, laid.rect.max.y) },
            clip,
            colour: col,
            border_width: 0.0,
            border_colour: col,
            radius: 0.0,
            sample: Sample::Solid,
        });
    }

    fn pointer(&self, _state: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::EwResize)
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
            }
            Pointing::Down { at, button: MouseButton::Main, presses } => {
                if presses >= 2 {
                    *state = GripState::Hovered;
                    input.raise(Raised::data(self.action, &ResizeAction::Reset));
                    return;
                }
                let pt = input.screen_logical(at);
                *state = GripState::Dragging;
                input.raise(Raised::data(self.action, &ResizeAction::Down(pt.x)));
            }
            Pointing::Moved { at } => {
                if *state == GripState::Dragging {
                    let pt = input.screen_logical(at);
                    input.raise(Raised::data(self.action, &ResizeAction::Move(pt.x)));
                }
            }
            Pointing::Up { at, button: MouseButton::Main, over } if *state == GripState::Dragging => {
                let pt = input.screen_logical(at);
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                input.raise(Raised::data(self.action, &ResizeAction::Up(pt.x)));
            }
            _ => {}
        }
    }
}

/// Empty widget state for stateless window chrome hit strips.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.no_state")]
pub struct NoState;

/// Transparent interactive drag strip for the custom Studio titlebar: single-press hands off to native window drag,
/// double-click toggles maximized/windowed mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitlebarDrag<E> {
    pub action: E,
}

impl<E: Event> Raising for TitlebarDrag<E> {
    type Event = E;
}

impl<E: Event> Widget for TitlebarDrag<E> {
    type State = NoState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &NoState, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &NoState) -> Pointer {
        Pointer::Blocks(Cursor::Default)
    }

    fn pointed(&self, _: &mut NoState, pointing: Pointing, input: &mut Input<'_, '_>) {
        if let Pointing::Down { button: MouseButton::Main, presses, .. } = pointing {
            if presses >= 2 {
                input.raise(Raised::data(self.action, &WindowChromeAction::ToggleMaximize));
            } else {
                input.raise(Raised::data(self.action, &WindowChromeAction::Drag));
            }
        }
    }
}

/// Perimeter hit zone for native border/corner resizing of the borderless Studio window, also painting its crisp
/// 1px architectural outer rim without placing a solid overlay across the window interior.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowResizeEdge<E> {
    pub direction: ResizeDirection,
    pub rim_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for WindowResizeEdge<E> {
    type Event = E;
}

impl<E: Event> Widget for WindowResizeEdge<E> {
    type State = NoState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &NoState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let rim = laid.scale.max(1.0);
        let r = laid.rect;
        let mut paint = |rect: Rect2| {
            draws.quad(Quad {
                rect,
                clip: laid.clip,
                colour: self.rim_colour,
                border_width: 0.0,
                border_colour: self.rim_colour,
                radius: 0.0,
                sample: Sample::Solid,
            });
        };
        match self.direction {
            ResizeDirection::North => paint(Rect2 { min: r.min, max: Vec2::new(r.max.x, r.min.y + rim) }),
            ResizeDirection::South => paint(Rect2 { min: Vec2::new(r.min.x, r.max.y - rim), max: r.max }),
            ResizeDirection::West => paint(Rect2 { min: r.min, max: Vec2::new(r.min.x + rim, r.max.y) }),
            ResizeDirection::East => paint(Rect2 { min: Vec2::new(r.max.x - rim, r.min.y), max: r.max }),
            ResizeDirection::NorthWest => {
                paint(Rect2 { min: r.min, max: Vec2::new(r.max.x, r.min.y + rim) });
                paint(Rect2 { min: r.min, max: Vec2::new(r.min.x + rim, r.max.y) });
            }
            ResizeDirection::NorthEast => {
                paint(Rect2 { min: r.min, max: Vec2::new(r.max.x, r.min.y + rim) });
                paint(Rect2 { min: Vec2::new(r.max.x - rim, r.min.y), max: r.max });
            }
            ResizeDirection::SouthWest => {
                paint(Rect2 { min: Vec2::new(r.min.x, r.max.y - rim), max: r.max });
                paint(Rect2 { min: r.min, max: Vec2::new(r.min.x + rim, r.max.y) });
            }
            ResizeDirection::SouthEast => {
                paint(Rect2 { min: Vec2::new(r.min.x, r.max.y - rim), max: r.max });
                paint(Rect2 { min: Vec2::new(r.max.x - rim, r.min.y), max: r.max });
            }
        }
    }

    fn pointer(&self, _: &NoState) -> Pointer {
        let cursor = match self.direction {
            ResizeDirection::North | ResizeDirection::South => Cursor::NsResize,
            ResizeDirection::East | ResizeDirection::West => Cursor::EwResize,
            ResizeDirection::NorthWest | ResizeDirection::SouthEast => Cursor::NwseResize,
            ResizeDirection::NorthEast | ResizeDirection::SouthWest => Cursor::NeswResize,
        };
        Pointer::Blocks(cursor)
    }

    fn pointed(&self, _: &mut NoState, pointing: Pointing, input: &mut Input<'_, '_>) {
        if let Pointing::Down { button: MouseButton::Main, .. } = pointing {
            input.raise(Raised::data(self.action, &WindowChromeAction::Resize(self.direction)));
        }
    }
}

/// Interactive drag-strip handle for repositioning the floating Void-mode Studio Drawer anywhere on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawerDragHandle<E> {
    pub colour: Colour,
    pub hover_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for DrawerDragHandle<E> {
    type Event = E;
}

impl<E: Event> Widget for DrawerDragHandle<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &GripState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let col = match state {
            GripState::Idle => self.colour,
            GripState::Hovered | GripState::Dragging => self.hover_colour,
        };
        let cx = (laid.rect.min.x + laid.rect.max.x) * 0.5;
        let cy = (laid.rect.min.y + laid.rect.max.y) * 0.5;
        let dot = 1.2 * scale;
        let step_x = 5.5 * scale;
        for idx in [-1.0_f32, 0.0, 1.0] {
            let x = cx + idx * step_x;
            draws.quad(Quad {
                rect: Rect2 { min: Vec2::new(x - dot, cy - dot), max: Vec2::new(x + dot, cy + dot) },
                clip,
                colour: col,
                border_width: 0.0,
                border_colour: col,
                radius: dot,
                sample: Sample::Solid,
            });
        }
    }

    fn pointer(&self, _: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
            }
            Pointing::Down { at, button: MouseButton::Main, presses } => {
                if presses >= 2 {
                    *state = GripState::Hovered;
                    input.raise(Raised::data(self.action, &DragAction::Reset));
                    return;
                }
                let pt = input.screen_logical(at);
                *state = GripState::Dragging;
                input.raise(Raised::data(self.action, &DragAction::Down(pt)));
            }
            Pointing::Moved { at } => {
                if *state == GripState::Dragging {
                    let pt = input.screen_logical(at);
                    input.raise(Raised::data(self.action, &DragAction::Move(pt)));
                }
            }
            Pointing::Up { at, button: MouseButton::Main, over } if *state == GripState::Dragging => {
                let pt = input.screen_logical(at);
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                input.raise(Raised::data(self.action, &DragAction::Up(pt)));
            }
            _ => {}
        }
    }
}
