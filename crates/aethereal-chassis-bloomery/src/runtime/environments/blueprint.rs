//! Shared Bloomery root-wiring blueprint and live Studio [`Boot`] adapter for [`Environments`] (ADR-0077 §8 Q3).
//!
//! Centralizes the shared [`EnvironmentHost`] wiring (shared `Guests`, monotonic `Clock`, `SharedGpuHandle`,
//! `BloomeryTreeOverlay`, `BloomeryJournalOverlay`, `BloomeryScreensProvider`, and
//! `BloomeryJournalModuleResolver`) so live Bloomery Studio and isolated child `Environments` stay in sync without
//! harness drift.

use super::{
    BloomeryJournalOverlay, BloomeryScreensProvider, BloomeryTreeOverlay, bloomery_child_journal_settings,
    read_artifact_value, register_bloomery_screen_commands,
};
use crate::host::ParentVault;
use aethereal_actor::{ActorRef, Guests};
use aethereal_bloomery_journal::{Blob, JournalSettings, Vault};
use aethereal_chassis_headless::Monotonic;
use aethereal_data::{Digest, Plain};
use aethereal_environments::{
    DEFAULT_MAX_CONCURRENT_CPU, DEFAULT_MAX_CONCURRENT_GPU, DEFAULT_MAX_SESSIONS, EnvironmentHost, Environments,
    EnvironmentsConfig, ModuleResolver, ParentRenderer, ProviderError,
};
use aethereal_render::{Renderer, SharedGpuHandle};
use aethereal_substrate::{Boot, Bootstrapping, Clock, Host, Unbuilt};
use std::sync::Arc;
use std::vec::Vec;

/// Content-addressed [`ModuleResolver`] resolving [`ModuleSource::Digest`](aethereal_environments::ModuleSource::Digest)
/// directly from Bloomery's parent [`Vault`] (`Blob` artifacts, ADR-0063, ADR-0077).
pub struct BloomeryJournalModuleResolver {
    parent_vault: Arc<dyn Vault>,
}

impl BloomeryJournalModuleResolver {
    /// Creates a module resolver reading immutable `Blob` `.wasm` artifacts from `parent_vault`.
    #[must_use]
    pub fn new(parent_vault: Arc<dyn Vault>) -> Self {
        Self { parent_vault }
    }
}

impl ModuleResolver for BloomeryJournalModuleResolver {
    fn resolve(&self, digest: Digest) -> Result<Vec<u8>, ProviderError> {
        let Blob(bytes) = read_artifact_value::<Blob>(self.parent_vault.as_ref(), digest, "WasmBlob")?;

        Ok(bytes)
    }
}

/// Shared Bloomery Studio [`EnvironmentHost`] blueprint wiring all CPU, journal, tree-overlay, shared-GPU,
/// `Screens`, and content-addressed module resolution capabilities from live host resources
/// (ADR-0077 Phase C1).
#[must_use]
pub fn bloomery_studio_environment_host(
    guests: Arc<dyn Guests>,
    clock: Arc<dyn Clock + Send + Sync>,
    parent_vault: Arc<dyn Vault>,
    journal_settings: JournalSettings,
    gpu: &SharedGpuHandle,
) -> EnvironmentHost {
    let builder = EnvironmentHost::builder()
        .with_guests(guests)
        .with_clock(clock)
        .with_shared_gpu_handle(gpu)
        .with_module_resolver(Arc::new(BloomeryJournalModuleResolver::new(Arc::clone(&parent_vault))))
        .register_host_mount(Arc::new(BloomeryTreeOverlay::new(Arc::clone(&parent_vault))))
        .register_capability(Arc::new(BloomeryJournalOverlay::new(parent_vault, journal_settings)))
        .register_capability(Arc::new(BloomeryScreensProvider));

    register_bloomery_screen_commands(builder).build()
}

/// Startup settings for Bloomery Studio's live [`Environments`] root (`--environments.*`, ADR-0028, ADR-0077).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.environments.settings")]
#[settings]
pub struct BloomeryEnvironmentsSettings {
    /// Maximum concurrent CPU-only environment runs.
    #[flag]
    pub max_concurrent_cpu: u32,
    /// Maximum concurrent GPU-backed environment runs or steps (default `1` to protect 60 Hz presentation).
    #[flag]
    pub max_concurrent_gpu: u32,
    /// Maximum concurrent live interactive playtest sessions (default `4`).
    #[flag]
    pub max_sessions: u32,
}

impl Default for BloomeryEnvironmentsSettings {
    fn default() -> Self {
        Self {
            max_concurrent_cpu: DEFAULT_MAX_CONCURRENT_CPU,
            max_concurrent_gpu: DEFAULT_MAX_CONCURRENT_GPU,
            max_sessions: DEFAULT_MAX_SESSIONS,
        }
    }
}

/// Live Studio [`Boot`] adapter standing up [`Environments`] over the parent `Renderer`'s [`SharedGpuHandle`],
/// [`ParentVault`], and shared [`Guests`] runtime (ADR-0029, ADR-0077 Phase C1).
pub struct BloomeryEnvironments;

impl<H: Host> Boot<H> for BloomeryEnvironments {
    type Root = Environments;
    const SECTION: &'static str = "environments";
    type Settings = BloomeryEnvironmentsSettings;
    type Needs = (SharedGpuHandle, ActorRef<Renderer>, ParentVault);
    type Provides = ();

    async fn bootstrap(
        settings: BloomeryEnvironmentsSettings,
        (gpu, renderer, parent_vault): (SharedGpuHandle, ActorRef<Renderer>, ParentVault),
        cx: &mut Bootstrapping<'_, H, Environments>,
    ) -> Result<(), Unbuilt> {
        let host = bloomery_studio_environment_host(
            cx.guests(),
            Arc::new(Monotonic::new()),
            parent_vault.vault(),
            bloomery_child_journal_settings(),
            &gpu,
        );
        let given_host = cx.hand(host);
        cx.begin(
            &(),
            EnvironmentsConfig {
                host: given_host,
                max_concurrent_cpu: settings.max_concurrent_cpu,
                max_concurrent_gpu: settings.max_concurrent_gpu,
                max_sessions: settings.max_sessions,
                parent_renderer: ParentRenderer::Present(renderer),
            },
        )?;

        Ok(())
    }
}
