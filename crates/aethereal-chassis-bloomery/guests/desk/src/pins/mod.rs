//! Pins on [`Desk`]'s composer (ADR-0056): each a short token in the prompt (`:pin_1:`, `:send_btn:`, `:pong#3:`)
//! and, beside it, the structured GPU-picked actor & draw-list metadata expanded on submit
//! ([`format_desk_prompt`](aethereal_bloomery_views::format_desk_prompt)).

pub use aethereal_bloomery_desk_ui::highlight::{HighlightTarget, TargetHighlight};

use super::Desk;
use super::canvas::HoveredInspect;
use super::xray::short_actor_segment;
use crate::items::clamp_chip_label;
use aethereal_bloomery_stage::PinContext;
use aethereal_bloomery_views::{
    ElementSource, InspectedElement, PickPin, PinSource, PinTarget, PinViewer, ScreenOf, ViewerPin,
};
use aethereal_data::{KindName, Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_ui::{KeyPath, Laid};

/// Where an inspected element's pin finds the element again on subsequent frames while it remains in the draft.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.anchor")]
pub enum Anchor {
    /// Spatial pin or external/3D actor not laid out inside `Desk`'s own UI tree.
    Loose,
    /// One of `Desk`'s own laid-out widgets, tracked live by its `KeyPath` across scrolls and resizes.
    Node(KeyPath),
}

/// A pin the composer holds: what goes with the request, and where its element is found again.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.held_pin")]
pub struct HeldPin {
    pub pin: PickPin,
    pub anchor: Anchor,
    pub source: Option<ElementSource>,
    pub snippet: Option<Str>,
    pub viewer: Option<ViewerPin>,
}

/// The part of `laid` the screen shows: its border box cut to what clips it, none when nothing of it shows.
#[must_use]
pub fn shown(laid: Laid) -> Option<Rect2> {
    let visible = laid.rect.intersection(laid.clip);

    (!visible.is_empty()).then_some(visible)
}

impl Desk {
    /// The part of the element `anchor` names that the screen showed as it was last laid out, in the screen's pixels:
    /// none when it is loose, or laid out nowhere or wholly cut away.
    pub fn anchor_bounds(&self, anchor: &Anchor) -> Option<Rect2> {
        let Anchor::Node(path) = anchor else {
            return None;
        };
        self.ui.laid(path).and_then(shown)
    }

    /// The live bounds and corner radius of every inspected element whose pin's token stands in the draft, in the
    /// screen's pixels, for [`TargetHighlight`]: one that shows nowhere now is left out, and drawn again once it shows.
    #[must_use]
    pub fn pin_highlights(&self) -> Vec<HighlightTarget> {
        let draft = self.state.draft();

        self.pins
            .iter()
            .filter(|held| draft.contains(held.pin.label.as_str()))
            .filter_map(|held| {
                let rect = self.anchor_bounds(&held.anchor)?;
                let radius = match &held.anchor {
                    Anchor::Node(path) => self.ui.style_radius(path),
                    Anchor::Loose => 0.0,
                };
                Some(HighlightTarget { rect, radius })
            })
            .collect()
    }

    /// The pins traveling with a request: what each was dropped on, without where the desk finds it again.
    #[must_use]
    pub fn picked_pins(&self) -> Vec<PickPin> {
        self.pins.iter().map(|held| held.pin.clone()).collect()
    }

    /// Returns compile-time [`PinSource`] records for any pinned X-ray elements that carry `view!` source spans.
    #[must_use]
    pub fn picked_pin_sources(&self) -> Vec<PinSource> {
        self.pins
            .iter()
            .filter_map(|held| {
                held.source.as_ref().map(|source| PinSource { pin_id: held.pin.id, source: source.clone() })
            })
            .collect()
    }

    /// Returns semantic [`PinViewer`] records for any spatial pins enriched by an active file viewer actor (`ProbePin`).
    #[must_use]
    pub fn picked_pin_viewers(&self) -> Vec<PinViewer> {
        self.pins
            .iter()
            .filter_map(|held| {
                held.viewer.as_ref().map(|viewer| PinViewer { pin_id: held.pin.id, viewer: viewer.clone() })
            })
            .collect()
    }

    /// Lets go of every pin whose token the draft no longer holds, as a person deleting a token means.
    pub fn release_unnamed_pins(&mut self) {
        let draft = self.state.draft();
        self.pins.retain(|held| draft.contains(held.pin.label.as_str()));
    }

    /// Drops a spatial pin at `at`, in logical pixels, types its token into the draft, and returns its pin id.
    pub fn drop_spot(&mut self, at: Vec2) -> u32 {
        let id = self.take_pin_id();
        let pin = PickPin { id, label: text!(":pin_{id}:"), at, target: PinTarget::Spot };
        self.hold(HeldPin { pin, anchor: Anchor::Loose, source: None, snippet: None, viewer: None });
        id
    }

    /// Enriches a previously dropped spatial pin (`pin_id`) with semantic [`PinContext`] returned by an active file
    /// viewer actor. Returns `false` if the pin was already deleted from the draft before the reply landed.
    pub fn enrich_viewer_pin(&mut self, pin_id: u32, viewer_kind: KindName, path: Str, context: &PinContext) -> bool {
        let sanitized = context.sanitized();
        if sanitized.summary.is_empty() && sanitized.fields.is_empty() {
            return false;
        }
        let Some(held) = self.pins.iter_mut().find(|item| item.pin.id == pin_id) else {
            return false;
        };
        if !matches!(held.pin.target, PinTarget::Spot) {
            return false;
        }
        held.viewer = Some(ViewerPin { viewer_kind, path, summary: sanitized.summary, fields: sanitized.fields });
        true
    }

    /// Pins a GPU-picked [`HoveredInspect`] target into the composer as a compact chip token with full structured
    /// `ActorPath` + draw-list entry metadata.
    pub fn pin_hovered_inspect(&mut self, at: Vec2, hovered: &HoveredInspect, anchor: Anchor) {
        let scale = self.ui.scale().max(f32::EPSILON);
        let id = self.take_pin_id();
        let held = build_hovered_pin(id, at, scale, hovered, anchor);
        self.hold(held);
    }

    /// Pins one diff line from the open Full-Stage Review (`:review/<file>:L<num>:`) directly into the composer.
    pub fn pin_review_diff_row(&mut self, row_id: u64) {
        let row = self
            .drawer_cache
            .review_collapsible_rows
            .iter()
            .find(|item| item.id == row_id && !item.is_file_header && item.load_row.is_none())
            .cloned();
        let Some(row) = row else {
            return;
        };
        let Some(line_number) = row.line_number else {
            return;
        };
        let short_path = short_review_path(row.file_path.as_str());
        let id = self.take_pin_id();
        let label = text!(":review/{short_path}:L{line_number}:");
        let pin = PickPin { id, label, at: Vec2::ZERO, target: PinTarget::Spot };
        let snippet = (!row.text.as_str().trim().is_empty()).then(|| clamp_chip_label(row.text.as_str().trim(), 120));
        self.hold(HeldPin {
            pin,
            anchor: Anchor::Loose,
            source: Some(ElementSource { file: row.file_path, line: line_number, style: None }),
            snippet,
            viewer: None,
        });
    }

    /// Pins one code line from the currently open file tab (`:file/<path>:L<num>:`) plus its snippet into the composer.
    pub fn pin_open_file_line(&mut self, line_number: u64) -> bool {
        let Some(open_path) = self.file_open.as_deref().map(Str::copy_str) else {
            return false;
        };
        let found = self.drawer_cache.file_line_items.iter().find(|item| item.number == line_number).cloned();
        let Some(line_item) = found else {
            return false;
        };
        let line_u32 = u32::try_from(line_number).unwrap_or(u32::MAX);
        let short_path = short_review_path(open_path.as_str());
        let id = self.take_pin_id();
        let label = text!(":file/{short_path}:L{line_u32}:");
        let trimmed = line_item.text.as_str().trim();
        let snippet = (!trimmed.is_empty()).then(|| clamp_chip_label(trimmed, 120));
        let pin = PickPin { id, label, at: Vec2::ZERO, target: PinTarget::Spot };
        self.hold(HeldPin {
            pin,
            anchor: Anchor::Loose,
            source: Some(ElementSource { file: open_path, line: line_u32, style: None }),
            snippet,
            viewer: None,
        });
        true
    }

    /// Fallback when GPU picking finds nothing under the clicked pixel.
    pub fn pin_backdrop_fallback(&mut self, at: Vec2) {
        let id = self.take_pin_id();
        let label = text!(":backdrop_{id}:");
        let pin = PickPin { id, label, at, target: PinTarget::Backdrop };
        self.hold(HeldPin { pin, anchor: Anchor::Loose, source: None, snippet: None, viewer: None });
    }

    /// The next pin's number, counted on from the last.
    fn take_pin_id(&mut self) -> u32 {
        let id = self.next_pin.max(1);
        self.next_pin = id.saturating_add(1);

        id
    }

    /// Holds `held`, appends its token cleanly at the end of the draft without splitting existing tokens, and focuses.
    fn hold(&mut self, held: HeldPin) {
        let next = append_pin_token_to_draft(self.state.draft(), held.pin.label.as_str());
        self.pins.push(held);
        self.state.type_line(next);
        self.sync_draft_doc();
        self.tool = super::ToolMode::None;
        self.xray_leave();
        self.markdown_raw = true;
        self.focus_line();
    }
}

/// Builds a [`HeldPin`] from a GPU-picked [`HoveredInspect`] target, preserving the picked actor's own
/// [`KindName`](aethereal_data::KindName) on [`ScreenOf::kind`] for both local `Desk` widgets and remote `Screen`
/// guests.
fn build_hovered_pin(id: u32, at: Vec2, scale: f32, hovered: &HoveredInspect, anchor: Anchor) -> HeldPin {
    let label = text!(":{}:", hovered.chip);
    let bounds = hovered.rect.map_or(Rect2 { min: at, max: at }, |r| Rect2 { min: r.min / scale, max: r.max / scale });
    let screen = ScreenOf {
        name: Some(Str::copy_str(short_actor_segment(&hovered.actor))),
        kind: hovered.actor.last().kind().clone(),
        actor: hovered.actor.clone(),
    };
    let source = hovered.source.as_ref().map(|loc| ElementSource {
        file: loc.file.clone(),
        line: loc.line,
        style: loc.style.clone(),
    });
    let element = InspectedElement {
        screen,
        key: hovered.chip.clone(),
        role: text!("{} · {}", hovered.kind.badge(), hovered.pass_label),
        detail: hovered.format_summary(),
        bounds,
    };
    let pin = PickPin { id, label, at, target: PinTarget::Element(element) };

    HeldPin { pin, anchor, source, snippet: None, viewer: None }
}

/// Appends `token` cleanly at the end of `draft` with single-space separation so existing `:token:` spans stay intact.
#[must_use]
pub fn append_pin_token_to_draft(draft: &str, token: &str) -> String {
    let mut next = String::from(draft);
    if !next.is_empty() && !next.ends_with(' ') && !next.ends_with('\n') {
        next.push(' ');
    }
    next.push_str(token);
    next.push(' ');
    next
}

/// Shortens a repo-relative file path to its last three path segments for compact `:review/<path>:L<num>:` pins.
fn short_review_path(path: &str) -> &str {
    let mut slashes = path.rmatch_indices('/');
    let _ = slashes.next();
    let _ = slashes.next();
    match slashes.next() {
        Some((index, _)) => &path[index + 1..],
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{ActorPath, KindName};
    use aethereal_render::inspect::{ElementKind, SourceLocation};

    fn hovered_target(actor: ActorPath, chip: &'static str, source: Option<SourceLocation>) -> HoveredInspect {
        HoveredInspect {
            kind: ElementKind::Control,
            title: Str::from_static(chip),
            chip: Str::from_static(chip),
            actor,
            entry: 7,
            pass_label: Str::from_static("aether.render.interface"),
            element_path: Some(Str::from_static("0/1")),
            world_position: None,
            properties: Vec::new(),
            rect: Some(Rect2 { min: Vec2::new(20.0, 40.0), max: Vec2::new(140.0, 80.0) }),
            radius: 4.0,
            layer_count: 1,
            source,
        }
    }

    #[test]
    fn build_hovered_pin_preserves_screen_kind_for_local_desk_and_remote_user_stage() {
        // Catches `Desk::pin_hovered_inspect` hardcoding `bloomery.desk` on `ScreenOf.kind` for remote User Stage
        // actors, which broke crate-relative `file!()` snippet resolution on Turn 1.
        let local_actor = ActorPath::new("aether.ui.cork_board/bloomery.desk");
        let local_hovered = hovered_target(local_actor.clone(), "send_btn", None);
        let local_pin = build_hovered_pin(1, Vec2::new(10.0, 20.0), 2.0, &local_hovered, Anchor::Loose);
        let PinTarget::Element(local_element) = &local_pin.pin.target else {
            panic!("expected element target for local desk pin");
        };
        assert_eq!(local_element.screen.kind, KindName::new("bloomery.desk"));
        assert_eq!(local_element.screen.name.as_deref(), Some("desk"));
        assert_eq!(local_element.screen.actor, local_actor);

        let remote_actor = ActorPath::new("aether.ui.cork_board/bloomery.bench_button:3");
        let remote_source =
            SourceLocation { file: text!("{}/lib.rs", "src"), line: 49, style: Some(Str::from_static("bench_cta")) };
        let remote_hovered = hovered_target(remote_actor.clone(), "bench_cta", Some(remote_source));
        let remote_pin = build_hovered_pin(2, Vec2::new(30.0, 40.0), 1.0, &remote_hovered, Anchor::Loose);
        let PinTarget::Element(remote_element) = &remote_pin.pin.target else {
            panic!("expected element target for remote stage pin");
        };
        assert_eq!(remote_element.screen.kind, KindName::new("bloomery.bench_button"));
        assert_ne!(remote_element.screen.kind, KindName::new("bloomery.desk"));
        assert_eq!(remote_element.screen.name.as_deref(), Some("bench_button:3"));
        assert_eq!(remote_element.screen.actor, remote_actor);
        assert_eq!(remote_pin.source.as_ref().map(|src| src.file.as_str()), Some(text!("{}/lib.rs", "src").as_str()));
        assert_eq!(remote_pin.source.as_ref().map(|src| src.line), Some(49));
    }

    #[test]
    fn append_and_strip_pin_tokens_preserve_boundaries_and_leave_zero_orphans() {
        use crate::items::{strip_one_token_from_draft, strip_token_from_draft};

        let first = append_pin_token_to_draft("Fix", ":desk:2#256:");
        assert_eq!(first, "Fix :desk:2#256: ");
        let second = append_pin_token_to_draft(&first, ":desk:2#512:");
        assert_eq!(second, "Fix :desk:2#256: :desk:2#512: ");

        // Removing the first chip strips its exact token and collapses extra spaces cleanly.
        let after_remove = strip_token_from_draft(&second, ":desk:2#256:");
        assert_eq!(after_remove, "Fix :desk:2#512:");
        assert!(!after_remove.contains(":desk:2#256:"));

        // Duplicate label removal removes only one occurrence when another chip shares the label.
        let dup = "Check :desk:2#256: and :desk:2#256: now";
        assert_eq!(strip_one_token_from_draft(dup, ":desk:2#256:"), "Check and :desk:2#256: now");

        // Clearing all pins strips every token without leaving trailing whitespace.
        let cleared = strip_token_from_draft(&after_remove, ":desk:2#512:");
        assert_eq!(cleared, "Fix");
    }
}
