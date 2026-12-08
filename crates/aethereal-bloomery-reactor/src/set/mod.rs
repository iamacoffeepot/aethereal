//! Whole-set static validation, topology extraction, and atomic `ReactorSet` planning (`plan` / `apply` / rollback)
//! (ADR-0065).
//!
//! [`validate_reactor_set`] checks a proposed [`ReactorSet`] against its resolved bundle manifests and config artifact
//! metadata before any `Head<ReactorSet>` moves, catching missing bundles/views/reactors, torn `Reads` or `Config`
//! contracts, mismatched program request kinds, host-reserved emissions, and unbudgeted reactor cycles.
//!
//! [`ReactorSetPlan`] stages new program, view, and reactor bundles alongside static config artifacts into one
//! [`Batch`], validates the whole proposed [`ReactorSet`], and builds either a single atomic commit batch or a
//! rollback batch moving `Head<ReactorSet>` back to a prior [`ReactorSet`].

use crate::verify::is_reserved_event;
use crate::{
    Emission, ManifestError, ReactorBundleManifest, ReactorManifest, ReactorName, ReactorRef, ReactorSet, Subscription,
    ViewBundleManifest, ViewManifest, ViewName, ViewRef, read_reactor_manifest, read_view_manifest,
};
use aethereal_bloomery_journal::{Batch, Blob, Cause, ErasedRef, Head, HeadMoved, Journaled, Ref};
use aethereal_bloomery_program::{
    BundleManifest as ProgramBundleManifest, ManifestError as ProgramManifestError, ProgramName, read_manifest,
};
use aethereal_data::{Digest, Encode, EncodeError, Kind, KindId, KindKey, KindName};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// Manifests and static config artifact kind metadata resolved for a proposed [`ReactorSet`] (ADR-0065).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedSet {
    /// Parsed view-bundle manifests keyed by bundle blob digest.
    pub view_bundles: BTreeMap<Digest, ViewBundleManifest>,
    /// Parsed reactor-bundle manifests keyed by bundle blob digest.
    pub reactor_bundles: BTreeMap<Digest, ReactorBundleManifest>,
    /// Parsed program-bundle manifests keyed by bundle blob digest.
    /// When non-empty, every declared `Emission::Request` is checked against these program manifests.
    pub program_bundles: BTreeMap<Digest, ProgramBundleManifest>,
    /// Static config artifact `(kind_key, kind_id)` metadata keyed by artifact digest.
    pub config_kinds: BTreeMap<Digest, (KindKey, KindId)>,
}

impl ResolvedSet {
    /// Parses a view bundle's `bloomery.views` manifest and records it under `bundle.digest()`.
    ///
    /// # Errors
    ///
    /// Returns [`ManifestError`] when `wasm` is not a valid view bundle.
    pub fn insert_view_bundle(&mut self, bundle: Ref<Blob>, wasm: &[u8]) -> Result<&ViewBundleManifest, ManifestError> {
        let manifest = read_view_manifest(wasm)?;
        Ok(self.view_bundles.entry(bundle.digest()).insert_entry(manifest).into_mut())
    }

    /// Parses a reactor bundle's `bloomery.reactors` manifest and records it under `bundle.digest()`.
    ///
    /// # Errors
    ///
    /// Returns [`ManifestError`] when `wasm` is not a valid reactor bundle.
    pub fn insert_reactor_bundle(
        &mut self,
        bundle: Ref<Blob>,
        wasm: &[u8],
    ) -> Result<&ReactorBundleManifest, ManifestError> {
        let manifest = read_reactor_manifest(wasm)?;
        Ok(self.reactor_bundles.entry(bundle.digest()).insert_entry(manifest).into_mut())
    }

    /// Parses a program bundle's `bloomery.programs` manifest and records it under `bundle.digest()`.
    ///
    /// # Errors
    ///
    /// Returns [`ProgramManifestError`] when `wasm` is not a valid program bundle.
    pub fn insert_program_bundle(
        &mut self,
        bundle: Ref<Blob>,
        wasm: &[u8],
    ) -> Result<&ProgramBundleManifest, ProgramManifestError> {
        let manifest = read_manifest(wasm)?;
        Ok(self.program_bundles.entry(bundle.digest()).insert_entry(manifest).into_mut())
    }

    /// Records the kind metadata for a staged static config artifact reference.
    pub fn insert_config(&mut self, reference: ErasedRef) {
        self.config_kinds.insert(reference.digest(), (reference.kind_key(), reference.kind_id()));
    }
}

/// How an emission edge triggers a downstream reactor or feeds a view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    /// A direct domain event emission matching `Subscription::Event`.
    Event(KindKey),
    /// A typed program request whose `result` artifact kind matches `Subscription::Artifact`.
    Artifact(KindKey),
    /// A head move of a target artifact kind matching `Subscription::Event(HeadMoved::KEY)`.
    Head(KindKey),
}

/// A directed static trigger edge between two deployed reactors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TopologyEdge {
    /// The emitting reactor.
    pub from: ReactorName,
    /// The subscribing reactor.
    pub to: ReactorName,
    /// The event, produced artifact, or head move linking them.
    pub via: EdgeKind,
}

/// A directed static edge from a reactor's emission to a deployed view's subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewFeedEdge {
    /// The emitting reactor.
    pub from: ReactorName,
    /// The subscribing view.
    pub to: ViewName,
    /// The event, produced artifact, or head move feeding the view.
    pub via: EdgeKind,
}

/// Static topology derived from a validated [`ReactorSet`] and its manifests (ADR-0065).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topology {
    /// Directed reactor-to-reactor trigger edges.
    pub edges: Vec<TopologyEdge>,
    /// Directed reactor-to-view read dependencies `(reactor, view)`.
    pub reads: Vec<(ReactorName, ViewName)>,
    /// Directed reactor-to-view feed edges.
    pub view_feeds: Vec<ViewFeedEdge>,
    /// Strongly connected components containing at least one cycle (self-loops or multi-reactor cycles), sorted
    /// deterministically.
    pub cycles: Vec<Vec<ReactorName>>,
}

/// A static validation failure found in a proposed [`ReactorSet`] (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetError {
    /// A deployed view's bundle digest is absent from [`ResolvedSet::view_bundles`].
    MissingViewBundle {
        /// The deployed view name.
        view: ViewName,
        /// The missing bundle blob digest.
        bundle: Digest,
    },
    /// A deployed view's bundle does not declare the view name in its [`ViewRef`].
    UnknownView {
        /// The deployed view name in [`ReactorSet::views`].
        view: ViewName,
        /// The name requested inside the bundle.
        declared: ViewName,
    },
    /// A deployed reactor's bundle digest is absent from [`ResolvedSet::reactor_bundles`].
    MissingReactorBundle {
        /// The deployed reactor name.
        reactor: ReactorName,
        /// The missing bundle blob digest.
        bundle: Digest,
    },
    /// A deployed reactor's bundle does not declare the reactor name in its [`ReactorRef`].
    UnknownReactor {
        /// The deployed reactor name in [`ReactorSet::reactors`].
        reactor: ReactorName,
        /// The name requested inside the bundle.
        declared: ReactorName,
    },
    /// A reactor declares a view in `Reads` that is not deployed in the same [`ReactorSet`].
    MissingReadView {
        /// The reactor reading the view.
        reactor: ReactorName,
        /// The missing view name.
        view: ViewName,
    },
    /// A reactor declares a static config kind, but `ReactorRef::config` is `None`.
    ConfigMissing {
        /// The reactor requiring config.
        reactor: ReactorName,
        /// The expected config kind name.
        expected: KindName,
    },
    /// A reactor declares no static config (`()`), but `ReactorRef::config` is bound.
    UnexpectedConfig {
        /// The unconfigured reactor.
        reactor: ReactorName,
        /// The unexpectedly bound reference.
        bound: ErasedRef,
    },
    /// A bound `ReactorRef::config` artifact digest is absent from [`ResolvedSet::config_kinds`].
    MissingConfigArtifact {
        /// The configured reactor.
        reactor: ReactorName,
        /// The missing config reference.
        config: ErasedRef,
    },
    /// A bound `ReactorRef::config` artifact (or its resolved store metadata) does not match the manifest's config kind.
    ConfigKindMismatch {
        /// The configured reactor.
        reactor: ReactorName,
        /// The expected config kind name.
        expected: KindName,
        /// The actual config artifact's kind key.
        actual_key: KindKey,
        /// The actual config artifact's kind id.
        actual_id: KindId,
    },
    /// A reactor manifest declares a host-reserved event emission.
    ReservedEmission {
        /// The reactor declaring the emission.
        reactor: ReactorName,
        /// The reserved event kind key.
        kind_key: KindKey,
    },
    /// A reactor declares `Emission::Request` for a program not declared in any resolved program bundle.
    UnknownProgram {
        /// The requesting reactor.
        reactor: ReactorName,
        /// The missing program name.
        program: ProgramName,
    },
    /// A reactor declares `Emission::Request` whose input or result kind disagrees with the resolved program manifest.
    ProgramContractMismatch {
        /// The requesting reactor.
        reactor: ReactorName,
        /// The target program name.
        program: ProgramName,
        /// The input kind key declared by the reactor.
        declared_input: KindKey,
        /// The result kind key declared by the reactor.
        declared_result: KindKey,
    },
    /// An entry in [`ReactorSet::loop_budgets`] names a reactor not deployed in [`ReactorSet::reactors`].
    UnknownBudgetedReactor {
        /// The absent reactor name.
        reactor: ReactorName,
    },
    /// An entry in [`ReactorSet::loop_budgets`] specifies zero iterations.
    ZeroLoopBudget {
        /// The reactor with a zero budget.
        reactor: ReactorName,
    },
    /// A strongly connected cycle of reactors carries no explicit budget in [`ReactorSet::loop_budgets`].
    UnbudgetedCycle {
        /// The reactors participating in the cycle.
        cycle: Vec<ReactorName>,
    },
}

impl fmt::Display for SetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingViewBundle { view, bundle } => {
                write!(f, "view {view} references bundle {bundle:?} which is not resolved")
            }
            Self::UnknownView { view, declared } => {
                write!(f, "view {view} references `{declared}`, which its bundle does not declare")
            }
            Self::MissingReactorBundle { reactor, bundle } => {
                write!(f, "reactor {reactor} references bundle {bundle:?} which is not resolved")
            }
            Self::UnknownReactor { reactor, declared } => {
                write!(f, "reactor {reactor} references `{declared}`, which its bundle does not declare")
            }
            Self::MissingReadView { reactor, view } => {
                write!(f, "reactor {reactor} reads view {view}, which is not deployed in this set")
            }
            Self::ConfigMissing { reactor, expected } => {
                write!(f, "reactor {reactor} requires static config {expected}, but none was bound")
            }
            Self::UnexpectedConfig { reactor, .. } => {
                write!(f, "reactor {reactor} declares no static config, but one was bound")
            }
            Self::MissingConfigArtifact { reactor, .. } => {
                write!(f, "reactor {reactor} binds a static config artifact that is not resolved")
            }
            Self::ConfigKindMismatch { reactor, expected, .. } => {
                write!(f, "reactor {reactor} binds a static config artifact that does not match {expected}")
            }
            Self::ReservedEmission { reactor, kind_key } => {
                write!(f, "reactor {reactor} declares host-reserved emission {kind_key:?}")
            }
            Self::UnknownProgram { reactor, program } => {
                write!(f, "reactor {reactor} requests program {program}, which no resolved program bundle declares")
            }
            Self::ProgramContractMismatch { reactor, program, .. } => {
                write!(
                    f,
                    "reactor {reactor} requests program {program} with input or result kinds that disagree with the resolved program manifest"
                )
            }
            Self::UnknownBudgetedReactor { reactor } => {
                write!(f, "loop_budgets names reactor {reactor}, which is not deployed in this set")
            }
            Self::ZeroLoopBudget { reactor } => {
                write!(f, "loop_budgets for reactor {reactor} must be greater than zero")
            }
            Self::UnbudgetedCycle { cycle } => {
                write!(f, "reactor cycle {cycle:?} carries no explicit budget in loop_budgets")
            }
        }
    }
}

impl Error for SetError {}

/// Validates a proposed [`ReactorSet`] as a whole against `resolved` manifests and config metadata, returning its
/// derived static [`Topology`] when every check passes (ADR-0065).
///
/// # Errors
///
/// Returns every static contract violation found across views, reactors, configs, program requests, and unbudgeted
/// cycles.
pub fn validate_reactor_set(set: &ReactorSet, resolved: &ResolvedSet) -> Result<Topology, Vec<SetError>> {
    let mut errors = Vec::new();
    let mut view_manifests: BTreeMap<ViewName, &ViewManifest> = BTreeMap::new();
    let mut reactor_manifests: BTreeMap<ReactorName, &ReactorManifest> = BTreeMap::new();

    let mut view_index: BTreeMap<(Digest, ViewName), &ViewManifest> = BTreeMap::new();
    for (&digest, bundle) in &resolved.view_bundles {
        for manifest in &bundle.views {
            view_index.insert((digest, manifest.name), manifest);
        }
    }
    let mut reactor_index: BTreeMap<(Digest, ReactorName), &ReactorManifest> = BTreeMap::new();
    for (&digest, bundle) in &resolved.reactor_bundles {
        for manifest in &bundle.reactors {
            reactor_index.insert((digest, manifest.name), manifest);
        }
    }
    let mut program_index: BTreeMap<ProgramName, Vec<(KindKey, KindKey)>> = BTreeMap::new();
    for bundle in resolved.program_bundles.values() {
        for program in &bundle.programs {
            program_index.entry(program.name).or_default().push((program.input.kind_key, program.result.kind_key));
        }
    }

    for (&name, view_ref) in &set.views {
        let digest = view_ref.bundle.digest();
        if !resolved.view_bundles.contains_key(&digest) {
            errors.push(SetError::MissingViewBundle { view: name, bundle: digest });
            continue;
        }
        let Some(&manifest) = view_index.get(&(digest, view_ref.name)) else {
            errors.push(SetError::UnknownView { view: name, declared: view_ref.name });
            continue;
        };
        view_manifests.insert(name, manifest);
    }

    for (&name, reactor_ref) in &set.reactors {
        let digest = reactor_ref.bundle.digest();
        if !resolved.reactor_bundles.contains_key(&digest) {
            errors.push(SetError::MissingReactorBundle { reactor: name, bundle: digest });
            continue;
        }
        let Some(&manifest) = reactor_index.get(&(digest, reactor_ref.name)) else {
            errors.push(SetError::UnknownReactor { reactor: name, declared: reactor_ref.name });
            continue;
        };
        reactor_manifests.insert(name, manifest);
        check_reactor_contracts(name, reactor_ref, manifest, set, resolved, &program_index, &mut errors);
    }

    for (&reactor, &budget) in &set.loop_budgets {
        if !set.reactors.contains_key(&reactor) {
            errors.push(SetError::UnknownBudgetedReactor { reactor });
        } else if budget == 0 {
            errors.push(SetError::ZeroLoopBudget { reactor });
        }
    }

    let topology = build_topology(&view_manifests, &reactor_manifests);
    for cycle in &topology.cycles {
        let has_budget = cycle.iter().any(|reactor| set.loop_budgets.get(reactor).is_some_and(|&n| n > 0));
        if !has_budget {
            errors.push(SetError::UnbudgetedCycle { cycle: cycle.clone() });
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(topology)
}

/// Checks one reactor's `reads`, `config`, reserved `emits`, and program request compatibility.
fn check_reactor_contracts(
    name: ReactorName,
    reference: &ReactorRef,
    manifest: &ReactorManifest,
    set: &ReactorSet,
    resolved: &ResolvedSet,
    program_index: &BTreeMap<ProgramName, Vec<(KindKey, KindKey)>>,
    errors: &mut Vec<SetError>,
) {
    for &view in &manifest.reads {
        if !set.views.contains_key(&view) {
            errors.push(SetError::MissingReadView { reactor: name, view });
        }
    }

    check_config_contract(name, reference.config, manifest, resolved, errors);

    let check_programs = !program_index.is_empty();
    for &emission in &manifest.emits {
        match emission {
            Emission::Event(kind_key) if is_reserved_event(kind_key) => {
                errors.push(SetError::ReservedEmission { reactor: name, kind_key });
            }
            Emission::Request { program, input, result } if check_programs => {
                check_program_request(name, program, input, result, program_index, errors);
            }
            Emission::Event(_) | Emission::Request { .. } | Emission::AnyRequest | Emission::Head(_) => {}
        }
    }
}

/// Checks `bound` static config reference and resolved metadata against `manifest.config`.
fn check_config_contract(
    reactor: ReactorName,
    bound: Option<ErasedRef>,
    manifest: &ReactorManifest,
    resolved: &ResolvedSet,
    errors: &mut Vec<SetError>,
) {
    let Some(expected) = manifest.config.as_ref() else {
        if let Some(bound) = bound {
            errors.push(SetError::UnexpectedConfig { reactor, bound });
        }
        return;
    };
    let Some(config_ref) = bound else {
        errors.push(SetError::ConfigMissing { reactor, expected: expected.name.clone() });
        return;
    };

    let ref_matches = config_ref.kind_key() == expected.kind_key && config_ref.kind_id() == expected.kind_id;
    if !ref_matches {
        errors.push(SetError::ConfigKindMismatch {
            reactor,
            expected: expected.name.clone(),
            actual_key: config_ref.kind_key(),
            actual_id: config_ref.kind_id(),
        });
        return;
    }

    let Some(&(stored_key, stored_id)) = resolved.config_kinds.get(&config_ref.digest()) else {
        errors.push(SetError::MissingConfigArtifact { reactor, config: config_ref });
        return;
    };
    let stored_matches = stored_key == expected.kind_key && stored_id == expected.kind_id;
    if !stored_matches {
        errors.push(SetError::ConfigKindMismatch {
            reactor,
            expected: expected.name.clone(),
            actual_key: stored_key,
            actual_id: stored_id,
        });
    }
}

/// Checks a reactor's `Emission::Request` against resolved program bundles.
fn check_program_request(
    reactor: ReactorName,
    program: ProgramName,
    declared_input: KindKey,
    declared_result: KindKey,
    program_index: &BTreeMap<ProgramName, Vec<(KindKey, KindKey)>>,
    errors: &mut Vec<SetError>,
) {
    let Some(signatures) = program_index.get(&program) else {
        errors.push(SetError::UnknownProgram { reactor, program });
        return;
    };
    if signatures.contains(&(declared_input, declared_result)) {
        return;
    }
    errors.push(SetError::ProgramContractMismatch { reactor, program, declared_input, declared_result });
}

/// Derives directed reactor edges, view reads/feeds, and all cycles from resolved manifests.
fn build_topology(
    views: &BTreeMap<ViewName, &ViewManifest>,
    reactors: &BTreeMap<ReactorName, &ReactorManifest>,
) -> Topology {
    // Both BTreeMaps yield keys in sorted order, so dense indices preserve lexicographic order for edges and reads.
    let reactor_list: Vec<(ReactorName, &ReactorManifest)> = reactors.iter().map(|(&n, &m)| (n, m)).collect();
    let view_list: Vec<(ViewName, &ViewManifest)> = views.iter().map(|(&n, &m)| (n, m)).collect();
    let nodes: Vec<ReactorName> = reactor_list.iter().map(|(n, _)| *n).collect();

    let mut reactor_subs: BTreeMap<Subscription, Vec<usize>> = BTreeMap::new();
    for (idx, (_, manifest)) in reactor_list.iter().enumerate() {
        for &sub in &manifest.subscribes {
            reactor_subs.entry(sub).or_default().push(idx);
        }
    }
    let mut view_subs: BTreeMap<Subscription, Vec<usize>> = BTreeMap::new();
    for (idx, (_, manifest)) in view_list.iter().enumerate() {
        for &sub in &manifest.subscribes {
            view_subs.entry(sub).or_default().push(idx);
        }
    }

    let mut edges = Vec::new();
    let mut reads = Vec::new();
    let mut view_feeds = Vec::new();
    let mut adj: Vec<Vec<usize>> = Vec::with_capacity(reactor_list.len());
    let mut has_self_loop = alloc::vec![false; reactor_list.len()];

    let mut local_edges: Vec<(usize, EdgeKind)> = Vec::new();
    let mut local_feeds: Vec<(usize, EdgeKind)> = Vec::new();
    let mut local_reads: Vec<ViewName> = Vec::new();

    for (u, &(from, from_manifest)) in reactor_list.iter().enumerate() {
        local_reads.clear();
        local_reads.extend_from_slice(&from_manifest.reads);
        local_reads.sort();
        local_reads.dedup();
        reads.extend(local_reads.iter().map(|&view| (from, view)));

        local_edges.clear();
        local_feeds.clear();
        for &emission in &from_manifest.emits {
            let Some((sub, via)) = emission_subscription(emission) else {
                continue;
            };
            if let Some(subscribers) = reactor_subs.get(&sub) {
                local_edges.extend(subscribers.iter().map(|&v| (v, via)));
            }
            if let Some(subscribers) = view_subs.get(&sub) {
                local_feeds.extend(subscribers.iter().map(|&v| (v, via)));
            }
        }

        local_edges.sort();
        local_edges.dedup();
        let mut neighbors = Vec::new();
        for &(v, via) in &local_edges {
            if u == v {
                has_self_loop[u] = true;
            }
            if neighbors.last() != Some(&v) {
                neighbors.push(v);
            }
            edges.push(TopologyEdge { from, to: nodes[v], via });
        }
        adj.push(neighbors);

        local_feeds.sort();
        local_feeds.dedup();
        for &(v, via) in &local_feeds {
            view_feeds.push(ViewFeedEdge { from, to: view_list[v].0, via });
        }
    }

    let cycles = find_cycles(&nodes, &adj, &has_self_loop);

    Topology { edges, reads, view_feeds, cycles }
}

/// Maps an [`Emission`] to the [`Subscription`] it matches and its [`EdgeKind`].
const fn emission_subscription(emission: Emission) -> Option<(Subscription, EdgeKind)> {
    match emission {
        Emission::Event(key) => Some((Subscription::Event(key), EdgeKind::Event(key))),
        Emission::Request { result, .. } => Some((Subscription::Artifact(result), EdgeKind::Artifact(result))),
        Emission::Head(key) => Some((Subscription::Event(HeadMoved::KEY), EdgeKind::Head(key))),
        Emission::AnyRequest => None,
    }
}

/// Iterative Tarjan's strongly connected components algorithm returning every cycle (SCC of size >= 2, or self-loop).
fn find_cycles(nodes: &[ReactorName], adj: &[Vec<usize>], has_self_loop: &[bool]) -> Vec<Vec<ReactorName>> {
    const UNVISITED: usize = usize::MAX;

    struct Frame {
        node: usize,
        next_edge: usize,
    }

    let count = nodes.len();

    let mut next_index = 0_usize;
    let mut visited = alloc::vec![UNVISITED; count];
    let mut lowlink = alloc::vec![0_usize; count];
    let mut on_stack = alloc::vec![false; count];
    let mut tarjan_stack = Vec::new();
    let mut work = Vec::new();
    let mut cycles = Vec::new();

    for start in 0..count {
        if visited[start] != UNVISITED {
            continue;
        }
        visited[start] = next_index;
        lowlink[start] = next_index;
        next_index += 1;
        on_stack[start] = true;
        tarjan_stack.push(start);
        work.push(Frame { node: start, next_edge: 0 });

        while let Some(frame) = work.last_mut() {
            let u = frame.node;
            if frame.next_edge < adj[u].len() {
                let v = adj[u][frame.next_edge];
                frame.next_edge += 1;
                if visited[v] == UNVISITED {
                    visited[v] = next_index;
                    lowlink[v] = next_index;
                    next_index += 1;
                    on_stack[v] = true;
                    tarjan_stack.push(v);
                    work.push(Frame { node: v, next_edge: 0 });
                } else if on_stack[v] {
                    lowlink[u] = lowlink[u].min(visited[v]);
                }
            } else {
                work.pop();
                if let Some(parent) = work.last() {
                    let p = parent.node;
                    lowlink[p] = lowlink[p].min(lowlink[u]);
                }
                if lowlink[u] == visited[u] {
                    let mut component = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        component.push(w);
                        if w == u {
                            break;
                        }
                    }
                    let is_multi = component.len() > 1;
                    let is_self_loop = component.len() == 1 && has_self_loop[u];
                    if is_multi || is_self_loop {
                        let mut names: Vec<ReactorName> = component.into_iter().map(|i| nodes[i]).collect();
                        names.sort();
                        cycles.push(names);
                    }
                }
            }
        }
    }

    cycles.sort();
    cycles
}

/// Why staging a bundle into a [`ReactorSetPlan`] failed.
#[derive(Debug)]
pub enum PlanStageError {
    /// View or reactor bundle manifest failed validation.
    Manifest(ManifestError),
    /// Program bundle manifest failed validation.
    ProgramManifest(ProgramManifestError),
    /// Staging the bundle blob into the batch failed to encode.
    Encode(EncodeError),
}

impl fmt::Display for PlanStageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Manifest(error) => error.fmt(f),
            Self::ProgramManifest(error) => error.fmt(f),
            Self::Encode(error) => error.fmt(f),
        }
    }
}

impl Error for PlanStageError {}

impl From<ManifestError> for PlanStageError {
    fn from(error: ManifestError) -> Self {
        Self::Manifest(error)
    }
}

impl From<ProgramManifestError> for PlanStageError {
    fn from(error: ProgramManifestError) -> Self {
        Self::ProgramManifest(error)
    }
}

impl From<EncodeError> for PlanStageError {
    fn from(error: EncodeError) -> Self {
        Self::Encode(error)
    }
}

/// Stages new program, view, and reactor bundles plus static config artifacts without touching the live
/// `Head<ReactorSet>`, then validates the whole proposed [`ReactorSet`] statically before producing an atomic commit
/// batch (ADR-0065).
#[derive(Debug, Clone, Default)]
pub struct ReactorSetPlan {
    set: ReactorSet,
    resolved: ResolvedSet,
    staged: Batch,
}

impl ReactorSetPlan {
    /// Starts an empty plan with no views, reactors, or staged artifacts.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts an incremental plan from an existing deployed [`ReactorSet`] and its already-resolved manifests/configs.
    #[must_use]
    pub fn from_existing(set: ReactorSet, resolved: ResolvedSet) -> Self {
        Self { set, resolved, staged: Batch::new() }
    }

    /// Validates a view bundle's `bloomery.views` manifest, stages its `.wasm` [`Blob`], and records it in the plan.
    ///
    /// # Errors
    ///
    /// Returns [`PlanStageError`] if the manifest is invalid or the blob cannot be staged.
    pub fn stage_view_bundle(&mut self, wasm: Vec<u8>) -> Result<Ref<Blob>, PlanStageError> {
        let manifest = read_view_manifest(&wasm)?;
        let bundle = self.staged.stage(&Blob(wasm))?;
        self.resolved.view_bundles.insert(bundle.digest(), manifest);
        Ok(bundle)
    }

    /// Validates a reactor bundle's `bloomery.reactors` manifest, stages its `.wasm` [`Blob`], and records it in the
    /// plan.
    ///
    /// # Errors
    ///
    /// Returns [`PlanStageError`] if the manifest is invalid or the blob cannot be staged.
    pub fn stage_reactor_bundle(&mut self, wasm: Vec<u8>) -> Result<Ref<Blob>, PlanStageError> {
        let manifest = read_reactor_manifest(&wasm)?;
        let bundle = self.staged.stage(&Blob(wasm))?;
        self.resolved.reactor_bundles.insert(bundle.digest(), manifest);
        Ok(bundle)
    }

    /// Validates a program bundle's `bloomery.programs` manifest, stages its `.wasm` [`Blob`], and records it in the
    /// plan.
    ///
    /// # Errors
    ///
    /// Returns [`PlanStageError`] if the manifest is invalid or the blob cannot be staged.
    pub fn stage_program_bundle(&mut self, wasm: Vec<u8>) -> Result<Ref<Blob>, PlanStageError> {
        let manifest = read_manifest(&wasm)?;
        let bundle = self.staged.stage(&Blob(wasm))?;
        self.resolved.program_bundles.insert(bundle.digest(), manifest);
        Ok(bundle)
    }

    /// Stages a typed static configuration artifact and records its kind metadata in the plan.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError`] if `config` fails to encode.
    pub fn stage_config<K: Kind + Encode<Journaled>>(&mut self, config: &K) -> Result<Ref<K>, EncodeError> {
        let reference = self.staged.stage(config)?;
        self.resolved.insert_config(reference.erase());
        Ok(reference)
    }

    /// Deploys or upgrades view `name` to `reference`.
    pub fn view(&mut self, name: ViewName, reference: ViewRef) -> &mut Self {
        self.set.views.insert(name, reference);
        self
    }

    /// Removes view `name` from the proposed [`ReactorSet`].
    pub fn remove_view(&mut self, name: ViewName) -> &mut Self {
        self.set.views.remove(&name);
        self
    }

    /// Deploys or upgrades reactor `name` to `reference`.
    pub fn reactor(&mut self, name: ReactorName, reference: ReactorRef) -> &mut Self {
        self.set.reactors.insert(name, reference);
        self
    }

    /// Removes reactor `name` (and any loop budget for it) from the proposed [`ReactorSet`].
    pub fn remove_reactor(&mut self, name: ReactorName) -> &mut Self {
        self.set.reactors.remove(&name);
        self.set.loop_budgets.remove(&name);
        self
    }

    /// Sets an explicit loop re-entry budget for `reactor`.
    pub fn loop_budget(&mut self, reactor: ReactorName, iterations: u32) -> &mut Self {
        self.set.loop_budgets.insert(reactor, iterations);
        self
    }

    /// Clears any explicit loop re-entry budget for `reactor`.
    pub fn clear_loop_budget(&mut self, reactor: ReactorName) -> &mut Self {
        self.set.loop_budgets.remove(&reactor);
        self
    }

    /// Runs whole-set static validation across the proposed [`ReactorSet`].
    ///
    /// # Errors
    ///
    /// Returns every static contract violation found without producing an apply batch.
    pub fn validate(self) -> Result<ValidatedReactorSet, Vec<SetError>> {
        let topology = validate_reactor_set(&self.set, &self.resolved)?;
        Ok(ValidatedReactorSet { set: self.set, resolved: self.resolved, staged: self.staged, topology })
    }
}

/// A [`ReactorSetPlan`] that has passed whole-set static validation and is ready to apply atomically to a journal
/// (or smoke-test in a scratch journal first) (ADR-0065).
#[derive(Debug, Clone)]
pub struct ValidatedReactorSet {
    set: ReactorSet,
    resolved: ResolvedSet,
    staged: Batch,
    topology: Topology,
}

impl ValidatedReactorSet {
    /// The validated [`ReactorSet`].
    #[must_use]
    pub const fn set(&self) -> &ReactorSet {
        &self.set
    }

    /// The resolved manifests and config metadata backing this set.
    #[must_use]
    pub const fn resolved(&self) -> &ResolvedSet {
        &self.resolved
    }

    /// The static topology derived from this set's manifests.
    #[must_use]
    pub const fn topology(&self) -> &Topology {
        &self.topology
    }

    /// Builds an atomic [`Batch`] staging all new bundles, configs, and the [`ReactorSet`] artifact and moving `head`
    /// to it. Leaves `self` intact so callers may smoke-test in a scratch journal before applying to the live journal.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError`] if staging the [`ReactorSet`] or its `HeadMoved` event fails.
    pub fn batch(&self, head: Head<ReactorSet>, cause: Cause) -> Result<(Batch, Ref<ReactorSet>), EncodeError> {
        let mut batch = self.staged.clone();
        let set_ref = batch.stage(&self.set)?;
        batch.event(&head.move_to(set_ref).into_event(), cause)?;
        Ok((batch, set_ref))
    }

    /// Consumes this validated plan and builds the atomic commit [`Batch`] moving `head` to the new [`ReactorSet`].
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError`] if staging the [`ReactorSet`] or its `HeadMoved` event fails.
    pub fn into_batch(mut self, head: Head<ReactorSet>, cause: Cause) -> Result<(Batch, Ref<ReactorSet>), EncodeError> {
        let set_ref = self.staged.stage(&self.set)?;
        self.staged.event(&head.move_to(set_ref).into_event(), cause)?;
        Ok((self.staged, set_ref))
    }
}

/// Builds a single-event atomic [`Batch`] moving `head` back to a prior [`ReactorSet`] artifact for instant rollback
/// (ADR-0065).
///
/// # Errors
///
/// Returns [`EncodeError`] if encoding the `HeadMoved` event fails.
pub fn rollback_batch(head: Head<ReactorSet>, target: Ref<ReactorSet>, cause: Cause) -> Result<Batch, EncodeError> {
    let mut batch = Batch::new();
    batch.event(&head.move_to(target).into_event(), cause)?;
    Ok(batch)
}

#[cfg(test)]
mod tests;
