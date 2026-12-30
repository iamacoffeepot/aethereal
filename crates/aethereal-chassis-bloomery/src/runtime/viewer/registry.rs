//! Pure, deterministic viewer registry and 4-tier OS-style default resolution cascade (Bloomery ADR-0007 §4.3).
//!
//! No numeric priority heuristics:
//! 1. Per-file choice (`(stage, path)`)
//! 2. Per-project default (`(Project(id), matcher)` in specificity order `Kind -> AssetBundle -> Extension`)
//! 3. Studio global default (`(Studio, matcher)` in specificity order `Kind -> AssetBundle -> Extension`)
//! 4. First matching registered actor viewer (most specific matcher first, registration order tie-break), or built-in
//!    `Text` / `Hex` fallback.

use super::inspect::InspectedTarget;
use super::prefs::ViewerPrefsStore;
use aethereal_bloomery_journal::StageId;
use aethereal_bloomery_stage::{
    BuiltinViewer, ViewerCandidate, ViewerDefaultScope, ViewerKind, ViewerMatcher, ViewerOrigin, ViewerSpec,
};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{KindKey, KindName, Plain, Str};
use std::collections::BTreeSet;

/// Pure resolution output for one target file or bundle directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerResolution {
    pub selected: ViewerKind,
    pub candidates: Vec<ViewerCandidate>,
}

/// Deterministic registry of all known Studio-wide and project-scoped actor viewers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.registry")]
pub struct ViewerRegistry {
    specs: Vec<ViewerSpec>,
}

impl ViewerRegistry {
    /// Creates an empty registry (built-in `Text` and `Hex` viewers are always available implicitly).
    #[must_use]
    pub const fn new() -> Self {
        Self { specs: Vec::new() }
    }

    /// Registers or updates one [`ViewerSpec`], deduplicating by `(origin, actor_kind)` while preserving registration
    /// order for existing entries.
    pub fn register(&mut self, spec: ViewerSpec) {
        if let Some(existing) =
            self.specs.iter_mut().find(|item| item.origin == spec.origin && item.actor_kind == spec.actor_kind)
        {
            *existing = spec;
        } else {
            self.specs.push(spec);
        }
    }

    /// Registers a batch of [`ViewerSpec`] entries.
    pub fn register_all<I: IntoIterator<Item = ViewerSpec>>(&mut self, specs: I) {
        for spec in specs {
            self.register(spec);
        }
    }

    /// Returns all currently registered [`ViewerSpec`] entries in registration order.
    #[must_use]
    pub fn specs(&self) -> &[ViewerSpec] {
        &self.specs
    }

    /// Looks up the visible [`ViewerSpec`] for `actor_kind` in `stage` (preferring a project-scoped registration over a
    /// Studio-wide registration if both share the same kind).
    #[must_use]
    pub fn find_visible(&self, stage: StageId, actor_kind: &KindName) -> Option<&ViewerSpec> {
        if let StageId::Project(project) = stage {
            if let Some(project_spec) = self
                .specs
                .iter()
                .find(|spec| spec.origin == ViewerOrigin::Project(project) && spec.actor_kind == *actor_kind)
            {
                return Some(project_spec);
            }
        }
        self.specs.iter().find(|spec| spec.origin == ViewerOrigin::Studio && spec.actor_kind == *actor_kind)
    }

    /// Returns the set of all 64-bit [`KindKey`] values matched by any registered [`ViewerMatcher::Kind`].
    #[must_use]
    pub fn registered_kind_keys(&self) -> BTreeSet<KindKey> {
        let mut keys = BTreeSet::new();
        for spec in &self.specs {
            for matcher in &spec.matchers {
                if let ViewerMatcher::Kind(key) = matcher {
                    keys.insert(*key);
                }
            }
        }
        keys
    }

    /// Returns whether `viewer` is currently valid and visible for `stage`.
    #[must_use]
    pub fn is_available(&self, stage: StageId, viewer: &ViewerKind) -> bool {
        match viewer {
            ViewerKind::Builtin(_) => true,
            ViewerKind::Actor(kind) => self.find_visible(stage, kind).is_some(),
        }
    }

    /// Computes the ordered `"View as: …"` candidates and selects the initial [`ViewerKind`] using the strict 4-tier
    /// OS-style default cascade.
    #[must_use]
    pub fn resolve(
        &self,
        prefs: &ViewerPrefsStore,
        stage: StageId,
        path: &TreePath,
        inspected: &InspectedTarget,
    ) -> ViewerResolution {
        let mut ordered_matchers = inspected.matchers.clone();
        ordered_matchers.sort_by_key(ViewerMatcher::specificity_rank);

        let mut matched_actors: Vec<(u8, usize, &ViewerSpec)> = Vec::new();
        for (reg_index, spec) in self.specs.iter().enumerate() {
            if !spec_visible_in_stage(spec.origin, stage) {
                continue;
            }
            let best_rank = ordered_matchers
                .iter()
                .filter(|target_matcher| spec.matchers.contains(target_matcher))
                .map(ViewerMatcher::specificity_rank)
                .min();
            if let Some(rank) = best_rank {
                matched_actors.push((rank, reg_index, spec));
            }
        }
        matched_actors.sort_by_key(|(rank, reg_index, _)| (*rank, *reg_index));

        let mut seen_kinds = BTreeSet::new();
        let mut candidates = Vec::new();
        if let Some(app) = &inspected.runnable_app {
            if seen_kinds.insert(app.actor_kind.clone()) {
                candidates.push(ViewerCandidate {
                    kind: ViewerKind::Actor(app.actor_kind.clone()),
                    label: app.label.clone(),
                    supports_probe_pin: false,
                });
            }
        }
        for (_, _, spec) in matched_actors {
            if seen_kinds.insert(spec.actor_kind.clone()) {
                candidates.push(ViewerCandidate {
                    kind: ViewerKind::Actor(spec.actor_kind.clone()),
                    label: spec.label.clone(),
                    supports_probe_pin: spec.supports_probe_pin,
                });
            }
        }
        candidates.push(ViewerCandidate {
            kind: ViewerKind::Builtin(BuiltinViewer::Text),
            label: Str::from_static(BuiltinViewer::Text.label()),
            supports_probe_pin: false,
        });
        candidates.push(ViewerCandidate {
            kind: ViewerKind::Builtin(BuiltinViewer::Hex),
            label: Str::from_static(BuiltinViewer::Hex.label()),
            supports_probe_pin: false,
        });

        // Tier 1: Per-file explicit choice (including dynamic runnable `bloom.toml` apps).
        if let Some(choice) = prefs.file_choice(stage, path) {
            if self.is_available(stage, choice) || candidates.iter().any(|candidate| &candidate.kind == choice) {
                return ViewerResolution { selected: choice.clone(), candidates };
            }
        }

        // Tier 2: Per-project default (most specific detected matcher first).
        if let StageId::Project(project) = stage {
            for matcher in &ordered_matchers {
                if let Some(viewer) = prefs.default_for(ViewerDefaultScope::Project(project), matcher) {
                    if self.is_available(stage, viewer) {
                        return ViewerResolution { selected: viewer.clone(), candidates };
                    }
                }
            }
        }

        // Tier 3: Studio global default (most specific detected matcher first).
        for matcher in &ordered_matchers {
            if let Some(viewer) = prefs.default_for(ViewerDefaultScope::Studio, matcher) {
                if self.is_available(stage, viewer) {
                    return ViewerResolution { selected: viewer.clone(), candidates };
                }
            }
        }

        // Tier 4: First matching registered actor viewer, or built-in UTF-8/Hex fallback.
        if let Some(first_actor) = candidates.iter().find(|candidate| !candidate.kind.is_builtin()) {
            return ViewerResolution { selected: first_actor.kind.clone(), candidates };
        }

        let fallback = if inspected.is_utf8_text {
            ViewerKind::Builtin(BuiltinViewer::Text)
        } else {
            ViewerKind::Builtin(BuiltinViewer::Hex)
        };
        ViewerResolution { selected: fallback, candidates }
    }
}

fn spec_visible_in_stage(origin: ViewerOrigin, stage: StageId) -> bool {
    match origin {
        ViewerOrigin::Studio => true,
        ViewerOrigin::Project(owner) => stage == StageId::Project(owner),
    }
}
