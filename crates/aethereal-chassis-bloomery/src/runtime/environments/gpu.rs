//! Bloomery host-supplied offscreen GPU & UI verification capability provider (`Screens`) for ADR-0077 Phase B.

use super::{BloomeryJournalModuleResolver, BloomeryJournalOverlay, BloomeryTreeOverlay};
use aethereal_actor::{Guests, Table};
use aethereal_bloomery_journal::{JournalSettings, Vault};
use aethereal_data::{ActorId, ActorPath, Kind, KindName, PathSegment, text};
use aethereal_environments::{CapabilityProvider, ChildEngineBuilder, EnvironmentHost, ProviderError};
use aethereal_library::Library;
use aethereal_substrate::{Clock, root_id};
use aethereal_ui::{Screens, ScreensConfig};
use std::sync::Arc;
use std::vec;
use std::vec::Vec;

/// Capability kind name registered for [`BloomeryScreensProvider`] (`CapabilitySpec::Custom`).
pub const BLOOMERY_SCREENS_KIND: KindName = KindName::new("bloomery.env.screens");

/// [`CapabilityProvider`] that installs Bloomery's dynamic [`Screens`] board root onto a GPU child `Engine`'s virtual
/// offscreen window so compiled WASM scenarios can pin, drive (`SandboxInput`), inspect (`InspectScreen`), and capture
/// (`ReadFrame`) real UI screens in full isolation (ADR-0059, ADR-0077 Phase B).
pub struct BloomeryScreensProvider;

impl CapabilityProvider for BloomeryScreensProvider {
    fn kind(&self) -> KindName {
        BLOOMERY_SCREENS_KIND
    }

    fn drawn_roots(&self) -> Vec<ActorId> {
        vec![root_id(&PathSegment::new(Screens::<()>::NAME, &()))]
    }

    fn install(&self, _config: &[u8], builder: &mut ChildEngineBuilder<'_>) -> Result<(), ProviderError> {
        let Some(window) = builder.primary_window() else {
            return Err(ProviderError::Failed(text!(
                "capability `{BLOOMERY_SCREENS_KIND}` requires `CapabilitySpec::Render`"
            )));
        };

        let library_path = ActorPath::from_root(&PathSegment::new(Library::NAME, &()));
        if Table::resolve(builder.engine_mut().table(), &library_path).is_none() {
            return Err(ProviderError::Failed(text!(
                "capability `{BLOOMERY_SCREENS_KIND}` requires `CapabilitySpec::Library`"
            )));
        }

        builder
            .add_root::<Screens<()>>(&(), ScreensConfig { window })
            .map_err(|refused| ProviderError::Failed(text!("could not start child Screens root: {refused:?}")))?;

        Ok(())
    }
}

/// Builds a Bloomery [`EnvironmentHost`] combining all CPU providers (`Files`, `Library`, `Daemons`, `AudioSilent`,
/// [`BloomeryTreeOverlay`], [`BloomeryJournalOverlay`]) with shared-GPU offscreen `Render` and
/// [`BloomeryScreensProvider`] for isolated UI verification parity (ADR-0077 Phase B).
#[must_use]
pub fn bloomery_gpu_environment_host(
    guests: Arc<dyn Guests>,
    clock: Arc<dyn Clock + Send + Sync>,
    parent_vault: Arc<dyn Vault>,
    journal_settings: JournalSettings,
    device: wgpu::Device,
    queue: wgpu::Queue,
) -> EnvironmentHost {
    EnvironmentHost::builder()
        .with_guests(guests)
        .with_clock(clock)
        .with_shared_gpu(device, queue)
        .with_module_resolver(Arc::new(BloomeryJournalModuleResolver::new(Arc::clone(&parent_vault))))
        .register_host_mount(Arc::new(BloomeryTreeOverlay::new(Arc::clone(&parent_vault))))
        .register_capability(Arc::new(BloomeryJournalOverlay::new(parent_vault, journal_settings)))
        .register_capability(Arc::new(BloomeryScreensProvider))
        .build()
}
