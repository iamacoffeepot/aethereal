//! What a deploy decides before and after it publishes: whether its builds are coherent, every one completed and
//! compiled from one tree, or, for a rollback naming none, what the release shipped; and what the library answered of
//! their modules, published as one group (ADR-0054, ADR-0071).

use super::Plan;
use crate::runtime::reactors::{
    ReactorDeployUpdates, SectionInspection, ValidatedReactorsBundle, ValidatedViewsBundle, inspect_programs_section,
    inspect_reactors_section, inspect_views_section,
};
use crate::runtime::release::{ICHOR_STAGE_KEY, KIND_STAGE_KEY, PONG_STAGE_KEY, SANDBOX_STAGE_KEY};
use aethereal_actor::{Answered, Bytes, Turn, section as actor_section};
use aethereal_bloomery_agent::{AgentManifestError, read_agent_manifest};
use aethereal_bloomery_build::BuildStatus as Standing;
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_bloomery_program::{read_wasm_section, unpack};
use aethereal_bloomery_stage::{StageManifestError, read_stage_manifest};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BuildSnapshot, Release};
use aethereal_data::{FixedStr, KindName, Str, text};
use aethereal_library::{BytesPublished, Holder, MadeModule};
use core::fmt::Write as _;

/// The module `build` linked and the tree it was compiled from, as `snapshot`, `BuildView`'s answer of it, tells: or
/// why there is none to publish.
pub fn linked(snapshot: &BuildSnapshot, build: Seq) -> Result<(Ref<Blob>, Ref<Tree>), Str> {
    let number = build.value();
    if snapshot.active.as_ref().is_some_and(|entry| entry.build == build) {
        return Err(text!("build {number} is still running: deploy it once `build_status` shows it completed"));
    }
    if snapshot.queued.iter().any(|entry| entry.build == build) {
        return Err(text!("build {number} is queued: deploy it once `build_status` shows it completed"));
    }
    let Some(entry) = snapshot.ended.iter().find(|entry| entry.build == build) else {
        return Err(text!("no build was requested at {number}"));
    };

    match &entry.record.status {
        Standing::Completed { wasm, .. } => Ok((*wasm, entry.tree())),
        Standing::Failed { failed_crate, detail, .. } => Err(text!(
            "build {number} failed on `{failed_crate}`, so it linked no module: {detail}; `build_status` holds its \
             diagnostics"
        )),
        Standing::Running => Err(text!("build {number} is still running")),
    }
}

/// The tree every build of `builds` was compiled from, and each one's module in their order, as `snapshot` tells: or
/// why they cannot go live together. A deploy is of one commit's tree, so builds of two trees would make the live
/// code a hybrid no commit holds.
/// Validated outputs of [`coherent`]: shared tree, module blobs, and parallel crate targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoherentBuilds {
    pub tree: Ref<Tree>,
    pub modules: Vec<Ref<Blob>>,
    pub targets: Vec<FixedStr<64>>,
}

pub fn coherent(snapshot: &BuildSnapshot, builds: &[Seq]) -> Result<CoherentBuilds, Str> {
    let Some(&first) = builds.first() else {
        return Err(text!("a deploy names at least one completed build"));
    };
    let (_, tree) = linked(snapshot, first)?;
    let mut modules = Vec::with_capacity(builds.len());
    let mut targets = Vec::with_capacity(builds.len());
    for &build in builds {
        let (wasm, built_from) = linked(snapshot, build)?;
        if built_from != tree {
            return Err(text!(
                "builds {} and {} were compiled from different trees ({} and {}): a deploy goes live as one commit's \
                 tree, so build every module from the same tree",
                first.value(),
                build.value(),
                tree.digest(),
                built_from.digest()
            ));
        }
        let target_str = snapshot
            .ended
            .iter()
            .find(|entry| entry.build == build)
            .map_or("", |entry| entry.record.request.target.as_str());
        let target = FixedStr::<64>::try_from(target_str)
            .map_err(|_| text!("build target `{target_str}` exceeds 64-byte StageSet key limit"))?;
        modules.push(wasm);
        targets.push(target);
    }

    Ok(CoherentBuilds { tree, modules, targets })
}

/// The plan of a rollback to `release` at `commit`, naming no build: its modules are the release's screens', and the
/// tree the commit must hold is that of `source`, the commit of the source the release shipped, as read. `main` is
/// where `engine/main` pointed as the deploy began.
pub fn shipped(
    release: &Release,
    source: Option<&Commit>,
    commit: Ref<Commit>,
    main: Option<Ref<Commit>>,
    promote: bool,
) -> Result<Plan, Str> {
    let Some(source) = source else {
        return Err(text!("the release's source commit {} does not read", release.source.digest()));
    };
    let mut modules = Vec::with_capacity(release.screens.len());
    let mut targets = Vec::with_capacity(release.screens.len());
    for (screen_key, &blob) in &release.screens {
        modules.push(blob);
        let stage_key = match screen_key.as_str() {
            "ichor" => ICHOR_STAGE_KEY,
            "kind" => KIND_STAGE_KEY,
            "pong" => PONG_STAGE_KEY,
            "sandbox" => SANDBOX_STAGE_KEY,
            other => other,
        };
        let target = FixedStr::<64>::try_from(stage_key).unwrap_or_default();
        targets.push(target);
    }
    if modules.is_empty() {
        return Err(text!("the release ships no screen modules to roll back to: name the builds to deploy"));
    }

    Ok(Plan {
        commit,
        tree: source.tree,
        builds: Vec::new(),
        modules,
        targets,
        stage_bundles: Vec::new(),
        agent_bundles: Vec::new(),
        reactor_updates: ReactorDeployUpdates::default(),
        promote,
        main,
    })
}

/// Whether a fetched `.wasm` module should be submitted to `Library::PublishBytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibrarySubmission {
    /// Submit to `Library::PublishBytes` (declares actors or carries no recognized Bloomery bundle section).
    Submit,
    /// Skip `Library::PublishBytes` (pure `views`, `reactors`, or `programs` bundle with no `aethereal.declared`).
    Skip,
}

/// Inspects a fetched `.wasm` module for `aethereal.declared` and all recognized Bloomery custom sections
/// (`bloomery.stages`, `bloomery.agents`, `bloomery.views`, `bloomery.reactors`, `bloomery.programs`), recording
/// validated bundle updates on `plan` and refusing any malformed section before `Library` or `Journal` is mutated.
pub fn inspect_module_sections(
    module: &[u8],
    wasm: Ref<Blob>,
    target: FixedStr<64>,
    plan: &mut Plan,
) -> Result<LibrarySubmission, Str> {
    let has_actors = read_wasm_section(module, actor_section::NAME)
        .map_err(|error| text!("a module is not valid WebAssembly: {error}"))?
        .is_some();
    let mut has_bloomery_section = false;

    match read_stage_manifest(module) {
        Ok(manifest) if !manifest.stages.is_empty() => {
            if !target.as_str().is_empty() {
                plan.stage_bundles.push((target, wasm));
            }
            has_bloomery_section = true;
        }
        Ok(_) | Err(StageManifestError::MissingSection) => {}
        Err(why) => return Err(text!("a module's `bloomery.stages` section is invalid: {why}")),
    }

    match read_agent_manifest(module) {
        Ok(manifest) if !manifest.agents.is_empty() => {
            if !target.as_str().is_empty() {
                plan.agent_bundles.push((target, wasm));
            }
            has_bloomery_section = true;
        }
        Ok(_) | Err(AgentManifestError::MissingSection) => {}
        Err(why) => return Err(text!("a module's `bloomery.agents` section is invalid: {why}")),
    }

    if let SectionInspection::Present(names) = inspect_views_section(module)? {
        plan.reactor_updates.views.push(ValidatedViewsBundle { bundle: wasm, names });
        has_bloomery_section = true;
    }

    if let SectionInspection::Present(names) = inspect_reactors_section(module)? {
        plan.reactor_updates.reactors.push(ValidatedReactorsBundle { bundle: wasm, names });
        has_bloomery_section = true;
    }

    if let SectionInspection::Present(()) = inspect_programs_section(module)? {
        plan.reactor_updates.programs.push(wasm);
        has_bloomery_section = true;
    }

    if has_actors || !has_bloomery_section {
        Ok(LibrarySubmission::Submit)
    } else {
        Ok(LibrarySubmission::Skip)
    }
}

/// The builds `builds` names, each once, in the order first named.
pub fn distinct(builds: &[Seq]) -> Vec<Seq> {
    let mut distinct: Vec<Seq> = Vec::with_capacity(builds.len());
    for &build in builds {
        if !distinct.contains(&build) {
            distinct.push(build);
        }
    }

    distinct
}

/// The number of the publish the library answered, and each kind the group's modules made the head of, sorted: or why
/// it was not published, each holder named when live actors kept it from being.
pub fn published<A>(answered: Answered<BytesPublished>, turn: &mut Turn<'_, A>) -> Result<(u64, Vec<KindName>), Str> {
    let published = match answered {
        Answered::Yes(published) => published,
        Answered::No(why) => return Err(text!("the library did not answer: {why:?}")),
    };

    match published {
        BytesPublished::Published { publish, made } => {
            let kinds = made_kinds(&made, turn)?;
            Ok((publish, kinds))
        }
        BytesPublished::Unfit { .. } => Err(text!("a module is none this engine runs; the library's log says why")),
        BytesPublished::MakesNothing { .. } => Err(text!("a module makes no actor kind")),
        BytesPublished::Twice { kind } => Err(text!("the modules make the kind `{kind}` twice")),
        BytesPublished::Dependents { holders } => {
            let holders = unpack::<Vec<Holder>>(turn.read(&holders))
                .map_err(|error| text!("the actors that kept it do not read: {error}"))?;
            Err(dependents(&holders))
        }
        BytesPublished::Refused => Err(text!("the engine refused it; the library's log says why")),
        BytesPublished::Nothing => Err(text!("no module was sent")),
        BytesPublished::Unopened => Err(text!("the library is still publishing `Code` as the program starts")),
    }
}

/// Each kind a published group makes, sorted, read from the `made` blob of [`BytesPublished::Published`].
pub fn made_kinds<A>(made: &Bytes, turn: &Turn<'_, A>) -> Result<Vec<KindName>, Str> {
    let made =
        unpack::<Vec<MadeModule>>(turn.read(made)).map_err(|error| text!("what it made does not read: {error}"))?;
    let mut kinds: Vec<KindName> = made.into_iter().flat_map(|MadeModule { kinds, .. }| kinds).collect();
    kinds.sort();

    Ok(kinds)
}

/// Why `holders` kept the modules from being published, each named with the kinds it relies on that they drop.
fn dependents(holders: &[Holder]) -> Str {
    let mut why = String::from("live actors outside it rely on kinds it drops:");
    for Holder { path, kinds } in holders {
        let _ = write!(why, " `{path}` on {kinds:?};");
    }
    why.push_str(" publish modules that keep those kinds, or end those actors first");

    Str::from_owned(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_build::{BaseLayer, BuildGraph, BuildRecord, BuildRequested, SabiToolchain};
    use aethereal_bloomery_journal::Batch;
    use aethereal_bloomery_tree::{Name, Node};
    use aethereal_bloomery_views::BuildEntry;
    use std::collections::BTreeMap;

    /// A build at `build` of a tree holding the file `marker`, standing as `status` says.
    fn entry(build: u64, marker: &str, status: Standing) -> BuildEntry {
        let mut batch = Batch::new();
        let staged = (
            batch.stage(&Blob(marker.as_bytes().to_vec())).and_then(|file| {
                let name = Name::parse(marker).unwrap_or_else(|error| panic!("a name: {error:?}"));
                batch.stage(&Tree::new(BTreeMap::from([(name, Node::File(file))])))
            }),
            batch.stage(&SabiToolchain { analyse: blob(b"analyse"), emit: blob(b"emit"), link: blob(b"link") }),
            batch.stage(&BaseLayer {
                triple: text!("wasm32-unknown-unknown"),
                sysroot_libraries: Vec::new(),
                libraries: Vec::new(),
                test_harness: aethereal_bloomery_build::TestHarness::Absent,
                artifacts: Vec::new(),
            }),
            batch.stage(&BuildGraph { target: text!("app"), crates: Vec::new() }),
        );
        let (Ok(tree), Ok(toolchain), Ok(base), Ok(graph)) = staged else {
            panic!("a request's artifacts stage");
        };
        let request = BuildRequested { target: text!("app"), tree, toolchain, base, graph };
        let record = BuildRecord { request, completed_steps: 0, failed_steps: Vec::new(), status };

        BuildEntry { build: Seq::new(build), record }
    }

    fn blob(bytes: &[u8]) -> Ref<Blob> {
        Batch::new().stage(&Blob(bytes.to_vec())).unwrap_or_else(|error| panic!("a blob stages: {error}"))
    }

    fn completed(module: &[u8]) -> Standing {
        Standing::Completed { wasm: blob(module), cached_steps: 0, ran_steps: 2, diagnostics: Str::default() }
    }

    #[test]
    fn only_completed_builds_of_one_tree_deploy_together() {
        // Catches a running or queued build deployed before it linked anything, a failed build's absent module taken
        // for one, builds of two trees published as one commit's code, and the modules out of the builds' order.
        let snapshot = BuildSnapshot {
            active: Some(entry(1, "a.rs", Standing::Running)),
            queued: vec![entry(2, "a.rs", Standing::Running)],
            ended: vec![
                entry(3, "a.rs", completed(b"three")),
                entry(4, "a.rs", completed(b"four")),
                entry(5, "b.rs", completed(b"five")),
                entry(
                    6,
                    "a.rs",
                    Standing::Failed {
                        failed_crate: text!("app"),
                        detail: text!("broken"),
                        diagnostics: Str::default(),
                    },
                ),
            ],
            ..BuildSnapshot::default()
        };
        let deployed = |builds: &[u64]| coherent(&snapshot, &builds.iter().copied().map(Seq::new).collect::<Vec<_>>());

        let tree = snapshot.ended[0].tree();
        assert_eq!(
            deployed(&[4, 3]),
            Ok(CoherentBuilds {
                tree,
                modules: vec![blob(b"four"), blob(b"three")],
                targets: vec![
                    FixedStr::<64>::try_from("app").expect("target"),
                    FixedStr::<64>::try_from("app").expect("target"),
                ],
            })
        );
        let refusals = [
            (vec![1], "still running"),
            (vec![2], "queued"),
            (vec![6], "failed on `app`"),
            (vec![7], "no build was requested"),
            (vec![3, 5], "different trees"),
            (vec![], "at least one"),
        ];
        for (builds, why) in refusals {
            let refused = deployed(&builds);
            assert!(refused.as_ref().is_err_and(|refused| refused.contains(why)), "{why}: {refused:?}");
        }
    }
}
