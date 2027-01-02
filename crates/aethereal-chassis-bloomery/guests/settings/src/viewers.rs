//! Direct `Viewers` subscription and `Settings -> File Viewers` projection for [`Settings`].

use crate::Settings;
use aethereal_actor::{Beginning, Fault, Turn};
use aethereal_bloomery_desk_ui::settings::SettingsTab;
use aethereal_bloomery_stage::{
    StageInputKind, StageManifest, SubscribeViewers, ViewerAction, ViewerDefaultScope, ViewerKind, ViewerMatcher,
    ViewerOrigin, ViewerSnapshot, ViewerSpec,
};
use aethereal_data::{KindKey, KindName, Str, text};

/// Display row for one configured file viewer default inside `Settings -> File Viewers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerDefaultRowItem {
    pub id: u64,
    pub scope_label: Str,
    pub matcher_label: Str,
    pub viewer_label: Str,
}

/// Display row for one registered actor file viewer inside `Settings -> File Viewers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredViewerRowItem {
    pub id: u64,
    pub label: Str,
    pub actor_kind: Str,
    pub origin_label: Str,
    pub matchers_label: Str,
    pub probe_pin_label: Str,
}

/// Formats a [`ViewerDefaultScope`] as a concise badge label.
#[must_use]
pub fn format_viewer_scope(scope: ViewerDefaultScope) -> Str {
    match scope {
        ViewerDefaultScope::Studio => Str::from_static("Studio"),
        ViewerDefaultScope::Project(project) => text!("Project #{}", project.number()),
    }
}

/// Formats a [`ViewerMatcher`] using deployed stage manifests and known kind names when available.
#[must_use]
pub fn format_viewer_matcher_with_kinds(
    matcher: &ViewerMatcher,
    stages: &[StageManifest],
    known_kinds: &[KindName],
) -> Str {
    match matcher {
        ViewerMatcher::Extension(ext) => text!("*.{}", ext.as_str()),
        ViewerMatcher::Kind(key) => {
            for stage in stages {
                if let StageInputKind::BlobKind(name) = &stage.input {
                    if KindKey::name(name) == *key {
                        return Str::copy_str(name.as_str());
                    }
                }
            }
            for name in known_kinds {
                if KindKey::name(name) == *key {
                    return Str::copy_str(name.as_str());
                }
            }
            let b = key.plain_bytes();
            text!(
                "Kind ({:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x})",
                b[0],
                b[1],
                b[2],
                b[3],
                b[4],
                b[5],
                b[6],
                b[7]
            )
        }
        ViewerMatcher::AnyEnvelope => Str::from_static("Any Envelope"),
    }
}

/// Formats a [`ViewerKind`] into its human-readable viewer display name.
#[must_use]
pub fn format_viewer_kind(kind: &ViewerKind, specs: &[ViewerSpec]) -> Str {
    match kind {
        ViewerKind::Builtin(builtin) => Str::from_static(builtin.label()),
        ViewerKind::Actor(actor_kind) => specs
            .iter()
            .find(|spec| spec.actor_kind == *actor_kind)
            .map_or_else(|| Str::copy_str(actor_kind.as_str()), |spec| spec.label.clone()),
    }
}

impl Settings {
    /// Subscribes directly to `Viewers` on startup so registered viewers and defaults populate immediately.
    pub fn start_viewers_subscription(&self, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if let Some(viewers) = self.services.viewers.target() {
            turn.to(viewers).send(&SubscribeViewers)?;
        }

        Ok(())
    }

    /// Applies a live [`ViewerSnapshot`] delivered directly by `Viewers`.
    pub fn on_viewer_snapshot(&mut self, snapshot: ViewerSnapshot) {
        self.viewer = snapshot;
    }

    fn send_viewer_action(&mut self, action: &ViewerAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            if let ViewerAction::ClearDefault { scope, matcher } = action {
                self.viewer.defaults.retain(|entry| !(entry.scope == *scope && entry.matcher == *matcher));
            }
            return Ok(());
        }
        if let Some(viewers) = self.services.viewers.target() {
            turn.to(viewers).send(action)?;
        }

        Ok(())
    }
}

#[aethereal_ui::events]
impl Settings {
    /// Whether `Settings -> File Viewers` is the active Settings tab.
    #[must_use]
    pub const fn is_settings_tab_file_viewers(&self) -> bool {
        matches!(self.tab, SettingsTab::FileViewers)
    }

    /// Switches Settings to the `File Viewers` tab.
    pub fn select_settings_tab_file_viewers(&mut self) {
        self.tab = SettingsTab::FileViewers;
    }

    /// Whether any custom project/studio viewer defaults are currently configured.
    #[must_use]
    pub fn has_viewer_defaults(&self) -> bool {
        !self.viewer.defaults.is_empty()
    }

    /// Whether any custom actor viewers are currently registered.
    #[must_use]
    pub fn has_registered_viewers(&self) -> bool {
        !self.viewer.registered.is_empty()
    }

    /// Count badge shown beside `File Viewers` in the Settings nav rail when custom viewers are registered.
    #[must_use]
    pub fn settings_viewer_count_label(&self) -> Str {
        text!("{}", self.viewer.registered.len())
    }

    /// Projected configured defaults table rows for `Settings -> File Viewers`.
    #[must_use]
    pub fn viewer_default_rows(&self) -> Vec<ViewerDefaultRowItem> {
        let specs = &self.viewer.registered;
        let stages = &self.viewer.stages;
        let known_kinds = &self.viewer.known_kinds;
        self.viewer
            .defaults
            .iter()
            .enumerate()
            .map(|(index, entry)| ViewerDefaultRowItem {
                id: u64::try_from(index).unwrap_or(u64::MAX),
                scope_label: format_viewer_scope(entry.scope),
                matcher_label: format_viewer_matcher_with_kinds(&entry.matcher, stages, known_kinds),
                viewer_label: format_viewer_kind(&entry.viewer, specs),
            })
            .collect()
    }

    /// Projected registered actor viewers for `Settings -> File Viewers`.
    #[must_use]
    pub fn registered_viewer_rows(&self) -> Vec<RegisteredViewerRowItem> {
        let stages = &self.viewer.stages;
        let known_kinds = &self.viewer.known_kinds;
        self.viewer
            .registered
            .iter()
            .enumerate()
            .map(|(index, spec)| {
                let origin_label = match spec.origin {
                    ViewerOrigin::Studio => Str::from_static("Studio"),
                    ViewerOrigin::Project(project) => text!("Project #{}", project.number()),
                };
                let matchers_joined: Vec<String> = spec
                    .matchers
                    .iter()
                    .map(|matcher| {
                        String::from(format_viewer_matcher_with_kinds(matcher, stages, known_kinds).as_str())
                    })
                    .collect();
                let probe_pin_label = if spec.supports_probe_pin {
                    Str::from_static("Semantic :pin_N:")
                } else {
                    Str::from_static("2D :pin_N:")
                };
                RegisteredViewerRowItem {
                    id: u64::try_from(index).unwrap_or(u64::MAX),
                    label: spec.label.clone(),
                    actor_kind: Str::copy_str(spec.actor_kind.as_str()),
                    origin_label,
                    matchers_label: Str::copy_str(&matchers_joined.join(" · ")),
                    probe_pin_label,
                }
            })
            .collect()
    }

    /// Resets the configured file viewer default at `index`.
    pub fn clear_viewer_default_at(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(entry) = self.viewer.defaults.get(idx).cloned() else {
            return Ok(());
        };
        self.send_viewer_action(&ViewerAction::ClearDefault { scope: entry.scope, matcher: entry.matcher }, turn)
    }
}
