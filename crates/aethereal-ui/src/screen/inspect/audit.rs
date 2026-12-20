//! Laid-out tree projection and deterministic UX/layout auditor for [`Screen::inspect`].

use super::dispatch::{HitTarget, collect_hit_targets};
use super::{
    InspectScreen, InspectedNode, LayoutFinding, LayoutFindingKind, LayoutSeverity, NodeVisibility, ScreenInspected,
};
use crate::screen::{Last, Screen, collect_descendant_text};
use crate::table::Focus;
use crate::tree::{KeyPath, Node};
use crate::widget::{Laid, Span};
use aethereal_data::{Str, text};
use aethereal_math::Rect2;
use aethereal_render::draw_list::Pointer;
use std::collections::HashSet;

const VIEWPORT_OVERFLOW_TOLERANCE_PIXELS: f32 = 1.0;
const CLIP_OVERFLOW_TOLERANCE_PIXELS: f32 = 2.0;
const MIN_HIT_TARGET_PIXELS: f32 = 16.0;
const HAIRLINE_HANDLE_PIXELS: f32 = 4.0;
const RESIZE_HANDLE_MAX_THICKNESS_PIXELS: f32 = 8.0;
const SPLITTER_MIN_LENGTH_PIXELS: f32 = 48.0;
const EDGE_PROXIMITY_PIXELS: f32 = 1.0;
const OVERLAP_RATIO_THRESHOLD: f32 = 0.25;
const MIN_OVERLAP_EXTENT_PIXELS: f32 = 4.0;
const MAX_NODE_TEXT_CHARS: usize = 96;

/// Builds a [`ScreenInspected`] snapshot and deterministic UX/layout findings from `screen`.
pub fn inspect_screen(screen: &Screen, request: &InspectScreen) -> ScreenInspected {
    let viewport_rect = screen.viewport.rect();
    let viewport_width = rect_width(viewport_rect);
    let viewport_height = rect_height(viewport_rect);
    let focused_path = match screen.table.focus() {
        Focus::Nowhere => None,
        Focus::On(path) => Some(path.format_str()),
    };

    let Last::Built(tree) = &screen.unkept.last else {
        return ScreenInspected {
            viewport_width,
            viewport_height,
            ui_scale: screen.ui_scale,
            focused_path,
            node_count: 0,
            nodes: Vec::new(),
            findings: Vec::new(),
        };
    };

    let mut scroll_paths: HashSet<Str> = HashSet::new();
    for (path, laid) in &screen.unkept.placed {
        let tracked_cull = screen.unkept.culls.contains_key(path);
        let active_bar = laid.bar != Span::WHOLE;
        if tracked_cull || active_bar {
            scroll_paths.insert(path.format_str());
        }
    }

    let mut nodes = Vec::new();
    let mut findings = Vec::new();
    let focus_filter = request.focus_path.as_deref();

    for (path, laid) in &screen.unkept.placed {
        let Some(node) = tree.find(path) else {
            continue;
        };

        let path_str = path.format_str();
        let in_focus = matches_focus(path_str.as_str(), focus_filter);
        let is_scroll = scroll_paths.contains(&path_str);
        let inside_scroll = has_scroll_ancestor(path_str.as_str(), &scroll_paths);

        let state = screen.table.held(path, node.widget().state_kind()).unwrap_or_default();
        let interactive = node.widget().pointer(state) != Pointer::Ignores;
        let visible = laid.rect.intersection(laid.clip);
        let visibility = classify_visibility(laid.rect, visible);
        let node_text = extract_node_text(node);

        if in_focus {
            audit_node(
                &path_str,
                node,
                laid,
                visible,
                interactive,
                inside_scroll,
                viewport_width,
                viewport_height,
                &mut findings,
            );
        }

        let include_node = in_focus && (request.include_non_interactive || interactive);
        if include_node {
            nodes.push(InspectedNode {
                path: path_str,
                name: node.name().map(Str::from_static),
                text: node_text,
                rect: laid.rect,
                visible,
                visibility,
                interactive,
                is_scroll,
            });
        }
    }

    let targets = collect_hit_targets(screen);
    audit_overlapping_hits(&targets, viewport_width, viewport_height, focus_filter, &mut findings);

    let node_count = u32::try_from(screen.unkept.placed.len()).unwrap_or(u32::MAX);

    ScreenInspected {
        viewport_width,
        viewport_height,
        ui_scale: screen.ui_scale,
        focused_path,
        node_count,
        nodes,
        findings,
    }
}

#[allow(clippy::too_many_arguments, reason = "internal per-node layout audit helper")]
fn audit_node(
    path: &Str,
    node: &Node,
    laid: &Laid,
    visible: Rect2,
    interactive: bool,
    in_scroll: bool,
    viewport_width: f32,
    viewport_height: f32,
    findings: &mut Vec<LayoutFinding>,
) {
    let width = rect_width(laid.rect);
    let height = rect_height(laid.rect);
    let non_zero = width > 0.0 && height > 0.0;

    if interactive && (width < 1.0 || height < 1.0) {
        findings.push(LayoutFinding {
            kind: LayoutFindingKind::ZeroSizeInteractive,
            severity: LayoutSeverity::Error,
            path: path.clone(),
            other_path: None,
            rect: laid.rect,
            detail: text!("interactive widget laid out at {:.0}x{:.0} pixels", width, height),
        });
        return;
    }

    if !non_zero {
        return;
    }

    let vis_width = rect_width(visible);
    let vis_height = rect_height(visible);
    let is_visible = vis_width > 0.0 && vis_height > 0.0;
    let is_leaf_or_interactive = interactive || node.children().is_empty();

    if !in_scroll {
        check_viewport_overflow(path, laid.rect, viewport_width, viewport_height, findings);
    }

    if !in_scroll && is_visible && is_leaf_or_interactive {
        let clipped_x = width - vis_width;
        let clipped_y = height - vis_height;
        let clips_box = clipped_x > CLIP_OVERFLOW_TOLERANCE_PIXELS || clipped_y > CLIP_OVERFLOW_TOLERANCE_PIXELS;
        if clips_box {
            findings.push(LayoutFinding {
                kind: LayoutFindingKind::ClippedContent,
                severity: LayoutSeverity::Warning,
                path: path.clone(),
                other_path: None,
                rect: laid.rect,
                detail: text!(
                    "clipped by parent ({:.0}x{:.0} laid out, {:.0}x{:.0} visible)",
                    width,
                    height,
                    vis_width,
                    vis_height,
                ),
            });
        }
    }

    let min_side = width.min(height);
    let not_hairline = width >= HAIRLINE_HANDLE_PIXELS && height >= HAIRLINE_HANDLE_PIXELS;
    let is_handle = is_edge_or_splitter_handle(laid.rect, viewport_width, viewport_height);
    if interactive && is_visible && not_hairline && !is_handle && min_side < MIN_HIT_TARGET_PIXELS {
        findings.push(LayoutFinding {
            kind: LayoutFindingKind::SmallHitTarget,
            severity: LayoutSeverity::Warning,
            path: path.clone(),
            other_path: None,
            rect: laid.rect,
            detail: text!("interactive target is {:.0}x{:.0} pixels (below 16px minimum)", width, height),
        });
    }
}

fn check_viewport_overflow(
    path: &Str,
    rect: Rect2,
    viewport_width: f32,
    viewport_height: f32,
    findings: &mut Vec<LayoutFinding>,
) {
    let over_right = rect.max.x - viewport_width;
    let over_bottom = rect.max.y - viewport_height;
    let over_left = -rect.min.x;
    let over_top = -rect.min.y;

    let overflows = over_right > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS
        || over_bottom > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS
        || over_left > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS
        || over_top > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS;
    if !overflows {
        return;
    }

    let detail = if over_right > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS {
        text!("extends {:.0}px past viewport right edge ({:.0} > {:.0})", over_right, rect.max.x, viewport_width)
    } else if over_bottom > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS {
        text!("extends {:.0}px past viewport bottom edge ({:.0} > {:.0})", over_bottom, rect.max.y, viewport_height,)
    } else if over_left > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS {
        text!("extends {:.0}px past viewport left edge ({:.0} < 0)", over_left, rect.min.x)
    } else {
        text!("extends {:.0}px past viewport top edge ({:.0} < 0)", over_top, rect.min.y)
    };

    findings.push(LayoutFinding {
        kind: LayoutFindingKind::ViewportOverflow,
        severity: LayoutSeverity::Error,
        path: path.clone(),
        other_path: None,
        rect,
        detail,
    });
}

fn is_edge_or_splitter_handle(rect: Rect2, viewport_width: f32, viewport_height: f32) -> bool {
    let width = rect_width(rect);
    let height = rect_height(rect);
    let thin = width.min(height);
    let long = width.max(height);
    if thin > RESIZE_HANDLE_MAX_THICKNESS_PIXELS {
        return false;
    }

    let flush_edge = rect.min.x <= EDGE_PROXIMITY_PIXELS
        || rect.min.y <= EDGE_PROXIMITY_PIXELS
        || rect.max.x >= viewport_width - EDGE_PROXIMITY_PIXELS
        || rect.max.y >= viewport_height - EDGE_PROXIMITY_PIXELS;

    flush_edge || long >= SPLITTER_MIN_LENGTH_PIXELS
}

fn audit_overlapping_hits(
    targets: &[HitTarget],
    viewport_width: f32,
    viewport_height: f32,
    focus_filter: Option<&str>,
    findings: &mut Vec<LayoutFinding>,
) {
    let mut layer_hits: Vec<&HitTarget> = Vec::new();
    for target in targets {
        if target.is_backdrop {
            check_layer_overlaps(&layer_hits, focus_filter, findings);
            layer_hits.clear();
            continue;
        }
        let is_handle = is_edge_or_splitter_handle(target.screen_rect, viewport_width, viewport_height);
        if target.blocks_pointer && !is_empty(target.screen_rect) && !is_handle {
            layer_hits.push(target);
        }
    }

    check_layer_overlaps(&layer_hits, focus_filter, findings);
}

fn check_layer_overlaps(hits: &[&HitTarget], focus_filter: Option<&str>, findings: &mut Vec<LayoutFinding>) {
    for (first_idx, first) in hits.iter().enumerate() {
        for second in hits.iter().skip(first_idx + 1) {
            let related =
                is_ancestor_or_same(&first.path, &second.path) || is_ancestor_or_same(&second.path, &first.path);
            if related {
                continue;
            }

            let in_scope = matches_focus(first.path_str.as_str(), focus_filter)
                || matches_focus(second.path_str.as_str(), focus_filter);
            if !in_scope {
                continue;
            }

            let overlap = first.screen_rect.intersection(second.screen_rect);
            let overlap_w = rect_width(overlap);
            let overlap_h = rect_height(overlap);
            let enough_extent = overlap_w > MIN_OVERLAP_EXTENT_PIXELS && overlap_h > MIN_OVERLAP_EXTENT_PIXELS;
            if !enough_extent {
                continue;
            }

            let overlap_area = overlap_w * overlap_h;
            let min_area = rect_area(first.screen_rect).min(rect_area(second.screen_rect));
            let significant = min_area > 0.0 && (overlap_area / min_area) > OVERLAP_RATIO_THRESHOLD;
            if !significant {
                continue;
            }

            findings.push(LayoutFinding {
                kind: LayoutFindingKind::OverlappingInteractive,
                severity: LayoutSeverity::Error,
                path: second.path_str.clone(),
                other_path: Some(first.path_str.clone()),
                rect: overlap,
                detail: text!(
                    "interactive hit overlaps {} by {:.0}x{:.0} pixels",
                    first.path_str.as_str(),
                    overlap_w,
                    overlap_h,
                ),
            });
        }
    }
}

fn extract_node_text(node: &Node) -> Str {
    let raw = node.widget().read();
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        return Str::copy_str(trimmed);
    }

    if !node.children().is_empty() {
        return collect_descendant_text(node, MAX_NODE_TEXT_CHARS);
    }

    Str::empty()
}

fn matches_focus(path: &str, focus_filter: Option<&str>) -> bool {
    let Some(prefix) = focus_filter else {
        return true;
    };
    if path == prefix {
        return true;
    }

    path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}

fn has_scroll_ancestor(path: &str, scroll_paths: &HashSet<Str>) -> bool {
    let mut cursor = path;
    while let Some((parent, _)) = cursor.rsplit_once('/') {
        if scroll_paths.contains(parent) {
            return true;
        }
        cursor = parent;
    }

    false
}

fn is_ancestor_or_same(ancestor: &KeyPath, candidate: &KeyPath) -> bool {
    let anc = ancestor.segments();
    let cand = candidate.segments();
    let fits = anc.len() <= cand.len();
    fits && cand[..anc.len()] == *anc
}

fn classify_visibility(rect: Rect2, visible: Rect2) -> NodeVisibility {
    let width = rect_width(rect);
    let height = rect_height(rect);
    let non_zero = width > 0.0 && height > 0.0;
    if !non_zero {
        return NodeVisibility::Full;
    }

    if is_empty(visible) {
        return NodeVisibility::Offscreen;
    }

    let dx = width - rect_width(visible);
    let dy = height - rect_height(visible);
    let clipped = dx > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS || dy > VIEWPORT_OVERFLOW_TOLERANCE_PIXELS;
    if clipped {
        return NodeVisibility::Clipped;
    }

    NodeVisibility::Full
}

fn rect_width(rect: Rect2) -> f32 {
    (rect.max.x - rect.min.x).max(0.0)
}

fn rect_height(rect: Rect2) -> f32 {
    (rect.max.y - rect.min.y).max(0.0)
}

fn rect_area(rect: Rect2) -> f32 {
    rect_width(rect) * rect_height(rect)
}

fn is_empty(rect: Rect2) -> bool {
    rect_width(rect) <= 0.0 || rect_height(rect) <= 0.0
}
