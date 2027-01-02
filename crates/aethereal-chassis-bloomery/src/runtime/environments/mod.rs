//! Bloomery host-supplied CPU capability providers for ADR-0077 sandboxed environments:
//! - [`BloomeryTreeOverlay`]: seeds an isolated child `Files` mount from a content-addressed [`Ref<Tree>`] read out of
//!   the parent [`Vault`] (read-only or copy-on-write RAM overlay with [`OverlayPersistence::ReturnDiff`]).
//! - [`BloomeryJournalOverlay`]: installs a child [`Journal`] root backed by [`OverlayVault`] (`EmptyMemory` or
//!   `ParentSnapshotOverlay` frozen at the parent's current `Seq` watermark).
//! - [`bloomery_cpu_environment_host`]: shared host-wiring helper combining Bloomery's CPU capability providers with
//!   `Library`, `Daemons`, `Files`, and `AudioSilent`.

mod blueprint;
mod gpu;
#[cfg(test)]
mod tests;
mod tools;

pub use aethereal_bloomery_programs::{
    CaptureEnvironmentImage, CaptureLongest, CloseEnvironmentInput, ClosedEnvironmentOutput, ControlEnvironmentStage,
    ControlStageActorTool, DriveEnvironmentScreen, EnvironmentActorLogs, EnvironmentPinSelection,
    EnvironmentScreenInfo, EnvironmentStageCommand, InspectEnvironment, InspectFocus, ListEnvironmentsInput,
    OpenBuildEnvironment, OpenScreenEnvironment, ReadEnvironmentLogs, ToolOverlayFile,
};
pub use blueprint::{
    BloomeryEnvironments, BloomeryEnvironmentsSettings, BloomeryJournalModuleResolver, bloomery_studio_environment_host,
};
pub use gpu::{
    BLOOMERY_SCREENS_CONTROL_STAGE_CMD, BLOOMERY_SCREENS_DRIVE_CMD, BLOOMERY_SCREENS_INSPECT_CMD,
    BLOOMERY_SCREENS_KIND, BLOOMERY_SCREENS_LOGS_CMD, BLOOMERY_SCREENS_PIN_CMD, BloomeryScreensProvider,
    ControlStageCmd, DriveScreenCmd, InspectScreenCmd, PinScreenCmd, ReadLogsCmd, StageBusSeed,
    bloomery_gpu_environment_host, register_bloomery_screen_commands,
};
pub use tools::{
    CaptureEnvironmentInput, CapturedEnvironmentOutput, DriveEnvironmentInput, EnvironmentScreenTools,
    EnvironmentScreenToolsConfig, EnvironmentTools, EnvironmentToolsConfig, OpenEnvironmentInput,
    ResetEnvironmentInput, ResizeEnvironmentInput, SetEnvironmentPlaybackInput, StepEnvironmentInput,
    ToolJournalOverlay, ToolModuleSource, ToolTreeOverlay,
};

use aethereal_actor::{Guests, Service};
use aethereal_bloomery_journal::{Blob, Found, Journal, JournalSettings, OverlayVault, Ref, Vault};
use aethereal_bloomery_tree::{Node, Tree};
use aethereal_data::{Budget, FilePath, KindName, Plain, from_bytes, from_framed_bytes, text};
use aethereal_environments::{
    CapabilityProvider, ChildEngineBuilder, EnvironmentHost, FilesAccess, HostMountProvider, ProviderError,
    RawSeededFile, SeededMount,
};
use aethereal_files::Mount;
use aethereal_substrate::Clock;
use std::sync::Arc;
use std::vec::Vec;

/// Capability kind name registered for [`BloomeryTreeOverlay`] (`FilesCapability::HostMount`).
pub const BLOOMERY_TREE_OVERLAY_KIND: KindName = KindName::new("bloomery.env.tree_overlay");

/// Capability kind name registered for [`BloomeryJournalOverlay`] (`CapabilitySpec::Custom`).
pub const BLOOMERY_JOURNAL_OVERLAY_KIND: KindName = KindName::new("bloomery.env.journal_overlay");

/// Maximum tree depth walked when seeding a [`BloomeryTreeOverlay`] mount.
const MAX_TREE_DEPTH: usize = 64;

/// Maximum encoded bytes accepted while decoding one `Tree` or `Blob` artifact from the parent vault.
const MAX_ARTIFACT_DECODE_BYTES: usize = 32 << 20;

/// Maximum parameter decode budget for Bloomery capability provider payloads.
const MAX_PROVIDER_PARAMS_BYTES: usize = 64 << 10;

/// Parameters passed to [`BloomeryTreeOverlay`] via `FilesCapability::HostMount::params`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.tree_overlay_params")]
pub struct TreeOverlayParams {
    /// Root directory tree to seed into the child environment's `Save` mount.
    pub tree: Ref<Tree>,
}

/// Journal isolation mode passed to [`BloomeryJournalOverlay`] via `CapabilitySpec::Custom::config`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.journal_overlay_mode")]
pub enum JournalOverlayMode {
    /// Starts with an empty RAM-only [`OverlayVault`] at `Seq::ZERO` (fast default for isolated actor scenarios).
    #[default]
    EmptyMemory,
    /// Reads the parent [`Vault`] up to its current head `Seq` watermark and routes all child writes to RAM at
    /// `watermark + 1, ...` without mutating the parent ledger.
    ParentSnapshotOverlay,
}

/// Shared Bloomery default [`JournalSettings`] used when instantiating a child environment's [`Journal`] root.
#[must_use]
pub fn bloomery_child_journal_settings() -> JournalSettings {
    JournalSettings {
        most_artifact_bytes: 32 << 20,
        most_batch_events: 256,
        most_read_entries: 256,
        ..JournalSettings::default()
    }
}

/// [`HostMountProvider`] that seeds an isolated child `Files` mount from a content-addressed [`Ref<Tree>`] stored in
/// the parent [`Vault`] (ADR-0068, ADR-0077).
pub struct BloomeryTreeOverlay {
    parent_vault: Arc<dyn Vault>,
}

impl BloomeryTreeOverlay {
    /// Creates a tree overlay provider reading immutable [`Tree`] and [`Blob`] artifacts from `parent_vault`.
    #[must_use]
    pub fn new(parent_vault: Arc<dyn Vault>) -> Self {
        Self { parent_vault }
    }

    /// Recursively walks `tree_ref` from `parent_vault` into flat [`RawSeededFile`] entries.
    fn collect_tree(
        &self,
        tree_ref: Ref<Tree>,
        prefix: &str,
        depth: usize,
        out: &mut Vec<RawSeededFile>,
    ) -> Result<(), ProviderError> {
        if depth > MAX_TREE_DEPTH {
            return Err(ProviderError::Failed(text!("tree overlay exceeded maximum depth of {MAX_TREE_DEPTH}")));
        }
        let tree = read_artifact_value::<Tree>(self.parent_vault.as_ref(), tree_ref.digest(), "Tree")?;
        for (name, node) in &tree.entries {
            let rel = if prefix.is_empty() {
                name.as_str().to_owned()
            } else {
                format!("{prefix}/{}", name.as_str())
            };
            match node {
                Node::File(blob_ref) | Node::Executable(blob_ref) => {
                    let blob = read_artifact_value::<Blob>(self.parent_vault.as_ref(), blob_ref.digest(), "Blob")?;
                    let path = FilePath::parse(&rel)
                        .map_err(|err| ProviderError::Failed(text!("invalid tree path `{rel}`: {err:?}")))?;
                    out.push(RawSeededFile { path, bytes: blob.0 });
                }
                Node::Directory(sub_tree) => {
                    self.collect_tree(*sub_tree, &rel, depth.saturating_add(1), out)?;
                }
                Node::Link(link) => match link.target {
                    aethereal_bloomery_tree::LinkTarget::Tree(sub_tree) => {
                        self.collect_tree(sub_tree, &rel, depth.saturating_add(1), out)?;
                    }
                    aethereal_bloomery_tree::LinkTarget::Blob(blob_ref) => {
                        let blob = read_artifact_value::<Blob>(self.parent_vault.as_ref(), blob_ref.digest(), "Blob")?;
                        let path = FilePath::parse(&rel)
                            .map_err(|err| ProviderError::Failed(text!("invalid link path `{rel}`: {err:?}")))?;
                        out.push(RawSeededFile { path, bytes: blob.0 });
                    }
                },
                Node::Symlink(_) => {}
            }
        }

        Ok(())
    }
}

impl HostMountProvider for BloomeryTreeOverlay {
    fn kind(&self) -> KindName {
        BLOOMERY_TREE_OVERLAY_KIND
    }

    fn build_mount(&self, params: &[u8], _access: FilesAccess) -> Result<SeededMount, ProviderError> {
        let decoded: TreeOverlayParams = from_bytes(params, &mut Budget::new(MAX_PROVIDER_PARAMS_BYTES))
            .map_err(|err| ProviderError::Failed(text!("invalid TreeOverlayParams: {err:?}")))?;
        let mut files = Vec::new();
        self.collect_tree(decoded.tree, "", 0, &mut files)?;

        Ok(SeededMount::for_mount(Mount::save(), files))
    }
}

/// [`CapabilityProvider`] that installs an isolated [`Journal`] root backed by [`OverlayVault`] inside a child
/// environment (ADR-0063, ADR-0077).
pub struct BloomeryJournalOverlay {
    parent_vault: Arc<dyn Vault>,
    settings: JournalSettings,
}

impl BloomeryJournalOverlay {
    /// Creates a journal overlay provider backed by `parent_vault` for snapshot mode and configured with `settings`.
    #[must_use]
    pub fn new(parent_vault: Arc<dyn Vault>, settings: JournalSettings) -> Self {
        Self { parent_vault, settings }
    }
}

impl CapabilityProvider for BloomeryJournalOverlay {
    fn kind(&self) -> KindName {
        BLOOMERY_JOURNAL_OVERLAY_KIND
    }

    fn install(&self, config: &[u8], builder: &mut ChildEngineBuilder<'_>) -> Result<(), ProviderError> {
        let mode = if config.is_empty() {
            JournalOverlayMode::EmptyMemory
        } else {
            from_bytes::<JournalOverlayMode>(config, &mut Budget::new(MAX_PROVIDER_PARAMS_BYTES))
                .map_err(|err| ProviderError::Failed(text!("invalid JournalOverlayMode: {err:?}")))?
        };

        let overlay = match mode {
            JournalOverlayMode::EmptyMemory => Arc::new(OverlayVault::empty()),
            JournalOverlayMode::ParentSnapshotOverlay => {
                let watermark = pollster::block_on(self.parent_vault.open())
                    .map_err(|_| ProviderError::Failed(text!("parent vault could not be opened for snapshot")))?;
                Arc::new(OverlayVault::snapshot(Arc::clone(&self.parent_vault), watermark))
            }
        };

        builder.add_service(Service::<dyn Vault>::of(overlay));
        builder
            .add_root::<Journal>(&(), self.settings.config())
            .map_err(|refused| ProviderError::Failed(text!("could not start child Journal root: {refused:?}")))?;

        Ok(())
    }
}

/// Builds a Bloomery CPU [`EnvironmentHost`] with `Files`, `Library`, `Daemons`, `AudioSilent`,
/// [`BloomeryTreeOverlay`], and [`BloomeryJournalOverlay`] registered cleanly over shared host resources (ADR-0077).
#[must_use]
pub fn bloomery_cpu_environment_host(
    guests: Arc<dyn Guests>,
    clock: Arc<dyn Clock + Send + Sync>,
    parent_vault: Arc<dyn Vault>,
    journal_settings: JournalSettings,
) -> EnvironmentHost {
    EnvironmentHost::builder()
        .with_guests(guests)
        .with_clock(clock)
        .register_host_mount(Arc::new(BloomeryTreeOverlay::new(Arc::clone(&parent_vault))))
        .register_capability(Arc::new(BloomeryJournalOverlay::new(parent_vault, journal_settings)))
        .build()
}

/// Reads and decodes one framed artifact of kind `K` from `vault`.
pub(super) fn read_artifact_value<K: aethereal_data::Kind + Plain>(
    vault: &dyn Vault,
    digest: aethereal_data::Digest,
    label: &str,
) -> Result<K, ProviderError> {
    let found = pollster::block_on(vault.read_artifact(digest))
        .map_err(|_| ProviderError::Failed(text!("parent vault failed while reading {label} `{digest}`")))?;
    let Found::Found(stored) = found else {
        return Err(ProviderError::Failed(text!("{label} `{digest}` not found in parent vault")));
    };

    from_framed_bytes::<K>(&stored.framed, &mut Budget::new(MAX_ARTIFACT_DECODE_BYTES))
        .map_err(|err| ProviderError::Failed(text!("could not decode {label} `{digest}`: {err:?}")))
}
