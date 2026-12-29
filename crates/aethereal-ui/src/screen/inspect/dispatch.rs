//! Hit-box resolution and synthetic input dispatch for [`Screen::sandbox_input`].

use super::audit::extract_node_text;
use super::{SandboxAction, SandboxInput, SandboxInputApplied};
use crate::input::First;
use crate::screen::input::Heard;
use crate::screen::keys::Role;
use crate::screen::{Last, Listed, Screen};
use crate::table::Focus;
use crate::tree::KeyPath;
use aethereal_actor::{ProtocolRef, Time};
use aethereal_data::Str;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::{Clip, Entry, Pointer};
use aethereal_window::{Button as MouseButton, Cursor, Hearer, KeyEvent, Over, PointerEvent};

/// One resolved hit-test target in screen-pixel coordinates from the screen's most recent draw list.
#[derive(Debug, Clone)]
pub struct HitTarget {
    pub entry: u32,
    pub path: KeyPath,
    pub path_str: Str,
    pub screen_rect: Rect2,
    pub moved: Vec2,
    pub is_backdrop: bool,
    pub is_hover_bridge: bool,
    pub blocks_pointer: bool,
    pub cursor: Cursor,
}

/// Collects every active hit-test entry in back-to-front draw order with scroll shifts and clip intersections applied.
pub fn collect_hit_targets(screen: &Screen) -> Vec<HitTarget> {
    let viewport = screen.viewport.rect();
    let mut origin = Vec2::ZERO;
    let mut clip = viewport;
    let mut shift_stack: Vec<(Vec2, Rect2)> = Vec::new();
    let mut targets = Vec::new();

    for (index, ((entry, listed), moved)) in screen.listed.iter().zip(&screen.listing).zip(&screen.moved).enumerate() {
        match (entry, listed) {
            (Entry::Shift { origin: shift_origin, clip: shift_clip }, Listed::Shift) => {
                shift_stack.push((origin, clip));
                let next_clip = match shift_clip {
                    Clip::Whole => clip,
                    Clip::To(rect) => clip.intersection(offset_rect(*rect, origin)),
                };
                origin += *shift_origin;
                clip = next_clip;
            }
            (Entry::Unshift, Listed::Unshift) => {
                if let Some((prev_origin, prev_clip)) = shift_stack.pop() {
                    origin = prev_origin;
                    clip = prev_clip;
                }
            }
            (Entry::Hit { rect, pointer, .. }, _) => {
                let screen_rect = offset_rect(*rect, origin).intersection(clip);
                if let Some(target) = hit_target_of(index, listed, pointer, screen_rect, *moved) {
                    targets.push(target);
                }
            }
            _ => {}
        }
    }

    targets
}

/// Converts a hit draw-list entry into a resolved [`HitTarget`], skipping non-hit or ignored entries.
fn hit_target_of(
    index: usize,
    listed: &Listed,
    pointer: &Pointer,
    screen_rect: Rect2,
    moved: Vec2,
) -> Option<HitTarget> {
    let entry = u32::try_from(index).ok()?;
    match listed {
        Listed::Hit(path) => {
            if *pointer == Pointer::Ignores {
                return None;
            }
            let cursor = match pointer {
                Pointer::Blocks(cursor) | Pointer::Passes(cursor) => cursor.clone(),
                Pointer::Presses | Pointer::Ignores => Cursor::Default,
            };
            Some(HitTarget {
                entry,
                path: path.clone(),
                path_str: path.format_str(),
                screen_rect,
                moved,
                is_backdrop: false,
                is_hover_bridge: false,
                blocks_pointer: matches!(pointer, Pointer::Blocks(_)),
                cursor,
            })
        }
        Listed::HoverBridge(path) => Some(HitTarget {
            entry,
            path: path.clone(),
            path_str: path.format_str(),
            screen_rect,
            moved,
            is_backdrop: false,
            is_hover_bridge: true,
            blocks_pointer: false,
            cursor: Cursor::Default,
        }),
        Listed::Backdrop(path) => Some(HitTarget {
            entry,
            path: path.clone(),
            path_str: path.format_str(),
            screen_rect,
            moved,
            is_backdrop: true,
            is_hover_bridge: false,
            blocks_pointer: true,
            cursor: Cursor::Default,
        }),
        Listed::Dismiss => Some(HitTarget {
            entry,
            path: KeyPath::of(&[]),
            path_str: Str::from_static("dismiss"),
            screen_rect,
            moved,
            is_backdrop: true,
            is_hover_bridge: false,
            blocks_pointer: false,
            cursor: Cursor::Default,
        }),
        Listed::Keys(_) | Listed::Draw(_) | Listed::Call(_) | Listed::Child(_) | Listed::Shift | Listed::Unshift => {
            None
        }
    }
}

/// Applies one synthetic [`SandboxInput`] against `screen`, returning the inspection summary and raised input turns.
pub fn apply_sandbox_input(
    screen: &mut Screen,
    input: SandboxInput,
    first: &[First],
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    match input.action {
        SandboxAction::ClickAt { at } => apply_click_at(screen, at, me, now),
        SandboxAction::ClickPath { path } => apply_click_path(screen, &path, me, now),
        SandboxAction::HoverPath { path } => apply_hover_path(screen, &path, me, now),
        SandboxAction::ClickLabel { text } => apply_click_label(screen, &text, me, now),
        SandboxAction::HoverLabel { text } => apply_hover_label(screen, &text, me, now),
        SandboxAction::HoverAt { at } => apply_hover_at(screen, at, me, now),
        SandboxAction::Drag { from, to, steps } => apply_drag(screen, from, to, steps, me, now),
        SandboxAction::WheelAt { at, delta } => apply_wheel_at(screen, at, delta, me, now),
        SandboxAction::Key { code, key } => apply_key(screen, code, key, first),
        SandboxAction::TypeText { text } => apply_text(screen, text, first),
    }
}

fn leave_previous_hits(
    screen: &mut Screen,
    keep_entry: Option<u32>,
    me: ProtocolRef<Hearer>,
    now: Time,
    steps: &mut Vec<Heard>,
) {
    let previous = screen.reached.clone();
    for path in previous {
        let Some(old_entry) = screen.hit_entry(&path) else {
            continue;
        };
        if keep_entry == Some(old_entry) {
            continue;
        }
        steps.push(screen.pointed_entry(old_entry, PointerEvent::PointerLeft, me.id(), now));
    }
    let previous_bridges = screen.unkept.hover_intent.reached_bridges().to_vec();
    for path in previous_bridges {
        let Some(old_entry) = screen.bridge_entry(&path) else {
            continue;
        };
        if keep_entry == Some(old_entry) {
            continue;
        }
        steps.push(screen.pointed_entry(old_entry, PointerEvent::PointerLeft, me.id(), now));
    }
}

fn apply_click_at(
    screen: &mut Screen,
    at: Vec2,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let targets = collect_hit_targets(screen);
    let me_id = me.id();
    let Some(target) = top_hit_at(&targets, at) else {
        let mut steps = Vec::new();
        leave_previous_hits(screen, None, me, now, &mut steps);
        return (unapplied_result(screen), steps);
    };

    let local = at - target.moved;
    let entry = target.entry;
    let hit_path = target.path_str.clone();
    let over = if target.is_backdrop {
        Over::Nothing
    } else {
        Over::Entry { actor: me, entry, x: local.x, y: local.y }
    };

    let mut steps = Vec::with_capacity(5);
    leave_previous_hits(screen, Some(entry), me, now, &mut steps);
    steps.push(screen.pointed_entry(entry, PointerEvent::PointerEntered, me_id, now));
    let down = PointerEvent::PointerDown { x: local.x, y: local.y, button: MouseButton::Main };
    steps.push(screen.pointed_entry(entry, down, me_id, now));
    let up = PointerEvent::PointerUp { x: local.x, y: local.y, button: MouseButton::Main, over };
    steps.push(screen.pointed_entry(entry, up, me_id, now));

    let applied = SandboxInputApplied {
        hit_path: Some(hit_path),
        hit_point: Some(at),
        focused_path: focused_path_of(screen),
        applied: true,
        raised_events: count_raised_events(&steps),
    };

    (applied, steps)
}

fn find_visible_hit_by_path<'a>(targets: &'a [HitTarget], path: &Str) -> Option<&'a HitTarget> {
    targets.iter().rev().find(|target| {
        let matches_path = !target.is_backdrop && !target.is_hover_bridge && target.path_str == *path;
        let visible = !is_empty_rect(target.screen_rect);
        matches_path && visible
    })
}

fn target_center(target: &HitTarget) -> Vec2 {
    (target.screen_rect.min + target.screen_rect.max) * 0.5
}

fn apply_click_path(
    screen: &mut Screen,
    path: &Str,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let targets = collect_hit_targets(screen);
    let Some(target) = find_visible_hit_by_path(&targets, path) else {
        return (unapplied_result(screen), Vec::new());
    };

    apply_click_at(screen, target_center(target), me, now)
}

fn apply_hover_path(
    screen: &mut Screen,
    path: &Str,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let targets = collect_hit_targets(screen);
    let Some(target) = find_visible_hit_by_path(&targets, path) else {
        return (unapplied_result(screen), Vec::new());
    };

    apply_hover_at(screen, target_center(target), me, now)
}

fn find_visible_hit_by_label(screen: &Screen, label: &Str) -> Option<Vec2> {
    let needle = label.as_str().trim();
    if needle.is_empty() {
        return None;
    }
    let Last::Built(tree) = &screen.unkept.last else {
        return None;
    };

    let targets = collect_hit_targets(screen);
    let mut fallback: Option<Vec2> = None;
    let mut direct: Option<Vec2> = None;

    for target in &targets {
        if target.is_backdrop || target.is_hover_bridge || is_empty_rect(target.screen_rect) {
            continue;
        }
        let Some(node) = tree.find(&target.path) else {
            continue;
        };
        if node.widget().disabled() {
            continue;
        }
        let matches_name = node.name().is_some_and(|name| name.trim() == needle);
        let matches_text = extract_node_text(node).as_str().trim() == needle;
        if !matches_name && !matches_text {
            continue;
        }

        let center = target_center(target);
        fallback = Some(center);
        let directly_hittable = top_hit_at(&targets, center).is_some_and(|top| top.entry == target.entry);
        if directly_hittable && direct.is_none() {
            direct = Some(center);
        }
    }

    direct.or(fallback)
}

fn apply_click_label(
    screen: &mut Screen,
    label: &Str,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let Some(center) = find_visible_hit_by_label(screen, label) else {
        return (unapplied_result(screen), Vec::new());
    };

    apply_click_at(screen, center, me, now)
}

fn apply_hover_label(
    screen: &mut Screen,
    label: &Str,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let Some(center) = find_visible_hit_by_label(screen, label) else {
        return (unapplied_result(screen), Vec::new());
    };

    apply_hover_at(screen, center, me, now)
}

fn apply_drag(
    screen: &mut Screen,
    from: Vec2,
    to: Vec2,
    steps: Option<u32>,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let targets = collect_hit_targets(screen);
    let me_id = me.id();
    let Some(target) = top_hit_at(&targets, from) else {
        let mut heard = Vec::new();
        leave_previous_hits(screen, None, me, now, &mut heard);
        return (unapplied_result(screen), heard);
    };

    let move_count = steps.unwrap_or(4).clamp(1, 32);
    let entry = target.entry;
    let hit_path = target.path_str.clone();
    let moved = target.moved;
    let start_local = from - moved;
    let end_local = to - moved;

    let mut heard = Vec::with_capacity(usize::try_from(move_count).unwrap_or(4) + 5);
    leave_previous_hits(screen, Some(entry), me, now, &mut heard);
    heard.push(screen.pointed_entry(entry, PointerEvent::PointerEntered, me_id, now));
    let down = PointerEvent::PointerDown { x: start_local.x, y: start_local.y, button: MouseButton::Main };
    heard.push(screen.pointed_entry(entry, down, me_id, now));

    let denom = f32::from(u16::try_from(move_count).unwrap_or(1));
    for step_index in 1..=move_count {
        let frac = f32::from(u16::try_from(step_index).unwrap_or(1)) / denom;
        let point = from + (to - from) * frac;
        let local = point - moved;
        let moved_event = PointerEvent::PointerMoved { x: local.x, y: local.y };
        heard.push(screen.pointed_entry(entry, moved_event, me_id, now));
    }

    let over = match top_hit_at(&targets, to) {
        Some(end_target) if !end_target.is_backdrop => {
            let over_local = to - end_target.moved;
            Over::Entry { actor: me, entry: end_target.entry, x: over_local.x, y: over_local.y }
        }
        _ => Over::Nothing,
    };
    let up = PointerEvent::PointerUp { x: end_local.x, y: end_local.y, button: MouseButton::Main, over };
    heard.push(screen.pointed_entry(entry, up, me_id, now));

    let applied = SandboxInputApplied {
        hit_path: Some(hit_path),
        hit_point: Some(to),
        focused_path: focused_path_of(screen),
        applied: true,
        raised_events: count_raised_events(&heard),
    };

    (applied, heard)
}

fn apply_hover_at(
    screen: &mut Screen,
    at: Vec2,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let targets = collect_hit_targets(screen);
    let me_id = me.id();
    let Some(target) = top_hover_hit_at(&targets, at) else {
        let mut steps = Vec::new();
        leave_previous_hits(screen, None, me, now, &mut steps);
        return (unapplied_result(screen), steps);
    };

    let local = at - target.moved;
    let entry = target.entry;
    let hit_path = target.path_str.clone();

    let mut steps = Vec::with_capacity(4);
    leave_previous_hits(screen, Some(entry), me, now, &mut steps);
    steps.push(screen.pointed_entry(entry, PointerEvent::PointerEntered, me_id, now));
    steps.push(screen.pointed_entry(entry, PointerEvent::PointerMoved { x: local.x, y: local.y }, me_id, now));

    let applied = SandboxInputApplied {
        hit_path: Some(hit_path),
        hit_point: Some(at),
        focused_path: focused_path_of(screen),
        applied: true,
        raised_events: count_raised_events(&steps),
    };

    (applied, steps)
}

fn apply_wheel_at(
    screen: &mut Screen,
    at: Vec2,
    delta: Vec2,
    me: ProtocolRef<Hearer>,
    now: Time,
) -> (SandboxInputApplied, Vec<Heard>) {
    let targets = collect_hit_targets(screen);
    let stacked = stacked_hits_at(&targets, at);
    if stacked.is_empty() {
        return (unapplied_result(screen), Vec::new());
    }

    let me_id = me.id();
    let top_path = stacked[0].path_str.clone();
    let mut steps = Vec::with_capacity(stacked.len());

    for target in stacked {
        let local = at - target.moved;
        let event = PointerEvent::Wheel { x: local.x, y: local.y, delta_x: delta.x, delta_y: delta.y };
        let step = screen.pointed_entry(target.entry, event, me_id, now);
        let handled = step.wheel_consumed() || !step.raised.is_empty();
        steps.push(step);
        if handled {
            break;
        }
    }

    let applied = SandboxInputApplied {
        hit_path: Some(top_path),
        hit_point: Some(at),
        focused_path: focused_path_of(screen),
        applied: true,
        raised_events: count_raised_events(&steps),
    };

    (applied, steps)
}

fn apply_key(screen: &mut Screen, code: Str, key: Str, first: &[First]) -> (SandboxInputApplied, Vec<Heard>) {
    let Some(entry) = screen_keys_entry(screen) else {
        return (unapplied_result(screen), Vec::new());
    };

    let down = KeyEvent::KeyDown { code: code.clone(), key: key.clone(), repeat: false };
    let up = KeyEvent::KeyUp { code, key };
    let down_step = screen.keyed_entry(entry, down, first);
    let up_step = screen.keyed_entry(entry, up, first);
    let steps = vec![down_step, up_step];

    let applied = SandboxInputApplied {
        hit_path: None,
        hit_point: None,
        focused_path: focused_path_of(screen),
        applied: true,
        raised_events: count_raised_events(&steps),
    };

    (applied, steps)
}

fn apply_text(screen: &mut Screen, text: Str, first: &[First]) -> (SandboxInputApplied, Vec<Heard>) {
    let Some(entry) = screen_keys_entry(screen) else {
        return (unapplied_result(screen), Vec::new());
    };

    screen.typed = super::super::Typed::Focus;
    let step = screen.keyed_entry(entry, KeyEvent::Text { text }, first);
    let raised_events = u32::try_from(step.raised.len()).unwrap_or(u32::MAX);
    let applied = SandboxInputApplied {
        hit_path: None,
        hit_point: None,
        focused_path: focused_path_of(screen),
        applied: true,
        raised_events,
    };

    (applied, vec![step])
}

/// Returns the top-most non-bridge hit target whose screen-space rectangle contains `at`.
pub fn top_hit_at(targets: &[HitTarget], at: Vec2) -> Option<&HitTarget> {
    targets.iter().rev().find(|target| !target.is_hover_bridge && rect_contains(target.screen_rect, at))
}

/// Returns the top-most hit target (including pass-through hover bridges) whose screen-space rectangle contains `at`.
fn top_hover_hit_at(targets: &[HitTarget], at: Vec2) -> Option<&HitTarget> {
    targets.iter().rev().find(|target| rect_contains(target.screen_rect, at))
}

fn stacked_hits_at(targets: &[HitTarget], at: Vec2) -> Vec<&HitTarget> {
    let mut stacked = Vec::new();
    for target in targets.iter().rev() {
        if target.is_hover_bridge || !rect_contains(target.screen_rect, at) {
            continue;
        }
        if target.is_backdrop {
            break;
        }
        stacked.push(target);
    }

    stacked
}

fn screen_keys_entry(screen: &Screen) -> Option<u32> {
    screen
        .listing
        .iter()
        .position(|listed| *listed == Listed::Keys(Role::Screen))
        .and_then(|index| u32::try_from(index).ok())
}

fn focused_path_of(screen: &Screen) -> Option<Str> {
    match screen.table.focus() {
        Focus::Nowhere => None,
        Focus::On(path) => Some(path.format_str()),
    }
}

fn unapplied_result(screen: &Screen) -> SandboxInputApplied {
    SandboxInputApplied {
        hit_path: None,
        hit_point: None,
        focused_path: focused_path_of(screen),
        applied: false,
        raised_events: 0,
    }
}

fn count_raised_events(steps: &[Heard]) -> u32 {
    let total: usize = steps.iter().map(|heard| heard.raised.len()).sum();
    u32::try_from(total).unwrap_or(u32::MAX)
}

fn offset_rect(rect: Rect2, offset: Vec2) -> Rect2 {
    Rect2 { min: rect.min + offset, max: rect.max + offset }
}

fn rect_contains(rect: Rect2, point: Vec2) -> bool {
    let in_x = point.x >= rect.min.x && point.x < rect.max.x;
    let in_y = point.y >= rect.min.y && point.y < rect.max.y;
    in_x && in_y
}

fn is_empty_rect(rect: Rect2) -> bool {
    let width = rect.max.x - rect.min.x;
    let height = rect.max.y - rect.min.y;
    width <= 0.0 || height <= 0.0
}
