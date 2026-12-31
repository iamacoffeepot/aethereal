//! Laid-out tree projection and deterministic UX/layout auditor for [`Screen::inspect`].

use super::dispatch::{HitTarget, collect_hit_targets};
use super::{
    InspectScreen, InspectedNode, LayoutFinding, LayoutFindingKind, LayoutSeverity, NodeVisibility, ScreenInspected,
};
use crate::screen::popups::{self, Stands, Surface, Touch};
use crate::screen::resolve_node_source;
use crate::screen::{Last, Screen, collect_descendant_text, flat_of};
use crate::style::{composite_over, contrast_ratio, perceptual_distance};
use crate::table::Focus;
use crate::tree::{Flat, KeyPath, Node, Shape};
use crate::widget::{Arrange, Laid, Span};
use aethereal_data::{Str, text};
use aethereal_math::Rect2;
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use std::collections::{HashMap, HashSet};

const VIEWPORT_OVERFLOW_TOLERANCE_PIXELS: f32 = 1.0;
const CLIP_OVERFLOW_TOLERANCE_PIXELS: f32 = 2.0;
const PARENT_OVERFLOW_TOLERANCE_PIXELS: f32 = 2.0;
const MAX_COLLAPSED_TEXT_PREVIEW_CHARS: usize = 32;
const MIN_HIT_TARGET_PIXELS: f32 = 16.0;
const HAIRLINE_HANDLE_PIXELS: f32 = 4.0;
const RESIZE_HANDLE_MAX_THICKNESS_PIXELS: f32 = 8.0;
const SPLITTER_MIN_LENGTH_PIXELS: f32 = 48.0;
const EDGE_PROXIMITY_PIXELS: f32 = 1.0;
const OVERLAP_RATIO_THRESHOLD: f32 = 0.25;
const MIN_OVERLAP_EXTENT_PIXELS: f32 = 4.0;
const MAX_NODE_TEXT_CHARS: usize = 96;
const OPAQUE_SURFACE_ALPHA_MIN: f32 = 0.5;
const LOW_CONTRAST_ERROR_RATIO: f32 = 2.2;
const LOW_CONTRAST_WARNING_RATIO: f32 = 3.0;
const POPUP_FILL_ERROR_DELTA: f32 = 0.03;
const POPUP_FILL_WARNING_DELTA: f32 = 0.025;
const POPUP_BORDER_WIDTH_MIN_PIXELS: f32 = 0.5;
const POPUP_BORDER_ALPHA_MIN: f32 = 0.15;
const POPUP_BORDER_DELTA_MIN: f32 = 0.06;
const POPUP_SURFACE_CHILD_COVERAGE: f32 = 0.8;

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
        let is_scroll_widget =
            tree.find(path).is_some_and(|node| matches!(node.widget().arrange(), Arrange::Scroll(_)));
        if tracked_cull || active_bar || is_scroll_widget {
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
        let interactive = !node.widget().disabled() && node.widget().pointer(state) != Pointer::Ignores;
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
            let source = resolve_node_source(tree, path, node);
            nodes.push(InspectedNode {
                path: path_str,
                name: node.name().map(Str::from_static),
                text: node_text,
                rect: laid.rect,
                visible,
                visibility,
                interactive,
                is_scroll,
                source,
            });
        }
    }

    let mut fresh = Shape::default();
    let mut stands_by_path: HashMap<KeyPath, Stands> = HashMap::new();
    if let Some(flat) = flat_of(tree, &screen.unkept.shape, &mut fresh) {
        let surfaces = popups::surfaces(&flat, &screen.table);
        for (item, surface) in flat.iter().zip(&surfaces) {
            stands_by_path.insert(item.path.clone(), surface.stands);
        }
        let top_roots = popups::tops(&flat, &surfaces);
        let effective_bg = resolve_effective_backgrounds(&flat, &top_roots);
        let effective_opacity = resolve_effective_opacities(&flat, &top_roots);
        audit_collapsed_text(screen, &flat, &surfaces, &effective_opacity, focus_filter, &mut findings);
        audit_parent_overflow(
            screen,
            &flat,
            &surfaces,
            &top_roots,
            &effective_opacity,
            &scroll_paths,
            focus_filter,
            &mut findings,
        );
        audit_text_contrast(screen, &flat, &surfaces, &effective_bg, focus_filter, &mut findings);
        audit_popup_surfaces(screen, &flat, &surfaces, &top_roots, &effective_bg, focus_filter, &mut findings);
    }

    let targets = collect_hit_targets(screen);
    audit_overlapping_hits(&targets, &stands_by_path, viewport_width, viewport_height, focus_filter, &mut findings);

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

fn is_full_viewport_scrim(rect: Rect2, viewport_width: f32, viewport_height: f32) -> bool {
    let tol = VIEWPORT_OVERFLOW_TOLERANCE_PIXELS * 2.0;
    rect_width(rect) >= viewport_width - tol && rect_height(rect) >= viewport_height - tol
}

fn audit_overlapping_hits(
    targets: &[HitTarget],
    stands_by_path: &HashMap<KeyPath, Stands>,
    viewport_width: f32,
    viewport_height: f32,
    focus_filter: Option<&str>,
    findings: &mut Vec<LayoutFinding>,
) {
    let mut layers: Vec<(Stands, u32, Vec<&HitTarget>)> = Vec::new();
    let mut base_stratum: u32 = 0;

    for target in targets {
        if target.is_backdrop {
            continue;
        }
        let is_handle = is_edge_or_splitter_handle(target.screen_rect, viewport_width, viewport_height);
        if !target.blocks_pointer || is_empty(target.screen_rect) || is_handle {
            continue;
        }
        let stands = stands_by_path.get(&target.path).copied().unwrap_or(Stands::Base);
        if stands == Stands::Base && is_full_viewport_scrim(target.screen_rect, viewport_width, viewport_height) {
            base_stratum = base_stratum.saturating_add(1);
            continue;
        }
        let stratum = if stands == Stands::Base {
            base_stratum
        } else {
            0
        };
        if let Some((_, _, hits)) = layers.iter_mut().find(|(layer, s, _)| *layer == stands && *s == stratum) {
            hits.push(target);
        } else {
            layers.push((stands, stratum, vec![target]));
        }
    }

    for (_, _, layer_hits) in &layers {
        check_layer_overlaps(layer_hits, focus_filter, findings);
    }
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

/// Extracts a widget node's trimmed label text, falling back to concatenated descendant text.
pub fn extract_node_text(node: &Node) -> Str {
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

fn resolve_effective_backgrounds(flat: &[Flat<'_>], top_roots: &[usize]) -> HashMap<KeyPath, Colour> {
    let top_set: HashSet<usize> = top_roots.iter().copied().collect();
    let mut backgrounds = vec![Colour::CLEAR; flat.len()];
    let mut by_path = HashMap::with_capacity(flat.len());

    for (index, item) in flat.iter().enumerate() {
        let own = item.node.style().background;
        let resolved = if index == 0 || top_set.contains(&index) {
            own
        } else {
            composite_over(own, backgrounds[index])
        };
        backgrounds[index] = resolved;
        by_path.insert(item.path.clone(), resolved);
        for &child in item.children {
            if !top_set.contains(&child) {
                backgrounds[child] = resolved;
            }
        }
    }

    by_path
}

fn resolve_effective_opacities(flat: &[Flat<'_>], top_roots: &[usize]) -> Vec<f32> {
    let top_set: HashSet<usize> = top_roots.iter().copied().collect();
    let mut opacities = vec![1.0_f32; flat.len()];

    for (index, item) in flat.iter().enumerate() {
        let own = item.node.style().opacity.clamp(0.0, 1.0);
        let resolved = if index == 0 || top_set.contains(&index) {
            own
        } else {
            opacities[index] * own
        };
        opacities[index] = resolved;
        for &child in item.children {
            if !top_set.contains(&child) {
                opacities[child] = resolved;
            }
        }
    }

    opacities
}

fn audit_collapsed_text(
    screen: &Screen,
    flat: &[Flat<'_>],
    surfaces: &[Surface],
    effective_opacity: &[f32],
    focus_filter: Option<&str>,
    findings: &mut Vec<LayoutFinding>,
) {
    for ((item, surface), &opacity) in flat.iter().zip(surfaces).zip(effective_opacity) {
        if surface.stands == Stands::Hidden || opacity <= 0.0 {
            continue;
        }
        let raw_text = item.node.widget().read();
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(laid) = screen.laid(item.path) else {
            continue;
        };
        if rect_width(laid.clip) < 1.0 || rect_height(laid.clip) < 1.0 {
            continue;
        }
        let width = rect_width(laid.rect);
        let height = rect_height(laid.rect);
        if width >= 1.0 && height >= 1.0 {
            continue;
        }
        let path_str = item.path.format_str();
        if !matches_focus(path_str.as_str(), focus_filter) {
            continue;
        }
        let preview = truncate_preview(trimmed, MAX_COLLAPSED_TEXT_PREVIEW_CHARS);
        findings.push(LayoutFinding {
            kind: LayoutFindingKind::CollapsedText,
            severity: LayoutSeverity::Warning,
            path: path_str,
            other_path: None,
            rect: laid.rect,
            detail: text!("visible text `{}` collapsed to {:.0}x{:.0} pixels", preview, width, height),
        });
    }
}

#[allow(clippy::too_many_arguments, reason = "internal tree-level parent overflow audit helper")]
fn audit_parent_overflow(
    screen: &Screen,
    flat: &[Flat<'_>],
    surfaces: &[Surface],
    top_roots: &[usize],
    effective_opacity: &[f32],
    scroll_paths: &HashSet<Str>,
    focus_filter: Option<&str>,
    findings: &mut Vec<LayoutFinding>,
) {
    let top_set: HashSet<usize> = top_roots.iter().copied().collect();

    for (parent_index, parent_item) in flat.iter().enumerate() {
        if surfaces[parent_index].stands == Stands::Hidden || effective_opacity[parent_index] <= 0.0 {
            continue;
        }
        if parent_item.children.is_empty() {
            continue;
        }
        let parent_path = parent_item.path.format_str();
        let parent_is_scroll =
            scroll_paths.contains(&parent_path) || has_scroll_ancestor(parent_path.as_str(), scroll_paths);
        if parent_is_scroll {
            continue;
        }
        let Some(parent_laid) = screen.laid(parent_item.path) else {
            continue;
        };
        if is_empty(parent_laid.rect) {
            continue;
        }

        for &child_index in parent_item.children {
            if top_set.contains(&child_index) {
                continue;
            }
            if surfaces[child_index].stands == Stands::Hidden || effective_opacity[child_index] <= 0.0 {
                continue;
            }
            let child_item = &flat[child_index];
            let Some(child_laid) = screen.laid(child_item.path) else {
                continue;
            };
            if is_empty(child_laid.rect) {
                continue;
            }
            let child_path = child_item.path.format_str();
            if !matches_focus(child_path.as_str(), focus_filter) {
                continue;
            }

            let over_right = child_laid.rect.max.x - parent_laid.rect.max.x;
            let over_bottom = child_laid.rect.max.y - parent_laid.rect.max.y;
            let over_left = parent_laid.rect.min.x - child_laid.rect.min.x;
            let over_top = parent_laid.rect.min.y - child_laid.rect.min.y;
            let overflows = over_right > PARENT_OVERFLOW_TOLERANCE_PIXELS
                || over_bottom > PARENT_OVERFLOW_TOLERANCE_PIXELS
                || over_left > PARENT_OVERFLOW_TOLERANCE_PIXELS
                || over_top > PARENT_OVERFLOW_TOLERANCE_PIXELS;
            if !overflows {
                continue;
            }

            let detail = if over_right > PARENT_OVERFLOW_TOLERANCE_PIXELS {
                text!(
                    "extends {:.0}px past parent right edge ({:.0} > {:.0})",
                    over_right,
                    child_laid.rect.max.x,
                    parent_laid.rect.max.x,
                )
            } else if over_bottom > PARENT_OVERFLOW_TOLERANCE_PIXELS {
                text!(
                    "extends {:.0}px past parent bottom edge ({:.0} > {:.0})",
                    over_bottom,
                    child_laid.rect.max.y,
                    parent_laid.rect.max.y,
                )
            } else if over_left > PARENT_OVERFLOW_TOLERANCE_PIXELS {
                text!(
                    "extends {:.0}px past parent left edge ({:.0} < {:.0})",
                    over_left,
                    child_laid.rect.min.x,
                    parent_laid.rect.min.x,
                )
            } else {
                text!(
                    "extends {:.0}px past parent top edge ({:.0} < {:.0})",
                    over_top,
                    child_laid.rect.min.y,
                    parent_laid.rect.min.y,
                )
            };

            findings.push(LayoutFinding {
                kind: LayoutFindingKind::ParentOverflow,
                severity: LayoutSeverity::Error,
                path: child_path,
                other_path: Some(parent_path.clone()),
                rect: child_laid.rect,
                detail,
            });
        }
    }
}

fn truncate_preview(text_slice: &str, max_chars: usize) -> Str {
    let mut end = text_slice.len();
    for (count, (byte_idx, _)) in text_slice.char_indices().enumerate() {
        if count == max_chars {
            end = byte_idx;
            break;
        }
    }
    if end < text_slice.len() {
        return text!("{}…", &text_slice[..end]);
    }

    Str::copy_str(text_slice)
}

fn audit_text_contrast(
    screen: &Screen,
    flat: &[Flat<'_>],
    surfaces: &[Surface],
    effective_bg: &HashMap<KeyPath, Colour>,
    focus_filter: Option<&str>,
    findings: &mut Vec<LayoutFinding>,
) {
    for (item, surface) in flat.iter().zip(surfaces) {
        if surface.stands == Stands::Hidden {
            continue;
        }
        let raw_text = item.node.widget().read();
        if raw_text.trim().is_empty() {
            continue;
        }
        let Some(laid) = screen.laid(item.path) else {
            continue;
        };
        let visible = laid.rect.intersection(laid.clip);
        if is_empty(visible) {
            continue;
        }
        let path_str = item.path.format_str();
        if !matches_focus(path_str.as_str(), focus_filter) {
            continue;
        }
        let bg = effective_bg.get(item.path).copied().unwrap_or(Colour::CLEAR);
        if bg.alpha < OPAQUE_SURFACE_ALPHA_MIN {
            continue;
        }
        let fg_style = item.node.style().colour;
        if fg_style.alpha < OPAQUE_SURFACE_ALPHA_MIN {
            continue;
        }
        let fg = composite_over(fg_style, bg);
        let ratio = contrast_ratio(fg, bg);
        if ratio < LOW_CONTRAST_ERROR_RATIO {
            findings.push(LayoutFinding {
                kind: LayoutFindingKind::LowContrastText,
                severity: LayoutSeverity::Error,
                path: path_str,
                other_path: None,
                rect: visible,
                detail: text!("text contrast ratio {:.2}:1 is below {:.1}:1 minimum", ratio, LOW_CONTRAST_ERROR_RATIO),
            });
        } else if ratio < LOW_CONTRAST_WARNING_RATIO {
            findings.push(LayoutFinding {
                kind: LayoutFindingKind::LowContrastText,
                severity: LayoutSeverity::Warning,
                path: path_str,
                other_path: None,
                rect: visible,
                detail: text!(
                    "text contrast ratio {:.2}:1 is below {:.1}:1 UI target",
                    ratio,
                    LOW_CONTRAST_WARNING_RATIO
                ),
            });
        }
    }
}

fn audit_popup_surfaces(
    screen: &Screen,
    flat: &[Flat<'_>],
    surfaces: &[Surface],
    top_roots: &[usize],
    effective_bg: &HashMap<KeyPath, Colour>,
    focus_filter: Option<&str>,
    findings: &mut Vec<LayoutFinding>,
) {
    let mut base_surfaces: Vec<(Rect2, Colour)> = Vec::new();
    for (item, surface) in flat.iter().zip(surfaces) {
        if surface.stands != Stands::Base {
            continue;
        }
        let Some(laid) = screen.laid(item.path) else {
            continue;
        };
        let visible = laid.rect.intersection(laid.clip);
        if is_empty(visible) {
            continue;
        }
        if item.node.style().background.alpha >= OPAQUE_SURFACE_ALPHA_MIN {
            let resolved = effective_bg.get(item.path).copied().unwrap_or_else(|| item.node.style().background);
            base_surfaces.push((visible, resolved));
        }
    }

    for &root_idx in top_roots {
        if surfaces[root_idx].touch != Touch::Live {
            continue;
        }
        let item = &flat[root_idx];
        let path_str = item.path.format_str();
        if !matches_focus(path_str.as_str(), focus_filter) {
            continue;
        }
        let Some(laid) = screen.laid(item.path) else {
            continue;
        };
        let popup_rect = laid.rect.intersection(laid.clip);
        let popup_area = rect_area(popup_rect);
        if popup_area <= 0.0 {
            continue;
        }
        let Some(raw_beneath) = surface_beneath(&base_surfaces, popup_rect, popup_area) else {
            continue;
        };
        let mut beneath = raw_beneath;
        if let Some(scrim) = popup_scrim(flat, root_idx) {
            if scrim.alpha > 0.0 {
                beneath = composite_over(scrim, beneath);
            }
        }
        let surface_idx = resolve_popup_surface_index(screen, flat, root_idx, popup_area);
        let style = flat[surface_idx].node.style();
        let resolved_fill = composite_over(style.background, beneath);
        let fill_delta = perceptual_distance(resolved_fill, beneath);
        let border_colour = composite_over(style.border.colour, beneath);
        let border_visible = style.border.width >= POPUP_BORDER_WIDTH_MIN_PIXELS
            && style.border.colour.alpha >= POPUP_BORDER_ALPHA_MIN
            && perceptual_distance(border_colour, beneath) >= POPUP_BORDER_DELTA_MIN;

        if fill_delta < POPUP_FILL_ERROR_DELTA && !border_visible {
            findings.push(LayoutFinding {
                kind: LayoutFindingKind::PopupSurfaceBlend,
                severity: LayoutSeverity::Error,
                path: path_str,
                other_path: None,
                rect: popup_rect,
                detail: text!(
                    "popup surface blends into background beneath it (sRGB delta {:.3}, no visible border)",
                    fill_delta,
                ),
            });
        } else if fill_delta < POPUP_FILL_WARNING_DELTA && border_visible {
            findings.push(LayoutFinding {
                kind: LayoutFindingKind::PopupSurfaceBlend,
                severity: LayoutSeverity::Warning,
                path: path_str,
                other_path: None,
                rect: popup_rect,
                detail: text!(
                    "popup fill matches background beneath it (sRGB delta {:.3}, separated only by border)",
                    fill_delta,
                ),
            });
        }
    }
}

fn surface_beneath(base_surfaces: &[(Rect2, Colour)], popup_rect: Rect2, popup_area: f32) -> Option<Colour> {
    let center_x = (popup_rect.min.x + popup_rect.max.x) * 0.5;
    let center_y = (popup_rect.min.y + popup_rect.max.y) * 0.5;
    for &(base_rect, colour) in base_surfaces.iter().rev() {
        let overlap = rect_area(base_rect.intersection(popup_rect));
        let covers_center = center_x >= base_rect.min.x
            && center_x <= base_rect.max.x
            && center_y >= base_rect.min.y
            && center_y <= base_rect.max.y;
        if covers_center || (overlap / popup_area) >= OVERLAP_RATIO_THRESHOLD {
            return Some(colour);
        }
    }
    None
}

fn popup_scrim(flat: &[Flat<'_>], root_idx: usize) -> Option<Colour> {
    flat.iter().find(|parent| parent.children.contains(&root_idx)).and_then(|parent| parent.node.widget().scrim())
}

fn resolve_popup_surface_index(screen: &Screen, flat: &[Flat<'_>], root_idx: usize, popup_area: f32) -> usize {
    let root_style = flat[root_idx].node.style();
    if root_style.background.alpha > 0.01 || root_style.has_border() {
        return root_idx;
    }
    if flat[root_idx].children.len() == 1 {
        let child_idx = flat[root_idx].children[0];
        if let Some(child_laid) = screen.laid(flat[child_idx].path) {
            let child_area = rect_area(child_laid.rect.intersection(child_laid.clip));
            if child_area >= popup_area * POPUP_SURFACE_CHILD_COVERAGE {
                return child_idx;
            }
        }
    }
    root_idx
}
