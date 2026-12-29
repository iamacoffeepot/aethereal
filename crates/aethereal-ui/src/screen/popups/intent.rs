//! Hover-intent corridor, seam bridge, and brief exit grace for `Opens::Hovered` popups.
//!
//! Keeps cascading hover submenus rock-steady when the pointer moves across a gap between anchor and popup or
//! diagonally across neighboring sibling rows toward the open popup, while keeping vertical/orthogonal browsing and
//! far-outside dismissal immediate.

use crate::tree::KeyPath;
use crate::widget::Side;
use aethereal_actor::Time;
use aethereal_math::{Rect2, Vec2};
use core::time::Duration;

/// Duration in milliseconds a hover popup stays open while the pointer travels inside its diagonal safe triangle.
pub const AIM_HOLD_MILLIS: u64 = 300;

/// Maximum total duration in milliseconds a diagonal safe-triangle hold can extend across slow continuous approach.
pub const MAX_AIM_HOLD_MILLIS: u64 = 1_200;

/// Duration in milliseconds a hover popup stays open after a slight overshoot just outside its open content box.
pub const EXIT_GRACE_MILLIS: u64 = 120;

/// Perpendicular tolerance in logical pixels added on each side of the axis-aligned seam bridge spanning a gap
/// between a hover popup's anchor and its open content.
pub const SEAM_BRIDGE_TOLERANCE_PIXELS: f32 = 4.0;

/// Outward padding in logical pixels added to the two near-side corners of an open hover popup when forming its
/// diagonal safe triangle.
pub const SAFE_TRIANGLE_EDGE_PADDING_PIXELS: f32 = 6.0;

/// Outward margin in logical pixels around an open hover popup's content box within which brief exit grace applies.
pub const EXIT_GRACE_MARGIN_PIXELS: f32 = 8.0;

/// Maximum backward movement in logical pixels away from the open hover popup allowed inside the safe triangle before
/// breaking the aim hold early.
pub const RETREAT_TOLERANCE_PIXELS: f32 = 4.0;

/// Minimum forward movement in logical pixels toward the open hover popup that refreshes the aim-hold deadline.
pub const PROGRESS_STEP_PIXELS: f32 = 2.0;

/// Boundary epsilon in physical pixels when determining which side of an anchor a popup was placed on.
const SEAM_EPSILON_PIXELS: f32 = 0.5;

/// Direction from a hover popup's anchor toward its actually placed content (accounting for viewport flips).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorridorSide {
    Left,
    Right,
    Above,
    Below,
}

impl CorridorSide {
    /// Resolves the actual placement direction from `anchor` to `content`, preferring `preferred` and its opposite
    /// flip before checking orthogonal sides.
    #[must_use]
    pub fn resolve(anchor: Rect2, content: Rect2, preferred: Side) -> Option<Self> {
        let on_right = content.min.x >= anchor.max.x - SEAM_EPSILON_PIXELS;
        let on_left = content.max.x <= anchor.min.x + SEAM_EPSILON_PIXELS;
        let on_below = content.min.y >= anchor.max.y - SEAM_EPSILON_PIXELS;
        let on_above = content.max.y <= anchor.min.y + SEAM_EPSILON_PIXELS;

        let preferred_axis = match preferred {
            Side::Right => on_right.then_some(Self::Right).or_else(|| on_left.then_some(Self::Left)),
            Side::Left => on_left.then_some(Self::Left).or_else(|| on_right.then_some(Self::Right)),
            Side::Below => on_below.then_some(Self::Below).or_else(|| on_above.then_some(Self::Above)),
            Side::Above => on_above.then_some(Self::Above).or_else(|| on_below.then_some(Self::Below)),
            Side::Center => None,
        };
        if preferred_axis.is_some() {
            return preferred_axis;
        }

        if on_right {
            return Some(Self::Right);
        }
        if on_left {
            return Some(Self::Left);
        }
        if on_below {
            return Some(Self::Below);
        }
        if on_above {
            return Some(Self::Above);
        }

        match preferred {
            Side::Left => Some(Self::Left),
            Side::Right => Some(Self::Right),
            Side::Above => Some(Self::Above),
            Side::Below => Some(Self::Below),
            Side::Center => None,
        }
    }
}

/// Layout-resolved geometry of an open `Opens::Hovered` popup, in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupCorridorGeometry {
    pub anchor: Rect2,
    pub content: Rect2,
    pub side: CorridorSide,
    pub scale: f32,
}

impl PopupCorridorGeometry {
    /// Builds corridor geometry for an open hover popup from its visible `anchor` box, hittable `content` bounds,
    /// declared `preferred` side, and effective UI `scale`.
    #[must_use]
    pub fn resolve(anchor: Rect2, content: Rect2, preferred: Side, scale: f32) -> Option<Self> {
        if anchor.is_empty() || content.is_empty() {
            return None;
        }
        let side = CorridorSide::resolve(anchor, content, preferred)?;
        let effective_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };

        Some(Self { anchor, content, side, scale: effective_scale })
    }

    /// Axis-aligned gap distance in physical pixels between `anchor` and `content` along `side` (`<= 0` when flush).
    #[must_use]
    pub fn gap_pixels(&self) -> f32 {
        match self.side {
            CorridorSide::Right => self.content.min.x - self.anchor.max.x,
            CorridorSide::Left => self.anchor.min.x - self.content.max.x,
            CorridorSide::Below => self.content.min.y - self.anchor.max.y,
            CorridorSide::Above => self.anchor.min.y - self.content.max.y,
        }
    }

    /// Axis-aligned seam bridge rectangle spanning a positive gap between `anchor` and `content` along their
    /// perpendicular overlap (padded by [`SEAM_BRIDGE_TOLERANCE_PIXELS`]).
    #[must_use]
    pub fn seam_bridge_rect(&self) -> Option<Rect2> {
        if self.gap_pixels() <= 0.0 {
            return None;
        }
        let tolerance = SEAM_BRIDGE_TOLERANCE_PIXELS * self.scale;
        let rect = match self.side {
            CorridorSide::Right => {
                let (min_y, max_y) = perpendicular_bridge_span(
                    self.anchor.min.y,
                    self.anchor.max.y,
                    self.content.min.y,
                    self.content.max.y,
                    tolerance,
                );
                Rect2 {
                    min: Vec2::new(self.anchor.max.x - SEAM_EPSILON_PIXELS, min_y),
                    max: Vec2::new(self.content.min.x + SEAM_EPSILON_PIXELS, max_y),
                }
            }
            CorridorSide::Left => {
                let (min_y, max_y) = perpendicular_bridge_span(
                    self.anchor.min.y,
                    self.anchor.max.y,
                    self.content.min.y,
                    self.content.max.y,
                    tolerance,
                );
                Rect2 {
                    min: Vec2::new(self.content.max.x - SEAM_EPSILON_PIXELS, min_y),
                    max: Vec2::new(self.anchor.min.x + SEAM_EPSILON_PIXELS, max_y),
                }
            }
            CorridorSide::Below => {
                let (min_x, max_x) = perpendicular_bridge_span(
                    self.anchor.min.x,
                    self.anchor.max.x,
                    self.content.min.x,
                    self.content.max.x,
                    tolerance,
                );
                Rect2 {
                    min: Vec2::new(min_x, self.anchor.max.y - SEAM_EPSILON_PIXELS),
                    max: Vec2::new(max_x, self.content.min.y + SEAM_EPSILON_PIXELS),
                }
            }
            CorridorSide::Above => {
                let (min_x, max_x) = perpendicular_bridge_span(
                    self.anchor.min.x,
                    self.anchor.max.x,
                    self.content.min.x,
                    self.content.max.x,
                    tolerance,
                );
                Rect2 {
                    min: Vec2::new(min_x, self.content.max.y - SEAM_EPSILON_PIXELS),
                    max: Vec2::new(max_x, self.anchor.min.y + SEAM_EPSILON_PIXELS),
                }
            }
        };

        Some(rect)
    }

    /// Pass-through draw-list hit rectangle spanning a positive gap across the full perpendicular union of `anchor`
    /// and `content` (clamped to `viewport`), so diagonal trajectories across an empty gap over transparent space
    /// continue delivering pointer coordinates.
    #[must_use]
    pub fn hit_bridge_rect(&self, viewport: Rect2) -> Option<Rect2> {
        if self.gap_pixels() <= 0.0 {
            return None;
        }
        let tolerance = SEAM_BRIDGE_TOLERANCE_PIXELS * self.scale;
        let raw = match self.side {
            CorridorSide::Right => {
                let min_y = self.anchor.min.y.min(self.content.min.y) - tolerance;
                let max_y = self.anchor.max.y.max(self.content.max.y) + tolerance;
                Rect2 { min: Vec2::new(self.anchor.max.x, min_y), max: Vec2::new(self.content.min.x, max_y) }
            }
            CorridorSide::Left => {
                let min_y = self.anchor.min.y.min(self.content.min.y) - tolerance;
                let max_y = self.anchor.max.y.max(self.content.max.y) + tolerance;
                Rect2 { min: Vec2::new(self.content.max.x, min_y), max: Vec2::new(self.anchor.min.x, max_y) }
            }
            CorridorSide::Below => {
                let min_x = self.anchor.min.x.min(self.content.min.x) - tolerance;
                let max_x = self.anchor.max.x.max(self.content.max.x) + tolerance;
                Rect2 { min: Vec2::new(min_x, self.anchor.max.y), max: Vec2::new(max_x, self.content.min.y) }
            }
            CorridorSide::Above => {
                let min_x = self.anchor.min.x.min(self.content.min.x) - tolerance;
                let max_x = self.anchor.max.x.max(self.content.max.x) + tolerance;
                Rect2 { min: Vec2::new(min_x, self.content.max.y), max: Vec2::new(max_x, self.anchor.min.y) }
            }
        };
        let clipped = raw.intersection(viewport);
        if clipped.is_empty() {
            return None;
        }

        Some(clipped)
    }

    /// Whether `point` lies inside the narrow geometric seam bridge between `anchor` and `content`.
    #[must_use]
    pub fn contains_seam_bridge(&self, point: Vec2) -> bool {
        let Some(bridge) = self.seam_bridge_rect() else {
            return false;
        };

        rect_contains_inclusive(bridge, point)
    }

    /// Signed distance in physical pixels from `point` to the popup's near edge along `side` (positive on the anchor
    /// side, decreasing as `point` approaches the popup).
    #[must_use]
    pub fn distance_to_near_edge(&self, point: Vec2) -> f32 {
        match self.side {
            CorridorSide::Left => point.x - self.content.max.x,
            CorridorSide::Right => self.content.min.x - point.x,
            CorridorSide::Below => self.content.min.y - point.y,
            CorridorSide::Above => point.y - self.content.max.y,
        }
    }

    /// Whether `point` lies strictly closer to the popup than `apex` and inside the diagonal safe triangle formed by
    /// `apex` and the two outward-padded near-side corners of `content`.
    #[must_use]
    pub fn point_in_aim_triangle(&self, apex: Vec2, point: Vec2) -> bool {
        let apex_distance = self.distance_to_near_edge(apex);
        let point_distance = self.distance_to_near_edge(point);
        if apex_distance <= 0.0 || point_distance >= apex_distance {
            return false;
        }
        let padding = SAFE_TRIANGLE_EDGE_PADDING_PIXELS * self.scale;
        let (corner_a, corner_b) = match self.side {
            CorridorSide::Left => (
                Vec2::new(self.content.max.x, self.content.min.y - padding),
                Vec2::new(self.content.max.x, self.content.max.y + padding),
            ),
            CorridorSide::Right => (
                Vec2::new(self.content.min.x, self.content.min.y - padding),
                Vec2::new(self.content.min.x, self.content.max.y + padding),
            ),
            CorridorSide::Below => (
                Vec2::new(self.content.min.x - padding, self.content.min.y),
                Vec2::new(self.content.max.x + padding, self.content.min.y),
            ),
            CorridorSide::Above => (
                Vec2::new(self.content.min.x - padding, self.content.max.y),
                Vec2::new(self.content.max.x + padding, self.content.max.y),
            ),
        };

        point_in_triangle(point, apex, corner_a, corner_b)
    }

    /// Whether `point` lies within [`EXIT_GRACE_MARGIN_PIXELS`] of `content`.
    #[must_use]
    pub fn contains_exit_grace(&self, point: Vec2) -> bool {
        let margin = EXIT_GRACE_MARGIN_PIXELS * self.scale;
        let expanded = Rect2 {
            min: Vec2::new(self.content.min.x - margin, self.content.min.y - margin),
            max: Vec2::new(self.content.max.x + margin, self.content.max.y + margin),
        };

        rect_contains_inclusive(expanded, point)
    }

    /// Center of `anchor`, used as a fallback triangle apex when no prior pointer coordinate on the anchor was seen.
    pub fn anchor_center(&self) -> Vec2 {
        (self.anchor.min + self.anchor.max) * 0.5
    }
}

/// Last recorded pointer coordinate on a hover popup's anchor, in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnchorOrigin {
    Unseen,
    At(Vec2),
}

/// Current hover-intent lifecycle phase for one open `Opens::Hovered` popup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HoldPhase {
    /// Pointer is directly over the popup's anchor.
    OnAnchor { anchor_point: AnchorOrigin },
    /// Pointer is directly over the popup's open content (or an active descendant hover popup).
    InContent { last_anchor_point: AnchorOrigin },
    /// Pointer is inside the axis-aligned seam bridge spanning the gap between anchor and content.
    InSeamBridge { last_anchor_point: AnchorOrigin },
    /// Pointer left the anchor and is moving inside the diagonal safe triangle toward the popup's content.
    InAimTriangle { apex: Vec2, closest_distance_pixels: f32, started_at: Time, deadline: Time },
    /// Pointer slightly overshot the edge of the open content box within the brief exit-grace window.
    InExitGrace { last_anchor_point: AnchorOrigin, deadline: Time },
}

impl HoldPhase {
    /// Returns the last known anchor pointer origin carried by this phase.
    const fn anchor_origin(self) -> AnchorOrigin {
        match self {
            Self::OnAnchor { anchor_point } => anchor_point,
            Self::InContent { last_anchor_point }
            | Self::InSeamBridge { last_anchor_point }
            | Self::InExitGrace { last_anchor_point, .. } => last_anchor_point,
            Self::InAimTriangle { apex, .. } => AnchorOrigin::At(apex),
        }
    }

    /// Expiration deadline of this phase, if it is time-bounded.
    const fn deadline(self) -> Option<Time> {
        match self {
            Self::InAimTriangle { deadline, .. } | Self::InExitGrace { deadline, .. } => Some(deadline),
            Self::OnAnchor { .. } | Self::InContent { .. } | Self::InSeamBridge { .. } => None,
        }
    }
}

/// Last observed screen-space pointer sample delivered to a screen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum PointerSample {
    #[default]
    Unknown,
    At {
        point: Vec2,
        at: Time,
    },
}

/// Armed `Tipping::HoverIntent` timer state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IntentTimer {
    #[default]
    Idle,
    Armed {
        epoch: u64,
        deadline: Time,
    },
}

/// Outcome of evaluating one currently open `Opens::Hovered` popup for a hover pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OpenDecision {
    /// Keep the popup open in `phase`, suppressing unrelated sibling hover popups when `suppresses_siblings` is true.
    Keep { phase: HoldPhase, suppresses_siblings: bool },
    /// Shut the popup immediately.
    Shut,
}

/// Direct hit classification observed for an open `Opens::Hovered` popup during a hover evaluation pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectHit {
    /// Pointer is inside the popup's open content (or an active nested hover submenu).
    Content,
    /// Pointer is over the popup's own anchor.
    Anchor,
    /// Pointer is over the popup's own pass-through seam-bridge hit.
    Bridge,
    /// Pointer is over an unrelated sibling `Opens::Hovered` popup's anchor.
    OtherTrigger,
    /// Pointer is elsewhere on the screen (or has left all hits).
    Outside,
}

/// Per-popup hover-intent record kept while a `Opens::Hovered` popup is open.
#[derive(Debug, Clone)]
struct TrackedPopup {
    path: KeyPath,
    phase: HoldPhase,
}

/// Ephemeral hover-intent state held inside `Screen.unkept` for all `Opens::Hovered` popups on a screen.
#[derive(Debug, Default)]
pub struct HoverIntent {
    pointer: PointerSample,
    reached_bridges: Vec<KeyPath>,
    corridors: Vec<(KeyPath, PopupCorridorGeometry)>,
    tracked: Vec<TrackedPopup>,
    timer: IntentTimer,
    epoch: u64,
}

impl HoverIntent {
    /// Records the latest pointer position in physical screen pixels.
    pub fn note_pointer(&mut self, point: Vec2, at: Time) {
        self.pointer = PointerSample::At { point, at };
    }

    /// Clears the last pointer coordinate when the pointer has left every hit and bridge on the screen.
    pub fn clear_pointer(&mut self) {
        self.pointer = PointerSample::Unknown;
    }

    /// Marks `popup`'s pass-through seam-bridge hit as reached by the pointer, returning whether membership changed.
    pub fn enter_bridge(&mut self, popup: &KeyPath) -> bool {
        if self.reached_bridges.iter().any(|path| path == popup) {
            return false;
        }
        self.reached_bridges.push(popup.clone());

        true
    }

    /// Marks `popup`'s pass-through seam-bridge hit as left by the pointer, returning whether membership changed.
    pub fn leave_bridge(&mut self, popup: &KeyPath) -> bool {
        let before = self.reached_bridges.len();
        self.reached_bridges.retain(|path| path != popup);

        self.reached_bridges.len() < before
    }

    /// Retains only reached bridges matching `keep`, returning whether any stale bridge was dropped.
    pub fn retain_bridges(&mut self, mut keep: impl FnMut(&KeyPath) -> bool) -> bool {
        let before = self.reached_bridges.len();
        self.reached_bridges.retain(|path| keep(path));

        self.reached_bridges.len() < before
    }

    /// Currently reached hover-bridge popup paths.
    #[must_use]
    pub fn reached_bridges(&self) -> &[KeyPath] {
        &self.reached_bridges
    }

    /// Whether no hover-bridge hits are currently reached.
    #[must_use]
    pub fn reached_bridges_empty(&self) -> bool {
        self.reached_bridges.is_empty()
    }

    /// Whether any `Opens::Hovered` popup is currently tracked or any bridge is currently reached.
    #[must_use]
    pub fn has_active_tracking(&self) -> bool {
        !self.tracked.is_empty() || !self.reached_bridges.is_empty()
    }

    /// Whether any time-bounded aim-corridor or exit-grace hold has reached or passed `now`.
    #[must_use]
    pub fn has_expired(&self, now: Time) -> bool {
        self.tracked.iter().any(|entry| entry.phase.deadline().is_some_and(|deadline| now >= deadline))
    }

    /// Replaces the cached layout-resolved corridor geometries from the most recent completed layout pass.
    pub fn update_corridors(&mut self, corridors: &[(KeyPath, PopupCorridorGeometry)]) {
        self.corridors.clear();
        self.corridors.extend(corridors.iter().cloned());
    }

    /// Removes hover-intent tracking for `popup` (called when a press, choice, or Escape shuts it directly).
    pub fn forget(&mut self, popup: &KeyPath) {
        self.tracked.retain(|entry| entry.path != *popup);
        self.corridors.retain(|(path, _)| path != popup);
        if self.earliest_deadline().is_none() {
            self.timer = IntentTimer::Idle;
        }
    }

    /// Clears all tracked hover popups and armed timers (called by `Screen::shut_popups`).
    pub fn clear_tracked(&mut self) {
        self.tracked.clear();
        self.corridors.clear();
        self.timer = IntentTimer::Idle;
    }

    /// Resolves a fired `Tipping::HoverIntent { epoch }` sleep: returns the effective expiry timestamp when `epoch`
    /// matches the currently armed timer, or `None` for stale epochs.
    pub fn expire_timer(&mut self, epoch: u64, now: Time) -> Option<Time> {
        let IntentTimer::Armed { epoch: armed_epoch, deadline } = self.timer else {
            return None;
        };
        if armed_epoch != epoch {
            return None;
        }
        self.timer = IntentTimer::Idle;
        let effective_now = if now >= deadline {
            now
        } else {
            deadline
        };

        Some(effective_now)
    }

    /// Evaluates whether a currently open `Opens::Hovered` popup at `path` should stay open or shut at `now`.
    #[must_use]
    pub fn evaluate_open(&self, path: &KeyPath, direct: DirectHit, now: Time) -> OpenDecision {
        let previous = self
            .tracked
            .iter()
            .find(|entry| entry.path == *path)
            .map_or(HoldPhase::OnAnchor { anchor_point: AnchorOrigin::Unseen }, |entry| entry.phase);
        let pointer_point = match self.pointer {
            PointerSample::At { point, .. } => Some(point),
            PointerSample::Unknown => None,
        };
        let geometry = self.corridor(path);

        if direct == DirectHit::Content {
            return OpenDecision::Keep {
                phase: HoldPhase::InContent { last_anchor_point: previous.anchor_origin() },
                suppresses_siblings: false,
            };
        }

        if direct == DirectHit::Anchor {
            let anchor_point = pointer_point.map_or_else(|| previous.anchor_origin(), AnchorOrigin::At);
            return OpenDecision::Keep { phase: HoldPhase::OnAnchor { anchor_point }, suppresses_siblings: false };
        }

        let in_narrow_bridge = geometry.is_some_and(|geom| pointer_point.is_some_and(|p| geom.contains_seam_bridge(p)));
        let bridge_without_coords = direct == DirectHit::Bridge && pointer_point.is_none();
        if in_narrow_bridge || bridge_without_coords {
            return OpenDecision::Keep {
                phase: HoldPhase::InSeamBridge { last_anchor_point: previous.anchor_origin() },
                suppresses_siblings: false,
            };
        }

        if let Some(phase) = evaluate_aim_triangle(previous, geometry, pointer_point, now) {
            return OpenDecision::Keep { phase, suppresses_siblings: true };
        }

        let on_other_trigger = direct == DirectHit::OtherTrigger;
        if let Some(phase) = evaluate_exit_grace(previous, geometry, pointer_point, on_other_trigger, now) {
            return OpenDecision::Keep { phase, suppresses_siblings: false };
        }

        OpenDecision::Shut
    }

    /// Returns the initial [`HoldPhase`] for a hover popup newly opened on its anchor.
    #[must_use]
    pub fn initial_phase(&self) -> HoldPhase {
        let anchor_point = match self.pointer {
            PointerSample::At { point, .. } => AnchorOrigin::At(point),
            PointerSample::Unknown => AnchorOrigin::Unseen,
        };

        HoldPhase::OnAnchor { anchor_point }
    }

    /// Commits the next active tracked popups from a hover pass and returns `(delay, epoch)` if a new
    /// `Tipping::HoverIntent` sleep should be scheduled.
    pub fn commit_pass(&mut self, next_tracked: Vec<(KeyPath, HoldPhase)>, now: Time) -> Option<(Duration, u64)> {
        self.tracked.clear();
        for (path, phase) in next_tracked {
            self.tracked.push(TrackedPopup { path, phase });
        }
        let Some(earliest) = self.earliest_deadline() else {
            self.timer = IntentTimer::Idle;
            return None;
        };
        let already_armed = matches!(self.timer, IntentTimer::Armed { deadline, .. } if deadline == earliest);
        if already_armed {
            return None;
        }
        self.epoch = self.epoch.saturating_add(1);
        let epoch = self.epoch;
        self.timer = IntentTimer::Armed { epoch, deadline: earliest };
        let delay = earliest.saturating_duration_since(now);

        Some((delay, epoch))
    }

    fn corridor(&self, path: &KeyPath) -> Option<PopupCorridorGeometry> {
        self.corridors.iter().find(|(stored, _)| stored == path).map(|(_, geometry)| *geometry)
    }

    fn earliest_deadline(&self) -> Option<Time> {
        self.tracked.iter().filter_map(|entry| entry.phase.deadline()).min()
    }
}

/// Evaluates whether `point` qualifies for holding `previous` open inside the diagonal safe triangle at `now`.
fn evaluate_aim_triangle(
    previous: HoldPhase,
    geometry: Option<PopupCorridorGeometry>,
    pointer_point: Option<Vec2>,
    now: Time,
) -> Option<HoldPhase> {
    let geom = geometry?;
    let point = pointer_point?;

    match previous {
        HoldPhase::InAimTriangle { apex, closest_distance_pixels, started_at, deadline } => {
            if now >= deadline {
                return None;
            }
            if !geom.point_in_aim_triangle(apex, point) {
                return None;
            }
            let distance = geom.distance_to_near_edge(point);
            let max_retreat = RETREAT_TOLERANCE_PIXELS.mul_add(geom.scale, closest_distance_pixels);
            if distance > max_retreat {
                return None;
            }
            let made_progress = PROGRESS_STEP_PIXELS.mul_add(geom.scale, distance) < closest_distance_pixels;
            let (next_closest, next_deadline) = if made_progress {
                let extended = now + Duration::from_millis(AIM_HOLD_MILLIS);
                let cap = started_at + Duration::from_millis(MAX_AIM_HOLD_MILLIS);
                let clamped = if extended <= cap {
                    extended
                } else {
                    cap
                };
                (distance, clamped)
            } else {
                (closest_distance_pixels, deadline)
            };

            Some(HoldPhase::InAimTriangle {
                apex,
                closest_distance_pixels: next_closest,
                started_at,
                deadline: next_deadline,
            })
        }
        HoldPhase::OnAnchor { anchor_point } | HoldPhase::InSeamBridge { last_anchor_point: anchor_point } => {
            let apex = match anchor_point {
                AnchorOrigin::At(origin) => origin,
                AnchorOrigin::Unseen => geom.anchor_center(),
            };
            if !geom.point_in_aim_triangle(apex, point) {
                return None;
            }
            let distance = geom.distance_to_near_edge(point);
            let deadline = now + Duration::from_millis(AIM_HOLD_MILLIS);

            Some(HoldPhase::InAimTriangle { apex, closest_distance_pixels: distance, started_at: now, deadline })
        }
        HoldPhase::InContent { .. } | HoldPhase::InExitGrace { .. } => None,
    }
}

/// Evaluates whether slight overshoot just outside open popup content qualifies for brief exit grace at `now`.
fn evaluate_exit_grace(
    previous: HoldPhase,
    geometry: Option<PopupCorridorGeometry>,
    pointer_point: Option<Vec2>,
    on_other_hover_trigger: bool,
    now: Time,
) -> Option<HoldPhase> {
    if on_other_hover_trigger {
        return None;
    }
    let geom = geometry?;
    let point = pointer_point?;
    if !geom.contains_exit_grace(point) {
        return None;
    }

    match previous {
        HoldPhase::InExitGrace { last_anchor_point, deadline } => {
            if now >= deadline {
                return None;
            }
            Some(HoldPhase::InExitGrace { last_anchor_point, deadline })
        }
        HoldPhase::InContent { last_anchor_point } | HoldPhase::InSeamBridge { last_anchor_point } => {
            let deadline = now + Duration::from_millis(EXIT_GRACE_MILLIS);
            Some(HoldPhase::InExitGrace { last_anchor_point, deadline })
        }
        HoldPhase::OnAnchor { .. } | HoldPhase::InAimTriangle { .. } => None,
    }
}

/// Computes the perpendicular span `(min, max)` of a seam bridge between `[a_min, a_max]` and `[c_min, c_max]`.
fn perpendicular_bridge_span(a_min: f32, a_max: f32, c_min: f32, c_max: f32, tolerance: f32) -> (f32, f32) {
    let overlap_min = a_min.max(c_min);
    let overlap_max = a_max.min(c_max);
    if overlap_min <= overlap_max {
        (overlap_min - tolerance, overlap_max + tolerance)
    } else {
        (a_max.min(c_max) - tolerance, a_min.max(c_min) + tolerance)
    }
}

/// Inclusive axis-aligned rectangle containment test.
fn rect_contains_inclusive(rect: Rect2, point: Vec2) -> bool {
    let in_x = point.x >= rect.min.x && point.x <= rect.max.x;
    let in_y = point.y >= rect.min.y && point.y <= rect.max.y;

    in_x && in_y
}

/// Inclusive 2D point-in-triangle test using signed edge cross products.
fn point_in_triangle(point: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let d1 = cross_2d(b - a, point - a);
    let d2 = cross_2d(c - b, point - b);
    let d3 = cross_2d(a - c, point - c);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;

    !(has_neg && has_pos)
}

/// 2D scalar cross product `lhs.x * rhs.y - lhs.y * rhs.x`.
fn cross_2d(lhs: Vec2, rhs: Vec2) -> f32 {
    lhs.y.mul_add(-rhs.x, lhs.x * rhs.y)
}
