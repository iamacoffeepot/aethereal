//! Bounded LRU cache of compiled GPU shader modules and draw/effect/compute pipelines shared transparently across
//! actors on one [`Renderer`](crate::rendering::Renderer) (Bloomery ADR-0003).

use super::resources::{Compute, Program};
use crate::compute::CreateCompute;
use crate::effect::{CreateEffect, Read};
use crate::mesh::VertexLayout;
use crate::program::{Binding, Blend, CreateProgram, Fixed, PerInstance};
use crate::shape::Shape;
use aethereal_data::Str;
use core::hash::Hash;
use std::collections::HashMap;

/// Default maximum compiled `wgpu::ShaderModule` entries kept warm per renderer.
const DEFAULT_SHADER_CAPACITY: usize = 256;
/// Default maximum compiled pipelines kept warm per pipeline family (draw, effect, compute).
const DEFAULT_PIPELINE_CAPACITY: usize = 256;

/// Counters recorded by [`PipelineCache`] so tests can verify hits, misses, and shader reuse without shared globals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg(test)]
pub(super) struct PipelineCacheStats {
    pub(super) shader_compiles: u64,
    pub(super) shader_hits: u64,
    pub(super) draw_pipeline_compiles: u64,
    pub(super) draw_pipeline_hits: u64,
    pub(super) effect_pipeline_compiles: u64,
    pub(super) effect_pipeline_hits: u64,
    pub(super) compute_pipeline_compiles: u64,
    pub(super) compute_pipeline_hits: u64,
}

/// Complete typed key for a cached draw [`Program`], matching every input to `program::check` and `pipeline`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct DrawPipelineKey {
    wgsl: Vec<u8>,
    vertex: Str,
    fragment: Str,
    layout: VertexLayout,
    instances: PerInstance,
    bindings: Vec<Binding>,
    reads: Vec<Read>,
    state: Fixed,
    shape: Shape,
}

impl DrawPipelineKey {
    /// Builds the cache key from raw WGSL `bytes` and `create`.
    pub(super) fn new(bytes: Vec<u8>, create: &CreateProgram) -> Self {
        Self {
            wgsl: bytes,
            vertex: create.vertex.clone(),
            fragment: create.fragment.clone(),
            layout: create.layout.clone(),
            instances: create.instances.clone(),
            bindings: create.bindings.clone(),
            reads: create.reads.clone(),
            state: create.state,
            shape: create.shape,
        }
    }
}

/// Complete typed key for a cached full-screen effect [`Program`], matching every input to `effect::check` and
/// `effect_pipeline`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct EffectPipelineKey {
    wgsl: Vec<u8>,
    fragment: Str,
    reads: Vec<Read>,
    bindings: Vec<Binding>,
    blend: Blend,
    shape: Shape,
}

impl EffectPipelineKey {
    /// Builds the cache key from raw WGSL `bytes` and `create`.
    pub(super) fn new(bytes: Vec<u8>, create: &CreateEffect) -> Self {
        Self {
            wgsl: bytes,
            fragment: create.fragment.clone(),
            reads: create.reads.clone(),
            bindings: create.bindings.clone(),
            blend: create.blend,
            shape: create.shape,
        }
    }
}

/// Complete typed key for a cached [`Compute`] pipeline, matching every input to `compute::check` and
/// `compute_pipeline`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ComputePipelineKey {
    wgsl: Vec<u8>,
    entry: Str,
    bindings: Vec<Binding>,
    reads: Vec<Read>,
}

impl ComputePipelineKey {
    /// Builds the cache key from raw WGSL `bytes` and `create`.
    pub(super) fn new(bytes: Vec<u8>, create: &CreateCompute) -> Self {
        Self {
            wgsl: bytes,
            entry: create.entry.clone(),
            bindings: create.bindings.clone(),
            reads: create.reads.clone(),
        }
    }
}

/// Small bounded LRU table storing cloneable GPU handles by typed key, evicting the least-recently-used entry when
/// `capacity` is reached so live shader iteration never leaks unbounded driver memory.
pub(super) struct BoundedLru<K, V> {
    capacity: usize,
    clock: u64,
    entries: HashMap<K, (u64, V)>,
}

impl<K: Eq + Hash, V: Clone> BoundedLru<K, V> {
    /// Creates an empty cache capped at `capacity` entries (clamped to at least 1).
    pub(super) fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self { capacity, clock: 0, entries: HashMap::new() }
    }

    /// Returns a cloned value for `key` and refreshes its recency stamp.
    pub(super) fn get<Q: ?Sized + Hash + Eq>(&mut self, key: &Q) -> Option<V>
    where
        K: core::borrow::Borrow<Q>,
    {
        let entry = self.entries.get_mut(key)?;
        self.clock = self.clock.saturating_add(1);
        entry.0 = self.clock;
        Some(entry.1.clone())
    }

    /// Inserts or updates `key`, evicting the least-recently-used entry first when already at capacity.
    pub(super) fn insert(&mut self, key: K, value: V) {
        self.clock = self.clock.saturating_add(1);
        let stamp = self.clock;
        if let Some(existing) = self.entries.get_mut(&key) {
            existing.0 = stamp;
            existing.1 = value;
            return;
        }
        if self.entries.len() >= self.capacity {
            // Scan for the minimum recency stamp once when full (capacity <= 256); each stamp is unique.
            if let Some(evict_stamp) = self.entries.values().map(|(entry_stamp, _)| *entry_stamp).min() {
                self.entries.retain(|_, (entry_stamp, _)| *entry_stamp != evict_stamp);
            }
        }
        self.entries.insert(key, (stamp, value));
    }

    /// Number of currently cached entries.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Shared per-renderer cache of compiled [`wgpu::ShaderModule`]s and draw, effect, and compute pipelines.
pub(super) struct PipelineCache {
    shaders: BoundedLru<String, wgpu::ShaderModule>,
    draw_pipelines: BoundedLru<DrawPipelineKey, Program>,
    effect_pipelines: BoundedLru<EffectPipelineKey, Program>,
    compute_pipelines: BoundedLru<ComputePipelineKey, Compute>,
    #[cfg(test)]
    stats: PipelineCacheStats,
}

impl Default for PipelineCache {
    fn default() -> Self {
        Self {
            shaders: BoundedLru::new(DEFAULT_SHADER_CAPACITY),
            draw_pipelines: BoundedLru::new(DEFAULT_PIPELINE_CAPACITY),
            effect_pipelines: BoundedLru::new(DEFAULT_PIPELINE_CAPACITY),
            compute_pipelines: BoundedLru::new(DEFAULT_PIPELINE_CAPACITY),
            #[cfg(test)]
            stats: PipelineCacheStats::default(),
        }
    }
}

impl PipelineCache {
    /// Looks up a previously compiled `wgpu::ShaderModule` for exact checked WGSL `wgsl`.
    pub(super) fn get_shader(&mut self, wgsl: &str) -> Option<wgpu::ShaderModule> {
        let hit = self.shaders.get(wgsl);
        #[cfg(test)]
        if hit.is_some() {
            self.stats.shader_hits += 1;
        }
        hit
    }

    /// Stores a newly compiled `wgpu::ShaderModule` for exact checked WGSL `wgsl`.
    pub(super) fn insert_shader(&mut self, wgsl: String, module: wgpu::ShaderModule) {
        #[cfg(test)]
        {
            self.stats.shader_compiles += 1;
        }
        self.shaders.insert(wgsl, module);
    }

    /// Looks up a cached draw [`Program`] for `key`.
    pub(super) fn get_draw(&mut self, key: &DrawPipelineKey) -> Option<Program> {
        let hit = self.draw_pipelines.get(key);
        #[cfg(test)]
        if hit.is_some() {
            self.stats.draw_pipeline_hits += 1;
        }
        hit
    }

    /// Stores a newly validated draw [`Program`] under `key`.
    pub(super) fn insert_draw(&mut self, key: DrawPipelineKey, program: Program) {
        #[cfg(test)]
        {
            self.stats.draw_pipeline_compiles += 1;
        }
        self.draw_pipelines.insert(key, program);
    }

    /// Looks up a cached full-screen effect [`Program`] for `key`.
    pub(super) fn get_effect(&mut self, key: &EffectPipelineKey) -> Option<Program> {
        let hit = self.effect_pipelines.get(key);
        #[cfg(test)]
        if hit.is_some() {
            self.stats.effect_pipeline_hits += 1;
        }
        hit
    }

    /// Stores a newly validated full-screen effect [`Program`] under `key`.
    pub(super) fn insert_effect(&mut self, key: EffectPipelineKey, program: Program) {
        #[cfg(test)]
        {
            self.stats.effect_pipeline_compiles += 1;
        }
        self.effect_pipelines.insert(key, program);
    }

    /// Looks up a cached [`Compute`] pipeline for `key`.
    pub(super) fn get_compute(&mut self, key: &ComputePipelineKey) -> Option<Compute> {
        let hit = self.compute_pipelines.get(key);
        #[cfg(test)]
        if hit.is_some() {
            self.stats.compute_pipeline_hits += 1;
        }
        hit
    }

    /// Stores a newly validated [`Compute`] pipeline under `key`.
    pub(super) fn insert_compute(&mut self, key: ComputePipelineKey, compute: Compute) {
        #[cfg(test)]
        {
            self.stats.compute_pipeline_compiles += 1;
        }
        self.compute_pipelines.insert(key, compute);
    }

    /// Snapshot of cache hit and compile counters for unit and GPU tests.
    #[cfg(test)]
    pub(super) const fn stats(&self) -> PipelineCacheStats {
        self.stats
    }
}
