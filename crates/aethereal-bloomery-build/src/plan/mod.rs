//! A build's plan (ADR-0071): its crate graph walked as Sabi's own pipeline walks one crate, each crate analysed once
//! the crates it uses have compiled, each of its codegen units emitted on its own, a library packed with its objects,
//! and the target, and each procedural macro, linked once every crate it reaches is packed.
//!
//! The plan does no I/O and runs nothing. It hands out each [`Step`] as it becomes ready, every input framed in its
//! [`SabiStore`], and is handed back the digest of each step's framed result, which its driver has put in the store
//! with what the run staged, from a run or from the journal. It reads each result as it can: what a result cites that is
//! kept in the journal and not yet read it names to be fetched, and reads the result again once it is.

mod crates;
mod libraries;
mod step;
#[cfg(test)]
mod tests;

pub use crates::{Compiled, Crate, CrateStage, Unit};
pub use step::{Failure, Outcome, Programs, Step};

use crate::sabi::{
    Analysed, Emitted, Linked, SabiStore, Unready, analyse_input, frame_sources, from_sabi, link_input, options,
    read_analysed, read_emitted, read_linked, render, test_options, to_sabi,
};
use crate::{BaseLayer, BuildGraph, BuildStage, CrateType, DepTarget, Order, PrebuiltLibrary, SabiBlob, TestHarness};
use aethereal_data::{Digest, Plain, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use libraries::Code;
use sabi_contracts::{
    AnalyseOutcome, AnalyseResult, EmitResult, LinkLibraries, LinkOutput, LinkResult, Ref, SourceTree,
};

/// What a plan is made from: the graph and the order it is built in, the base layer, each crate's source files, in
/// that order, and the digests of Sabi's programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs {
    /// The crate graph.
    pub graph: BuildGraph,
    /// The crates built, in the order they are.
    pub order: Order,
    /// The prebuilt crates.
    pub base: BaseLayer,
    /// Each built crate's sources, in `order`: each file's path from the crate's source root, and its bytes.
    pub sources: Vec<Vec<(Str, Vec<u8>)>>,
    /// The digests of Sabi's programs.
    pub programs: Programs,
}

/// What one [`Plan::advance`] came to: the steps it handed out, the artifacts it needs read from the journal before
/// it can go on, and the steps whose results it read as ones its build goes on with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Advanced {
    /// Steps newly ready, in the order they were handed out.
    pub ready: Vec<Step>,
    /// Artifacts to read from the journal and [`SabiStore::fill`].
    pub fetch: Vec<SabiBlob>,
    /// Steps whose results were read and taken.
    pub accepted: Vec<u32>,
}

/// One build's plan.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.plan")]
pub struct Plan {
    /// The digests of Sabi's programs.
    programs: Programs,
    /// The base layer's sysroot crates, each by its name with its framed one-library set.
    sysroot: Vec<PrebuiltLibrary>,
    /// The base layer's prebuilt crates no crate the build compiles shadows, in the base layer's order: two versions
    /// of one crate are two of them, each by its own set.
    prebuilt: Vec<PrebuiltLibrary>,
    /// Optional drop-in `wasm32` `--crate-name test` harness from the base layer, substituted only for
    /// [`CrateType::Test`] targets.
    test_harness: TestHarness,
    /// Each crate built, in the order they are, the target last.
    crates: Vec<Crate>,
    /// Every artifact the build knows of.
    store: SabiStore,
    /// The number the next step is given.
    next_step: u32,
    /// Each crate's diagnostics, rendered, in the order they were read.
    diagnostics: Vec<Str>,
    /// Where it stands.
    outcome: Outcome,
}

impl Plan {
    /// The plan of `inputs`: every crate's sources and options framed into its store, and every artifact of the base
    /// layer known there, to be read from the journal as a step needs it.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of a crate whose sources or flags do not frame, or which names a prebuilt crate the base layer
    /// holds none of, several of, or one of the build compiles itself.
    pub fn new(inputs: Inputs) -> Result<Self, Failure> {
        let Inputs { graph, order, base, sources, programs } = inputs;
        let mut store = SabiStore::default();
        for artifact in &base.artifacts {
            store.know(*artifact);
        }
        let positions: BTreeMap<usize, u32> = order
            .indexes()
            .iter()
            .enumerate()
            .map(|(position, &index)| (index, u32::try_from(position).unwrap_or(u32::MAX)))
            .collect();
        let target = order.indexes().last().copied();
        // A crate the build compiles shadows the prebuilt crates of its name: a graph that names one compiles its own.
        let compiled: BTreeSet<Str> = order.indexes().iter().map(|&index| graph.crates[index].crate_name()).collect();
        let prebuilt: Vec<PrebuiltLibrary> =
            base.libraries.iter().filter(|library| !compiled.contains(&library.crate_name)).cloned().collect();

        let mut crates: Vec<Crate> = Vec::with_capacity(positions.len());
        for (&index, files) in order.indexes().iter().zip(&sources) {
            let node = &graph.crates[index];
            let failure = |detail: Str| Failure {
                crate_name: node.name.clone(),
                step: None,
                detail,
                diagnostics: Str::default(),
            };
            let compiled_type = match node.crate_type {
                CrateType::Cdylib if target == Some(index) => CrateType::Cdylib,
                CrateType::Test if target == Some(index) => CrateType::Test,
                CrateType::ProcMacro => CrateType::ProcMacro,
                CrateType::Rlib | CrateType::Cdylib | CrateType::Test => CrateType::Rlib,
            };
            if compiled_type == CrateType::Test && base.test_harness == TestHarness::Absent {
                return Err(failure(text!(
                    "the base layer holds no wasm32 test harness (`test`): repack the base bundle with `cargo xtask                      pack-sabi-base`"
                )));
            }
            let framed = frame_sources(files).map_err(failure)?;
            let source = store.put(framed.tree);
            for (_, blob) in framed.blobs {
                store.put(blob);
            }
            let options = match compiled_type {
                CrateType::Test => test_options(node, &base.triple),
                CrateType::Cdylib => options(node, "cdylib", &base.triple),
                CrateType::ProcMacro => options(node, "proc-macro", &base.triple),
                CrateType::Rlib => options(node, "rlib", &base.triple),
            }
            .map_err(|error| failure(text!("{error}")))?;
            let options = store.put_kind(&options).map_err(|_| failure(text!("its options do not frame")))?;

            let mut deps = Vec::new();
            let mut prebuilt_deps = Vec::new();
            for dep in &node.deps {
                match &dep.target {
                    DepTarget::Workspace(name) => {
                        let at = graph.crates.iter().position(|other| other.name == *name);
                        let Some(&position) = at.and_then(|at| positions.get(&at)) else {
                            return Err(failure(text!("`{name}` is no crate the build compiles")));
                        };
                        deps.push((position, dep.extern_name.clone()));
                    }
                    DepTarget::Prebuilt(name) => {
                        let set = prebuilt_named(&prebuilt, &compiled, name).map_err(failure)?;
                        let is_named_twice = prebuilt_deps.iter().any(|(named, _)| *named == set);
                        if is_named_twice {
                            return Err(failure(text!("the prebuilt `{name}` is named twice")));
                        }
                        prebuilt_deps.push((set, dep.extern_name.clone()));
                    }
                }
            }
            let mut reaches: Vec<u32> = Vec::new();
            for (position, _) in &deps {
                let dep = &crates[usize::try_from(*position).unwrap_or(usize::MAX)];
                reaches.extend(dep.reaches.iter().copied());
                reaches.push(*position);
            }
            reaches.sort_unstable();
            reaches.dedup();

            crates.push(Crate {
                index: u32::try_from(index).unwrap_or(u32::MAX),
                name: node.name.clone(),
                rustc_name: node.crate_name(),
                root_file: Str::copy_str(node.root_file.as_str()),
                source,
                options: from_sabi(options.digest()),
                crate_type: compiled_type,
                deps,
                prebuilt_deps,
                reaches,
                stage: CrateStage::Waiting,
            });
        }

        Ok(Self {
            programs,
            sysroot: base.sysroot_libraries,
            prebuilt,
            test_harness: base.test_harness,
            crates,
            store,
            next_step: 0,
            diagnostics: Vec::new(),
            outcome: Outcome::Building,
        })
    }

    /// Every artifact the build knows of.
    #[must_use]
    pub const fn store(&self) -> &SabiStore {
        &self.store
    }

    /// Every artifact the build knows of, to put a step's output in or fill from the journal.
    pub const fn store_mut(&mut self) -> &mut SabiStore {
        &mut self.store
    }

    /// Where the plan stands.
    #[must_use]
    pub const fn outcome(&self) -> &Outcome {
        &self.outcome
    }

    /// Every crate's diagnostics read so far, rendered.
    #[must_use]
    pub fn diagnostics(&self) -> Str {
        self.rendered()
    }

    /// Each crate built, in the order they are.
    #[must_use]
    pub fn crates(&self) -> &[Crate] {
        &self.crates
    }

    /// The step `step` answered with the framed result `result`, which is in the store with all it cites.
    ///
    /// # Errors
    ///
    /// Why the answer is not taken: no step of that number is out.
    pub fn answered(&mut self, step: u32, result: Digest) -> Result<(), Str> {
        for krate in &mut self.crates {
            match &mut krate.stage {
                CrateStage::Analysing { set, step: out } if *out == step => {
                    krate.stage = CrateStage::Analysed { set: *set, result, step };
                    return Ok(());
                }
                CrateStage::Linking { compiled, step: out } if *out == step => {
                    krate.stage = CrateStage::Linked { compiled: compiled.clone(), result, step };
                    return Ok(());
                }
                CrateStage::Emitting { units, .. } => {
                    let out =
                        units.iter_mut().find(|unit| matches!(unit, Unit::Emitting { step: out, .. } if *out == step));
                    if let Some(unit) = out {
                        *unit = Unit::Answered { result, step };
                        return Ok(());
                    }
                }
                _ => {}
            }
        }

        Err(text!("no step {step} is out"))
    }

    /// Goes on as far as it can: reads every result it was handed, hands out every step that became ready, and names
    /// what it needs fetched. Once it has failed or linked it does nothing more.
    pub fn advance(&mut self) -> Advanced {
        let mut advanced = Advanced::default();
        if self.outcome != Outcome::Building {
            return advanced;
        }
        for position in 0..self.crates.len() {
            loop {
                match self.go_on(position, &mut advanced) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(failure) => {
                        self.outcome = Outcome::Failed(failure);
                        advanced.ready.clear();
                        advanced.fetch.clear();
                        return advanced;
                    }
                }
                if self.outcome != Outcome::Building {
                    return advanced;
                }
            }
        }

        advanced
    }

    /// Moves the crate at `position` one stage on, when it can: whether it moved.
    fn go_on(&mut self, position: usize, advanced: &mut Advanced) -> Result<bool, Failure> {
        let stage = self.crates[position].stage.clone();
        match stage {
            CrateStage::Waiting => self.analyse(position, advanced),
            CrateStage::Analysed { set, result, step } => self.read_analysis(position, set, result, step, advanced),
            CrateStage::Emitting { compiled, units } => self.emit(position, compiled, units, advanced),
            CrateStage::Linked { compiled, result, step } => self.read_link(position, compiled, result, step, advanced),
            CrateStage::Analysing { .. }
            | CrateStage::Linking { .. }
            | CrateStage::Packed { .. }
            | CrateStage::Macro { .. } => Ok(false),
        }
    }

    /// Hands out the crate's analysis once every crate it uses has compiled, and every procedural macro it uses is
    /// linked.
    fn analyse(&mut self, position: usize, advanced: &mut Advanced) -> Result<bool, Failure> {
        let krate = &self.crates[position];
        let is_ready = krate.deps.iter().all(|(dep, _)| {
            let dep = &self.crates[usize::try_from(*dep).unwrap_or(usize::MAX)];
            let is_compiled = dep.stage.compiled().is_some();
            let is_usable = dep.crate_type != CrateType::ProcMacro || matches!(dep.stage, CrateStage::Macro { .. });
            is_compiled && is_usable
        });
        if !is_ready {
            return Ok(false);
        }
        let Some(set) = self.ready(position, self.library_set(position, Code::Compiling), advanced)? else {
            return Ok(false);
        };

        let libraries = self.put(position, &set)?;
        let krate = &self.crates[position];
        let input = analyse_input(
            Ref::<SourceTree>::new(to_sabi(krate.source)),
            krate.root_file.as_str(),
            Ref::new(to_sabi(krate.options)),
            libraries,
        );
        let input = self.put(position, &input)?;
        let set = from_sabi(libraries.digest());
        let unit_name = self.name(position);
        let step = self.hand_out(BuildStage::Analyse, position, unit_name, from_sabi(input.digest()), advanced);
        self.crates[position].stage = CrateStage::Analysing { set, step };

        Ok(true)
    }

    /// Reads the crate's analysis: its units are handed out once it compiled.
    fn read_analysis(
        &mut self,
        position: usize,
        set: Digest,
        result: Digest,
        step: u32,
        advanced: &mut Advanced,
    ) -> Result<bool, Failure> {
        let read = self
            .store
            .kind::<AnalyseResult>(Ref::new(to_sabi(result)))
            .and_then(|analysis| read_analysed(analysis, &self.store));
        let Some(analysed) = self.ready(position, read, advanced)? else {
            return Ok(false);
        };
        let name = self.name(position);
        match analysed {
            Analysed::Failed { diagnostics } => {
                self.diagnose(&diagnostics);
                Err(self.failure(position, Some(step), text!("`{name}` did not compile")))
            }
            Analysed::Stopped { diagnostics } => {
                self.diagnose(&diagnostics);
                Err(self.failure(position, Some(step), text!("`{name}`'s analysis stopped before it made a crate")))
            }
            Analysed::Compiled { diagnostics, metadata, units, .. } => {
                self.diagnose(&diagnostics);
                advanced.accepted.push(step);
                let compiled = Compiled { set, result, metadata: from_sabi(metadata.digest()) };
                let units = units.iter().map(|unit| Unit::Waiting { unit: from_sabi(unit.digest()) }).collect();
                self.crates[position].stage = CrateStage::Emitting { compiled, units };
                Ok(true)
            }
        }
    }

    /// Hands out each unit's emit, reads each answer, and once every unit is an object packs a library or hands out
    /// the link.
    fn emit(
        &mut self,
        position: usize,
        compiled: Compiled,
        mut units: Vec<Unit>,
        advanced: &mut Advanced,
    ) -> Result<bool, Failure> {
        let mut moved = false;
        for (number, unit) in units.iter_mut().enumerate() {
            match *unit {
                Unit::Waiting { unit: input } => {
                    let unit_name = text!("unit-{number}");
                    let step = self.hand_out(BuildStage::Emit, position, unit_name, input, advanced);
                    *unit = Unit::Emitting { unit: input, step };
                    moved = true;
                }
                Unit::Answered { result, step } => {
                    let read = self.store.kind::<EmitResult>(Ref::new(to_sabi(result))).map(read_emitted);
                    let Some(emitted) = self.ready(position, read, advanced)? else {
                        continue;
                    };
                    match emitted {
                        Emitted::Object(object) => {
                            advanced.accepted.push(step);
                            *unit = Unit::Object(from_sabi(object.digest()));
                            moved = true;
                        }
                        Emitted::Refused(refusals) => {
                            let name = self.name(position);
                            let detail = text!("unit-{number} of `{name}` cannot be lowered: {}", refusals.join("; "));
                            return Err(self.failure(position, Some(step), detail));
                        }
                    }
                }
                Unit::Emitting { .. } | Unit::Object(_) => {}
            }
        }
        let objects: Option<Vec<Digest>> = units
            .iter()
            .map(|unit| match unit {
                Unit::Object(object) => Some(*object),
                Unit::Waiting { .. } | Unit::Emitting { .. } | Unit::Answered { .. } => None,
            })
            .collect();
        let Some(objects) = objects else {
            self.crates[position].stage = CrateStage::Emitting { compiled, units };
            return Ok(moved);
        };

        let is_target = position + 1 == self.crates.len();
        if !(is_target || self.crates[position].crate_type == CrateType::ProcMacro) {
            self.crates[position].stage = CrateStage::Packed { compiled, objects };
            return Ok(true);
        }
        self.crates[position].stage = CrateStage::Emitting { compiled: compiled.clone(), units };
        let is_packed = |reached: &u32| {
            let reached = &self.crates[usize::try_from(*reached).unwrap_or(usize::MAX)];
            matches!(reached.stage, CrateStage::Packed { .. } | CrateStage::Macro { .. })
        };
        if !self.crates[position].reaches.iter().all(is_packed) {
            return Ok(moved);
        }

        self.link(position, compiled, &objects, advanced)
    }

    /// Hands out the crate's link, with its objects and those of every library it was compiled against.
    fn link(
        &mut self,
        position: usize,
        compiled: Compiled,
        objects: &[Digest],
        advanced: &mut Advanced,
    ) -> Result<bool, Failure> {
        let Some(set) = self.ready(position, self.library_set(position, Code::Linking), advanced)? else {
            return Ok(false);
        };
        let analysis = self.store.kind::<AnalyseResult>(Ref::new(to_sabi(compiled.result)));
        let Some(analysis) = self.ready(position, analysis, advanced)? else {
            return Ok(false);
        };
        let AnalyseOutcome::Compiled { link: directives, linked_libraries, .. } = analysis.outcome else {
            return Err(self.failure(position, None, text!("a crate that did not compile is linked")));
        };
        let libraries = LinkLibraries::of(&set, &linked_libraries).map_err(|unlinkable| {
            self.failure(position, None, text!("`{}` cannot be linked: it links {unlinkable}", self.name(position)))
        })?;
        let libraries = self.put(position, &libraries)?;
        let objects = objects.iter().map(|object| Ref::new(to_sabi(*object))).collect();
        let options = Ref::new(to_sabi(self.crates[position].options));
        let output = if self.crates[position].crate_type == CrateType::Test {
            LinkOutput::Command
        } else {
            LinkOutput::Component
        };
        let input = link_input(output, objects, libraries, directives, options);
        let input = self.put(position, &input)?;
        let unit_name = self.name(position);
        let step = self.hand_out(BuildStage::Link, position, unit_name, from_sabi(input.digest()), advanced);
        self.crates[position].stage = CrateStage::Linking { compiled, step };

        Ok(true)
    }

    /// Reads the crate's link: the target's ends the build, and a procedural macro's is the program the crates using
    /// it run.
    fn read_link(
        &mut self,
        position: usize,
        compiled: Compiled,
        result: Digest,
        step: u32,
        advanced: &mut Advanced,
    ) -> Result<bool, Failure> {
        let read =
            self.store.kind::<LinkResult>(Ref::new(to_sabi(result))).and_then(|link| read_linked(&link, &self.store));
        let Some(linked) = self.ready(position, read, advanced)? else {
            return Ok(false);
        };
        match linked {
            Linked::Failed { diagnostics } => {
                self.diagnose(&diagnostics);
                Err(self.failure(position, Some(step), text!("`{}` did not link", self.name(position))))
            }
            Linked::Module { diagnostics, module, wasm } => {
                self.diagnose(&diagnostics);
                advanced.accepted.push(step);
                if position + 1 == self.crates.len() {
                    self.outcome = Outcome::Linked { wasm, diagnostics: self.rendered() };
                    return Ok(false);
                }
                self.crates[position].stage = CrateStage::Macro { compiled, program: from_sabi(module.digest()) };
                Ok(true)
            }
        }
    }

    /// What `read` came to, when it is ready: none, with what it needs fetched named in `advanced`, when it is not.
    fn ready<T>(
        &self,
        position: usize,
        read: Result<T, Unready>,
        advanced: &mut Advanced,
    ) -> Result<Option<T>, Failure> {
        match read {
            Ok(value) => Ok(Some(value)),
            Err(Unready::Fetch(fetch)) => {
                advanced.fetch.extend(fetch);
                Ok(None)
            }
            Err(Unready::Broken(detail)) => Err(self.failure(position, None, detail)),
        }
    }

    /// Frames `value` into the store, for the crate at `position`.
    fn put<K: sabi_contracts::Kind>(&mut self, position: usize, value: &K) -> Result<Ref<K>, Failure> {
        let put = self.store.put_kind(value);
        match put {
            Ok(reference) => Ok(reference),
            Err(Unready::Broken(detail)) => Err(self.failure(position, None, detail)),
            Err(Unready::Fetch(_)) => Err(self.failure(position, None, text!("a {} needs no fetch", K::NAME))),
        }
    }

    /// Hands out a step of `stage` on `input` for the crate at `position`.
    fn hand_out(
        &mut self,
        stage: BuildStage,
        position: usize,
        unit_name: Str,
        input: Digest,
        advanced: &mut Advanced,
    ) -> u32 {
        let id = self.next_step;
        self.next_step += 1;
        advanced.ready.push(Step {
            id,
            stage,
            crate_name: self.name(position),
            unit_name,
            module: self.programs.of(stage),
            input,
        });

        id
    }

    /// The graph's name of the crate at `position`.
    fn name(&self, position: usize) -> Str {
        self.crates[position].name.clone()
    }

    /// Keeps a crate's diagnostics, rendered, when there are any.
    fn diagnose(&mut self, items: &[String]) {
        if !items.is_empty() {
            self.diagnostics.push(render(items));
        }
    }

    /// Every crate's diagnostics so far.
    fn rendered(&self) -> Str {
        Str::from_owned(self.diagnostics.iter().map(Str::as_str).collect())
    }

    /// The failure of the crate at `position`, by `step` when its result says so.
    fn failure(&self, position: usize, step: Option<u32>, detail: Str) -> Failure {
        Failure { crate_name: self.name(position), step, detail, diagnostics: self.rendered() }
    }
}

/// The set of the one prebuilt crate of `prebuilt` named `name`, as a dependency names it.
///
/// # Errors
///
/// Why the name names no one prebuilt crate: the build compiles a crate of that name itself, which a dependency names
/// as a crate of the graph; or the base layer holds none of that name, or several, versions a name cannot tell apart.
fn prebuilt_named(prebuilt: &[PrebuiltLibrary], compiled: &BTreeSet<Str>, name: &Str) -> Result<Digest, Str> {
    if compiled.contains(name) {
        return Err(text!(
            "`{name}` is compiled by the build, so it is named as a crate of the graph, not a prebuilt one"
        ));
    }
    let mut named = prebuilt.iter().filter(|library| library.crate_name == *name);
    match (named.next(), named.count()) {
        (None, _) => Err(text!("the base layer holds no prebuilt `{name}`")),
        (Some(library), 0) => Ok(library.set),
        (Some(_), more) => Err(text!(
            "the base layer holds {} prebuilt `{name}`, versions a dependency's name cannot tell apart",
            more + 1
        )),
    }
}
