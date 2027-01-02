//! Deployed [`AgentSet`] (`ACTIVE_AGENTS` / `agents/active`) manifest validator and safe `Library::PublishBytes`
//! group publishing state machine (Bloomery ADR-0005 §2.1).
//!
//! Mirrors `ViewerBridge`'s `ACTIVE_STAGES` loader: each bundle in `AgentSet` is validated against both
//! `bloomery.agents` and `aethereal.declared` via [`read_agent_manifest`], waited behind `Library::Defaults` so
//! `Library` is open, and published one module per `PublishBytes` group so a single refused module never blocks
//! sibling agent bundles.

use aethereal_actor::{Bytes, Level, Turn};
use aethereal_bloomery_agent::{
    AgentManifest, AgentManifestError, AgentSet, declared_offers_tooling, read_agent_manifest,
};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Bound, Budget, Digest, FixedStr, Key, Kind, KindName, Plain, from_bytes};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum decode budget for journal entries and [`AgentSet`], and minimum budget per agent bundle.
pub const AGENT_JOURNAL_DECODE_BUDGET_BYTES: usize = 2 * 1024 * 1024;

/// One deployed `#[agent]` archetype validated from a `.wasm` bundle in `ACTIVE_AGENTS`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.deployed_agent")]
pub struct DeployedAgent {
    /// Bundle key inside [`AgentSet`].
    pub bundle_key: FixedStr<64>,
    /// Content-addressed `.wasm` module blob in the journal.
    pub module: Ref<Blob>,
    /// Validated `bloomery.agents` manifest entry.
    pub manifest: AgentManifest,
    /// Whether this actor declared `Tooling` (`Call -> Called`) in `aethereal.declared`.
    pub offers_tooling: bool,
}

/// One validated bundle queued while reading all entries of an [`AgentSet`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.loaded_bundle")]
pub struct LoadedAgentBundle {
    pub key: FixedStr<64>,
    pub module: Ref<Blob>,
    pub agents: Vec<DeployedAgent>,
}

/// One validated `.wasm` module waiting to be published as its own `Library::PublishBytes` group.
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.unpublished_module")]
pub struct UnpublishedAgentModule {
    pub key: FixedStr<64>,
    pub module: Ref<Blob>,
    pub wasm: Bytes,
}

/// Observed or loaded [`AgentSet`] artifact reference tracked by [`AgentBundleLoader`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.agent_set_ref")]
pub enum AgentSetRef {
    /// No [`AgentSet`] head has been observed or loaded yet.
    #[default]
    Unseen,
    /// Pointing at this content-addressed [`AgentSet`] artifact.
    At(Ref<AgentSet>),
}

/// Whether `Library::PublishBytes` is currently publishing an [`AgentSet`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.agent_publishing")]
pub enum AgentPublishing {
    #[default]
    Idle,
    Underway,
}

/// Deduplication key for one failed `ACTIVE_AGENTS` bundle validation or publish alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.failed_agent_bundle")]
pub struct FailedAgentBundle {
    pub key: FixedStr<64>,
    pub module_digest: Digest,
}

impl Key for FailedAgentBundle {}

/// Tracks journal scanning and safe `Library::PublishBytes` publishing for `ACTIVE_AGENTS` (`agents/active`).
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.bundle_loader")]
pub struct AgentBundleLoader {
    pub latest_agent_set: AgentSetRef,
    pub loaded_agent_set: AgentSetRef,
    pub agent_set_generation: u64,
    pub pending_bundles_remaining: u32,
    pub pending_bundles: Vec<LoadedAgentBundle>,
    pub unpublished_modules: Vec<UnpublishedAgentModule>,
    pub published_modules: BTreeMap<FixedStr<64>, Ref<Blob>>,
    pub reported_failed_bundles: BTreeSet<FailedAgentBundle>,
    pub publishing: AgentPublishing,
    pub deployed_agents: Vec<DeployedAgent>,
}

impl Default for AgentBundleLoader {
    fn default() -> Self {
        Self {
            latest_agent_set: AgentSetRef::Unseen,
            loaded_agent_set: AgentSetRef::Unseen,
            agent_set_generation: 0,
            pending_bundles_remaining: 0,
            pending_bundles: Vec::new(),
            unpublished_modules: Vec::new(),
            published_modules: BTreeMap::new(),
            reported_failed_bundles: BTreeSet::new(),
            publishing: AgentPublishing::Idle,
            deployed_agents: Vec::new(),
        }
    }
}

impl AgentBundleLoader {
    /// Validates one fetched `.wasm` bundle blob from `AgentSet` and queues it for publishing when not already live.
    pub fn keep_bundle<A>(
        &mut self,
        key: FixedStr<64>,
        module: Ref<Blob>,
        payload: &Bytes,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), AgentManifestError>
    where
        A: aethereal_actor::Actor,
    {
        let bytes = turn.read(payload);
        let budget_bytes = bytes.len().saturating_mul(4).max(AGENT_JOURNAL_DECODE_BUDGET_BYTES);
        let mut budget = Budget::new(budget_bytes);
        let wasm = match from_bytes::<Blob>(bytes, &mut budget) {
            Ok(Blob(raw)) => raw,
            Err(_) => bytes.to_vec(),
        };

        let manifest = read_agent_manifest(&wasm)?;
        let mut deployed = Vec::with_capacity(manifest.agents.len());
        for entry in manifest.agents {
            let offers_tooling = declared_offers_tooling(&wasm, &entry.actor_kind).unwrap_or(false);
            deployed.push(DeployedAgent { bundle_key: key, module, manifest: entry, offers_tooling });
        }

        self.pending_bundles.push(LoadedAgentBundle { key, module, agents: deployed });
        if self.published_modules.get(&key) == Some(&module) {
            return Ok(());
        }

        match turn.put(wasm) {
            Ok(wasm_bytes) => {
                self.unpublished_modules.push(UnpublishedAgentModule { key, module, wasm: wasm_bytes });
            }
            Err(refused) => {
                turn.log(Level::Warn, format_args!("agent bundle `{key}` was not buffered for publish: {refused:?}"));
            }
        }

        Ok(())
    }

    /// Finalizes `pending_bundles` into `deployed_agents`, sorted deterministically by bundle key and deduplicated by
    /// `actor_kind`.
    pub fn finish_load(&mut self) {
        self.pending_bundles.sort_by(|a, b| a.key.as_str().cmp(b.key.as_str()));
        let mut deployed = Vec::new();
        let mut seen_kinds = BTreeSet::new();
        for bundle in self.pending_bundles.drain(..) {
            for agent in bundle.agents {
                if seen_kinds.insert(agent.manifest.actor_kind.clone()) {
                    deployed.push(agent);
                }
            }
        }
        self.deployed_agents = deployed;
    }

    /// Records that `module` for `key` was accepted by `Library::PublishBytes`.
    pub fn mark_published(&mut self, key: FixedStr<64>, module: Ref<Blob>) {
        self.published_modules.insert(key, module);
    }

    /// Records `(key, module.digest())` as reported and returns `true` only the first time this failed bundle is seen.
    pub fn record_bundle_failure_alert(&mut self, key: FixedStr<64>, module: Ref<Blob>) -> bool {
        self.reported_failed_bundles.insert(FailedAgentBundle { key, module_digest: module.digest() })
    }

    /// Sorts pending modules deterministically so each module publishes in its own `Library::PublishBytes` group.
    pub fn prepare_publish_queue(&mut self) {
        self.unpublished_modules.sort_by_key(|unpublished| unpublished.key);
    }
}

impl AgentBundleLoader {
    /// Looks up the validated [`AgentManifest`] for `archetype` from the currently deployed `ACTIVE_AGENTS` set
    /// (upgrading the lightweight `bloomery.agent.default` stub onto `DefaultAgent` when published).
    #[must_use]
    pub fn manifest_for(&self, archetype: &KindName) -> Option<&AgentManifest> {
        if let Some(found) = self.deployed_agents.iter().find(|entry| entry.manifest.actor_kind == *archetype) {
            return Some(&found.manifest);
        }
        if *archetype == aethereal_bloomery_agent::DefaultAgent::NAME {
            return self
                .deployed_agents
                .iter()
                .find(|entry| entry.manifest.actor_kind == aethereal_bloomery_agents::DefaultAgent::NAME)
                .map(|entry| &entry.manifest);
        }
        None
    }

    /// Returns the validated [`AgentManifest`] for live `HumanActor`, once `ACTIVE_AGENTS` has loaded.
    #[must_use]
    pub fn human_manifest(&self) -> Option<&AgentManifest> {
        self.manifest_for(&aethereal_bloomery_agents::HumanActor::NAME)
    }
}
