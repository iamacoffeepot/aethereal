//! Pre-run Capability & Trust Review view-model getters and offscreen fixture for `.bloom` bundles.

use super::{BloomActorItem, BloomCapabilityItem, BloomModalState};
use crate::Desk;
use aethereal_bloomery_bundle::{
    BloomEntry, BloomInspection, BloomLayer, BloomManifest, BloomVersion, BundleMode, CURRENT_FORMAT_VERSION,
    CapabilityTier, DeclaredActor, DeclaredCapability,
};
use aethereal_data::{KindName, Str, text};

impl Desk {
    /// Project title shown in the Capability & Trust Review modal header.
    #[must_use]
    pub fn bloom_trust_title(&self) -> Str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => inspection.manifest.title.clone(),
            _ => Str::empty(),
        }
    }

    /// Bundle mode badge label shown in the Capability & Trust Review modal header.
    #[must_use]
    pub fn bloom_trust_mode_label(&self) -> &'static str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => match inspection.manifest.mode {
                BundleMode::Hybrid => "Hybrid",
                BundleMode::PlayOnly => "Play-Only",
                BundleMode::SourceOnly => "Source-Only",
            },
            _ => "",
        }
    }

    /// Subtitle line (`id • vX.Y.Z • by Author`) shown in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_subtitle(&self) -> Str {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Str::empty();
        };
        let m = &inspection.manifest;
        if m.author.as_str().is_empty() {
            text!("{} • v{}", m.id, m.version)
        } else {
            text!("{} • v{} • by {}", m.id, m.version, m.author)
        }
    }

    /// Optional description line in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_description(&self) -> Str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => inspection.manifest.description.clone(),
            _ => Str::empty(),
        }
    }

    /// Whether the Trust Review modal has a non-empty description.
    #[must_use]
    pub fn bloom_trust_has_description(&self) -> bool {
        matches!(
            &self.drawer_cache.bloom_modal,
            BloomModalState::TrustReview { inspection, .. } if !inspection.manifest.description.is_empty()
        )
    }

    /// Payload summary line (`WASM: ... • Source: ...`).
    #[must_use]
    pub fn bloom_trust_payload_summary(&self) -> Str {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Str::empty();
        };
        let wasm_part = if inspection.wasm_bytes == 0 {
            Str::from_static("No prebuilt .wasm")
        } else {
            text!("WASM {}", super::format_byte_size(inspection.wasm_bytes))
        };
        let source_part = if inspection.source_file_count == 0 {
            Str::from_static("No editable source")
        } else {
            text!(
                "{} source files ({})",
                inspection.source_file_count,
                super::format_byte_size(inspection.source_bytes)
            )
        };
        text!("{wasm_part}  •  {source_part}")
    }

    /// Entry screen summary line (`Entry: pin ... -> kind ...`).
    #[must_use]
    pub fn bloom_trust_entry_summary(&self) -> Str {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Str::empty();
        };
        let entry = &inspection.manifest.entry;
        text!("Entry pin '{}'  →  {} ({})", entry.pin_name, entry.actor_kind, entry.layer)
    }

    /// Whether the inspected `.bloom` bundle declares any Elevated host capabilities.
    #[must_use]
    pub fn bloom_trust_has_elevated(&self) -> bool {
        matches!(
            self.drawer_cache.bloom_modal,
            BloomModalState::TrustReview { ref inspection, .. } if inspection.has_elevated_capabilities
        )
    }

    /// Trust summary copy displayed in the colored audit banner.
    #[must_use]
    pub fn bloom_trust_banner_copy(&self) -> &'static str {
        if self.bloom_trust_has_elevated() {
            "Elevated host capabilities declared — review before running this bundle."
        } else {
            "Standard UI, audio & stage capabilities only — no host network, filesystem, process, or secret access."
        }
    }

    /// Declared actor list rendered in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_actors(&self) -> Vec<BloomActorItem> {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Vec::new();
        };
        inspection
            .declared_actors
            .iter()
            .enumerate()
            .map(|(index, actor)| BloomActorItem {
                index: index as u64,
                name: Str::copy_str(actor.name.as_str()),
                meta: Str::from_owned(format!("{} deps • {} handlers", actor.dependency_count, actor.handler_count)),
            })
            .collect()
    }

    /// Whether the Trust Review modal has any declared actors to show.
    #[must_use]
    pub fn bloom_trust_has_actors(&self) -> bool {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => !inspection.declared_actors.is_empty(),
            _ => false,
        }
    }

    /// Declared host capabilities rendered in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_capabilities(&self) -> Vec<BloomCapabilityItem> {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Vec::new();
        };
        inspection
            .capabilities
            .iter()
            .enumerate()
            .map(|(index, cap)| {
                let elevated = cap.tier == CapabilityTier::Elevated;
                BloomCapabilityItem {
                    index: index as u64,
                    badge: if elevated {
                        text!("ELEVATED")
                    } else {
                        text!("STANDARD")
                    },
                    root_kind: Str::copy_str(cap.root_kind.as_str()),
                    label: cap.label.clone(),
                    elevated,
                }
            })
            .collect()
    }

    /// Whether the Trust Review modal has any declared capabilities to list.
    #[must_use]
    pub fn bloom_trust_has_capabilities(&self) -> bool {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => !inspection.capabilities.is_empty(),
            _ => false,
        }
    }

    /// Error message shown in the Trust Review modal if `import_bloom` fails.
    #[must_use]
    pub fn bloom_trust_error(&self) -> Str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { error, .. } => Str::copy_str(error),
            _ => Str::empty(),
        }
    }

    /// Whether [`Self::bloom_trust_error`] is non-empty.
    #[must_use]
    pub fn bloom_trust_has_error(&self) -> bool {
        matches!(
            &self.drawer_cache.bloom_modal,
            BloomModalState::TrustReview { error, .. } if !error.is_empty()
        )
    }

    /// Whether the Trust Review modal's `Open & Run` button is enabled.
    #[must_use]
    pub fn bloom_trust_can_confirm(&self) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::TrustReview { importing: false, .. })
    }

    /// Label for the Trust Review primary confirmation button.
    #[must_use]
    pub fn bloom_trust_confirm_label(&self) -> &'static str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { importing: true, .. } => "Opening...",
            BloomModalState::TrustReview { inspection, .. } if inspection.manifest.mode == BundleMode::SourceOnly => {
                "Import Source"
            }
            _ => "Open & Run",
        }
    }

    /// Populates the `fixture-bloom` offscreen sandbox fixture with a realistic Capability & Trust Review modal.
    pub fn seed_bloom_fixture(&mut self, now_seconds: u64) {
        self.seed_chat_fixture(now_seconds);
        let entry_kind = KindName::parse("community.synth_pad").unwrap_or_else(|| KindName::new("bloomery.pong"));
        let inspection = BloomInspection {
            manifest: BloomManifest {
                format_version: CURRENT_FORMAT_VERSION,
                id: text!("synth-pad"),
                title: text!("Modular Synth Pad"),
                version: BloomVersion { major: 1, minor: 2, patch: 0 },
                author: text!("K. Sato"),
                description: text!(
                    "Interactive polyphonic synth pad with live waveform visualizer and preset sharing."
                ),
                min_bloomery_version: BloomVersion { major: 0, minor: 1, patch: 0 },
                mode: BundleMode::Hybrid,
                entry: BloomEntry {
                    pin_name: text!("synth-pad"),
                    actor_kind: entry_kind.clone(),
                    layer: BloomLayer::Board,
                },
                crate_dir: text!("."),
                thumbnail_svg: None,
                viewers: Vec::new(),
            },
            wasm_bytes: 342_512,
            wasm_digest: None,
            source_file_count: 14,
            source_bytes: 48_920,
            declared_actors: vec![DeclaredActor { name: entry_kind, dependency_count: 3, handler_count: 7 }],
            capabilities: vec![
                DeclaredCapability {
                    root_kind: KindName::new("aether.ui.cork_board"),
                    tier: CapabilityTier::Standard,
                    label: text!("Screen & UI rendering"),
                },
                DeclaredCapability {
                    root_kind: KindName::new("aether.window.windows"),
                    tier: CapabilityTier::Standard,
                    label: text!("Window input & resize events"),
                },
                DeclaredCapability {
                    root_kind: KindName::new("aether.http.http"),
                    tier: CapabilityTier::Elevated,
                    label: text!("Outbound HTTP network requests"),
                },
            ],
            has_elevated_capabilities: true,
        };
        self.set_bloom_modal(BloomModalState::TrustReview {
            path: String::from("/Users/shared/Downloads/synth-pad.bloom"),
            inspection: Box::new(inspection),
            importing: false,
            error: String::new(),
        });
    }
}
