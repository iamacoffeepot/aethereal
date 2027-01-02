//! What CI runs, one list for CI and a local run: each of CI's jobs calls `cargo xtask check <job>`, a bare
//! `cargo xtask check` runs the core jobs in order, and `cargo xtask check hygiene` runs the full daily hygiene sweep
//! (format, deny, pedantic/nursery + rustdoc, browser host, and full-workspace tests).
//!
//! The format job also fails on an attribute line wider than rustfmt's `max_width`, which rustfmt itself leaves as
//! written ([`attribute_width`]), and enforces workspace AST style gates against `xtask/style-baseline.toml`
//! ([`style`]).
//!
//! The clippy and test jobs run for every package, or, given `-p <package>` flags, those packages alone: a pull
//! request's CI hands them what `cargo xtask affected` selects, and a push to `main` or daily hygiene runs them bare.

mod attribute_width;
pub mod style;

use crate::affected;
use crate::affected::graph::Workspace;
use crate::affected::select::Selection;
use crate::cargo;
use crate::failure::Failure;
use std::collections::BTreeSet;
use std::env;

/// One of CI's jobs, as the cargo commands it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    /// Format: the code is as rustfmt writes it, no attribute line is wider than `max_width`, and AST style gates pass.
    Fmt,
    /// Deny: dependencies checked against advisories, licences, bans, and sources (`deny.toml`).
    Deny,
    /// Clippy: fast safety and correctness lints for the packages [`Scope`] names, with warnings denied.
    Clippy,
    /// Pedantic: full-workspace pedantic/nursery/style clippy plus rustdoc with warnings denied (daily hygiene).
    Pedantic,
    /// Browser host: the workspace linted for wasm32, where a browser's host itself runs (ADR-0001).
    Browser,
    /// Test: the tests, then the doctests, of the packages [`Scope`] names.
    Test,
    /// Hygiene: the full daily sweep (`fmt`, `deny`, `pedantic`, `browser`, and full-workspace `test`).
    Hygiene,
    /// Preflight: single fast pre-push pass (`fmt` scoped to changed files, stubbed `clippy`, stubbed `rustdoc`, and
    /// `browser` when affected).
    Preflight,
}

/// Which packages `clippy`, `test`, or `preflight` runs against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every package in the workspace: a bare `check`, `hygiene`, and every push to `main`.
    Workspace,
    /// These packages alone, never none: what `cargo xtask affected` selects for a pull request.
    Packages(BTreeSet<String>),
}

/// Which git base scopes changed-file style checks (`fmt --base <ref>` and `preflight`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BaseScope {
    /// Scan every workspace file (default for `check fmt`, `check`, and `check hygiene`).
    All,
    /// Scan only files changed relative to this base ref (including uncommitted working-tree edits).
    Since(affected::Base),
}

/// Which relative workspace paths style and attribute-width scanners inspect.
#[derive(Debug, PartialEq, Eq)]
pub enum PathFilter {
    /// Inspect every scanned `.rs` file in the workspace.
    All,
    /// Inspect only files whose workspace-relative POSIX path is in this set.
    Only(BTreeSet<String>),
}

impl PathFilter {
    /// Whether `relative` (a workspace-relative POSIX path) is inspected under this filter.
    pub fn includes(&self, relative: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(paths) => paths.contains(relative),
        }
    }
}

/// One cargo invocation belonging to a [`Job`]: its arguments and any extra environment variables it sets.
#[derive(Debug, PartialEq, Eq)]
struct Step {
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
}

/// Static specification for one lint step.
struct LintStep {
    args: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
}

const NO_ENV: &[(&str, &str)] = &[];
const STUB_BUNDLED_WASM: &[(&str, &str)] = &[("AETHEREAL_STUB_BUNDLED_WASM", "1")];
const HYGIENE_DOC_ENV: &[(&str, &str)] = &[
    ("AETHEREAL_STUB_BUNDLED_WASM", "1"),
    (
        "RUSTDOCFLAGS",
        "-W rustdoc::redundant_explicit_links -W rustdoc::broken_intra_doc_links -W rustdoc::private_intra_doc_links \
         -D warnings",
    ),
];
const ECHO_MANIFEST: &str = "crates/aethereal-chassis-headless/guests/echo/Cargo.toml";

/// The crates whose roots a guest asks, built without `host`, and tested in that build too, where their pinned kinds
/// must come to the ids a host's build computes: those whose actors only a build with it runs (`#[actor(run(with =
/// "host"))]`) write their state erased without it, the WASI root, whose state holds nothing of its host's, keeps
/// its one layout, and the build driver's crate, whose journal vocabulary a guest reads without the driver
/// (ADR-0006, ADR-0059, ADR-0071).
const ADDRESSED_WITHOUT_HOST: [&str; 4] =
    ["aethereal-bloomery-acp", "aethereal-bloomery-build", "aethereal-render", "aethereal-wasi"];

/// Packages whose `build.rs` compiles test-only `wasm32` guests consumed solely by their own tests or examples: when a
/// narrowed test selection does not include one of these packages, stubbing its nested guests avoids compiling unused
/// `cdylib` modules while preserving real guest builds whenever the package itself is tested.
const TEST_ONLY_WASM_PACKAGES: [&str; 3] =
    ["aethereal-chassis-headless", "aethereal-ichor-mesh", "aethereal-ichor-render"];

/// Capability crates a wasm guest names for their mail kinds without their host/GPU side (ADR-0001), plus Ichor crates
/// packed into the Sabi base.
const GUEST_NAMED_PACKAGES: [&str; 11] = [
    "aethereal-render",
    "aethereal-window",
    "aethereal-pace",
    "aethereal-bloomery-acp",
    "aethereal-bloomery-build",
    "aethereal-bloomery-git",
    "aethereal-wasi",
    "aethereal-ichor-asset",
    "aethereal-ichor-mesh",
    "aethereal-ichor-render",
    "aethereal-ichor-viewer",
];

/// Capability crates whose guest-addressable actor marker lives behind `mail` so view/reactor bundles can still depend
/// on their bare vocabulary without the actor runtime (ADR-0006, ADR-0065, ADR-0068).
const MAIL_FEATURE_PACKAGES: [&str; 3] =
    ["aethereal-bloomery-reactor", "aethereal-bloomery-git", "aethereal-bloomery-agent"];

/// The lint of [`GUEST_NAMED_PACKAGES`] built without `host` as a wasm guest builds them.
const GUEST_NAMED_LINT: &[&str] = &[
    "clippy",
    "-p",
    "aethereal-render",
    "-p",
    "aethereal-window",
    "-p",
    "aethereal-pace",
    "-p",
    "aethereal-bloomery-acp",
    "-p",
    "aethereal-bloomery-build",
    "-p",
    "aethereal-bloomery-git",
    "-p",
    "aethereal-wasi",
    "-p",
    "aethereal-ichor-asset",
    "-p",
    "aethereal-ichor-mesh",
    "-p",
    "aethereal-ichor-render",
    "-p",
    "aethereal-ichor-viewer",
    "--no-default-features",
    "--target",
    "wasm32-unknown-unknown",
    "--",
    "-D",
    "warnings",
];

/// Strict clippy tail flags run by [`Job::Pedantic`] and daily [`Job::Hygiene`]: re-enables pedantic, nursery, style
/// lints, and `unfulfilled_lint_expectations` while preserving the workspace's intentional `allow` overrides.
const PEDANTIC_CLIPPY_TAIL: &[&str] = &[
    "--no-deps",
    "--all-targets",
    "--all-features",
    "--",
    "-W",
    "clippy::pedantic",
    "-W",
    "clippy::nursery",
    "-W",
    "unused_qualifications",
    "-W",
    "clippy::absolute_paths",
    "-W",
    "clippy::cloned_instead_of_copied",
    "-W",
    "clippy::uninlined_format_args",
    "-W",
    "clippy::unreadable_literal",
    "-W",
    "unfulfilled_lint_expectations",
    "-A",
    "clippy::collapsible_if",
    "-A",
    "clippy::float_cmp",
    "-A",
    "clippy::future_not_send",
    "-A",
    "clippy::missing_const_for_fn",
    "-A",
    "clippy::missing_errors_doc",
    "-A",
    "clippy::needless_pass_by_ref_mut",
    "-A",
    "clippy::too_long_first_doc_paragraph",
    "-D",
    "warnings",
];

/// The guest-named crate that draws with [`SCREEN_PACKAGE`], so a change to the screen selects it as a dependent.
const SCREEN_GUEST_PACKAGE: &str = "aethereal-ichor-viewer";

/// The shared widget crate over `aethereal-ui`, selected by a change to either. Neither runs [`Job::Browser`] on a pull
/// request.
const SCREEN_PACKAGE: &str = "aethereal-lattice";

/// Whether a narrowed PR selection `packages` reaches any browser chassis, headless echo guest, or wasm32 guest-named
/// capability crate checked by [`Job::Browser`].
///
/// Any change to a transitive dependency of `aethereal-chassis-browser` (`aethereal-actor`, `aethereal-data`,
/// `aethereal-render`, `aethereal-substrate`, `aethereal-window`, etc.) includes `aethereal-chassis-browser` in the
/// reverse-dependency closure, and any change to the nested `guests/echo` crate includes `aethereal-chassis-headless`.
///
/// [`SCREEN_GUEST_PACKAGE`] counts only when [`SCREEN_PACKAGE`] is not selected too: otherwise every change to the
/// screen would run the job. A pull request changing both leaves the viewer's wasm32 lint to `main` and the daily sweep.
pub fn browser_affected(packages: &BTreeSet<String>) -> bool {
    let core_browser =
        packages.contains("aethereal-chassis-browser") || packages.contains("aethereal-chassis-headless");
    let through_screen = packages.contains(SCREEN_PACKAGE);
    let guest_named = GUEST_NAMED_PACKAGES
        .iter()
        .filter(|name| !(through_screen && **name == SCREEN_GUEST_PACKAGE))
        .any(|name| packages.contains(*name));
    let mail_feature = MAIL_FEATURE_PACKAGES.iter().any(|name| packages.contains(*name));
    core_browser || guest_named || mail_feature
}

impl Job {
    /// Core jobs run by a bare `cargo xtask check`: lints first, as they fail soonest.
    pub const ALL: [Self; 5] = [Self::Fmt, Self::Deny, Self::Clippy, Self::Browser, Self::Test];

    /// Every job accepted by `cargo xtask check <job>`, in canonical execution order.
    pub const ALL_NAMED: [Self; 8] = [
        Self::Fmt,
        Self::Deny,
        Self::Clippy,
        Self::Pedantic,
        Self::Browser,
        Self::Test,
        Self::Hygiene,
        Self::Preflight,
    ];

    /// Jobs run by the daily hygiene sweep (`cargo xtask check hygiene`).
    pub const HYGIENE_JOBS: [Self; 5] = [Self::Fmt, Self::Deny, Self::Pedantic, Self::Browser, Self::Test];

    /// The job a command line names.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL_NAMED.into_iter().find(|job| job.name() == name)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Fmt => "fmt",
            Self::Deny => "deny",
            Self::Clippy => "clippy",
            Self::Pedantic => "pedantic",
            Self::Browser => "browser",
            Self::Test => "test",
            Self::Hygiene => "hygiene",
            Self::Preflight => "preflight",
        }
    }

    /// The cargo commands the static lint jobs run, in order, each with its arguments and environment.
    const fn lints(self) -> &'static [LintStep] {
        match self {
            Self::Fmt => &[
                LintStep { args: &["fmt", "--all", "--", "--check"], env: NO_ENV },
                // Excluded from the workspace because the headless chassis builds it separately for wasm32.
                LintStep { args: &["fmt", "--manifest-path", ECHO_MANIFEST, "--all", "--", "--check"], env: NO_ENV },
            ],
            Self::Deny => &[LintStep { args: &["deny", "check"], env: NO_ENV }],

            Self::Browser => &[
                LintStep {
                    args: &[
                        "clippy",
                        "--workspace",
                        "--all-features",
                        "--target",
                        "wasm32-unknown-unknown",
                        "--",
                        "-D",
                        "warnings",
                    ],
                    env: NO_ENV,
                },
                // The browser chassis's examples are the pages themselves, which a native build compiles empty.
                LintStep {
                    args: &[
                        "clippy",
                        "-p",
                        "aethereal-chassis-browser",
                        "--all-targets",
                        "--target",
                        "wasm32-unknown-unknown",
                        "--",
                        "-D",
                        "warnings",
                    ],
                    env: NO_ENV,
                },
                // Capability crates a wasm guest names for their mail kinds without their host/GPU side (ADR-0001).
                LintStep { args: GUEST_NAMED_LINT, env: NO_ENV },
                // Mail interfaces actor guests address without the host runtime (ADR-0006, ADR-0065, ADR-0068).
                LintStep {
                    args: &[
                        "clippy",
                        "-p",
                        "aethereal-bloomery-reactor",
                        "-p",
                        "aethereal-bloomery-git",
                        "-p",
                        "aethereal-bloomery-agent",
                        "--no-default-features",
                        "--features",
                        "mail",
                        "--target",
                        "wasm32-unknown-unknown",
                        "--",
                        "-D",
                        "warnings",
                    ],
                    env: NO_ENV,
                },
                // Excluded from the workspace: lint the headless chassis's wasm32 echo guest explicitly.
                LintStep {
                    args: &[
                        "clippy",
                        "--manifest-path",
                        ECHO_MANIFEST,
                        "--all-targets",
                        "--target",
                        "wasm32-unknown-unknown",
                        "--",
                        "-D",
                        "warnings",
                    ],
                    env: NO_ENV,
                },
            ],
            Self::Clippy | Self::Pedantic | Self::Test | Self::Hygiene | Self::Preflight => &[],
        }
    }

    /// The cargo steps the job runs, in order.
    fn steps(self, scope: &Scope) -> Result<Vec<Step>, Failure> {
        let steps = match (self, scope) {
            (Self::Clippy, _) => vec![clippy_step(scope)],
            (Self::Pedantic, _) => pedantic_steps(&Workspace::load()?.explicit_members()?),
            (Self::Test, Scope::Workspace) => test_steps(scope, &BTreeSet::new()),
            (Self::Test, Scope::Packages(_)) => test_steps(scope, &Workspace::load()?.libraries()),
            (Self::Fmt | Self::Deny | Self::Browser, _) => self.lints().iter().map(static_step).collect(),
            (Self::Hygiene | Self::Preflight, _) => Vec::new(),
        };
        Ok(steps)
    }
}

/// Converts a static [`LintStep`] into an owned [`Step`].
fn static_step(step: &LintStep) -> Step {
    Step {
        args: command(step.args, Vec::new(), &[]),
        env: step.env.iter().map(|(key, value)| (*key, (*value).to_owned())).collect(),
    }
}

/// The daily hygiene lint steps: strict pedantic/nursery/style clippy over explicit workspace members, plus full
/// workspace rustdoc with warnings denied.
fn pedantic_steps(members: &BTreeSet<String>) -> Vec<Step> {
    let clippy = Step {
        args: command(&["clippy"], package_args(members.iter()), PEDANTIC_CLIPPY_TAIL),
        env: STUB_BUNDLED_WASM.iter().map(|(key, value)| (*key, (*value).to_owned())).collect(),
    };
    let doc = Step {
        args: command(&["doc", "--workspace", "--no-deps", "--all-features"], Vec::new(), &[]),
        env: HYGIENE_DOC_ENV.iter().map(|(key, value)| (*key, (*value).to_owned())).collect(),
    };
    vec![clippy, doc]
}

/// The fast PR clippy command for `scope`, stubbing bundled wasm `cdylib`s and omitting rustdoc (owned by hygiene).
fn clippy_step(scope: &Scope) -> Step {
    let target = match scope {
        Scope::Workspace => vec![String::from("--workspace")],
        Scope::Packages(packages) => package_args(packages.iter()),
    };
    Step {
        args: command(&["clippy"], target, &["--no-deps", "--all-targets", "--all-features", "--", "-D", "warnings"]),
        env: vec![("AETHEREAL_STUB_BUNDLED_WASM", String::from("1"))],
    }
}

/// Environment overrides for a narrowed test run: stubs test-only wasm guest builds of packages not being tested.
fn test_stub_env(scope: &Scope) -> Vec<(&'static str, String)> {
    let Scope::Packages(packages) = scope else {
        return Vec::new();
    };
    let stubbed: Vec<&str> = TEST_ONLY_WASM_PACKAGES.into_iter().filter(|name| !packages.contains(*name)).collect();
    if stubbed.is_empty() {
        return Vec::new();
    }

    vec![("AETHEREAL_STUB_BUNDLED_WASM", stubbed.join(","))]
}

/// The test job's steps for `scope`, given the members with a library target.
///
/// nextest runs each test in a process of its own, and runs no doctests: the doctests, which hold the `compile_fail`
/// checks of what a declaration refuses, run after it under `cargo test`. nextest reads its profile from
/// `NEXTEST_PROFILE`, which CI sets to `ci`. `cargo test --doc` refuses a `-p` naming a package with no library, so
/// narrowed selections run library packages together (keeping identical `-p` flags and feature unification across
/// `nextest` and `test --doc` so doctests never trigger a workspace recompile) and binary-only packages in their own
/// `nextest` pass. Last, the libraries of the [`ADDRESSED_WITHOUT_HOST`] crates the selection names are tested again
/// without their default `host`, as a guest builds them.
fn test_steps(scope: &Scope, libraries: &BTreeSet<String>) -> Vec<Step> {
    let env = test_stub_env(scope);
    let addressed: Vec<String> = ADDRESSED_WITHOUT_HOST.iter().map(|name| (*name).to_owned()).collect();
    let mut commands = Vec::new();
    let guests = match scope {
        Scope::Workspace => {
            commands.push(command(&["nextest", "run"], vec![String::from("--workspace")], &["--all-features"]));
            commands.push(command(&["test"], vec![String::from("--workspace")], &["--all-features", "--doc"]));
            package_args(addressed.iter())
        }
        Scope::Packages(packages) => {
            let selected_libs = package_args(packages.intersection(libraries));
            let selected_bins = package_args(packages.difference(libraries));
            if !selected_libs.is_empty() {
                commands.push(command(&["nextest", "run"], selected_libs.clone(), &["--all-features"]));
                commands.push(command(&["test"], selected_libs, &["--all-features", "--doc"]));
            }
            if !selected_bins.is_empty() {
                commands.push(command(&["nextest", "run"], selected_bins, &["--all-features"]));
            }
            package_args(addressed.iter().filter(|name| packages.contains(*name)))
        }
    };

    if !guests.is_empty() {
        commands.push(command(&["nextest", "run"], guests, &["--no-default-features", "--lib"]));
    }
    let mail_flags: Vec<String> = MAIL_FEATURE_PACKAGES
        .iter()
        .filter(|name| match scope {
            Scope::Workspace => true,
            Scope::Packages(packages) => packages.contains(**name),
        })
        .flat_map(|name| [String::from("-p"), String::from(*name)])
        .collect();
    if !mail_flags.is_empty() {
        commands.push(command(
            &["nextest", "run"],
            mail_flags,
            &["--no-default-features", "--features", "mail", "--lib"],
        ));
    }

    commands.into_iter().map(|args| Step { args, env: env.clone() }).collect()
}

/// `-p <package>` for each of `packages`.
fn package_args<'name>(packages: impl Iterator<Item = &'name String>) -> Vec<String> {
    packages.flat_map(|name| [String::from("-p"), name.clone()]).collect()
}

/// One command's arguments: `head`, the packages it runs for, and `tail`.
fn command(head: &[&str], packages: Vec<String>, tail: &[&str]) -> Vec<String> {
    head.iter().map(|arg| (*arg).to_owned()).chain(packages).chain(tail.iter().map(|arg| (*arg).to_owned())).collect()
}

/// The fast PR rustdoc step for `scope`, stubbing bundled wasm `cdylib`s and denying broken or private links.
fn preflight_doc_step(scope: &Scope) -> Step {
    let target = match scope {
        Scope::Workspace => vec![String::from("--workspace")],
        Scope::Packages(packages) => package_args(packages.iter()),
    };
    Step {
        args: command(&["doc"], target, &["--no-deps", "--all-features"]),
        env: HYGIENE_DOC_ENV.iter().map(|(key, value)| (*key, (*value).to_owned())).collect(),
    }
}

/// The cargo steps [`Job::Preflight`] runs after scoped format checks: stubbed clippy, stubbed rustdoc, and browser
/// wasm32 lints when `scope` reaches browser or guest-named crates.
fn preflight_steps(scope: &Scope) -> Vec<Step> {
    let mut steps = vec![clippy_step(scope), preflight_doc_step(scope)];
    let needs_browser = match scope {
        Scope::Workspace => true,
        Scope::Packages(packages) => browser_affected(packages),
    };
    if needs_browser {
        steps.extend(Job::Browser.lints().iter().map(static_step));
    }

    steps
}

/// Runs one concrete job's commands and post-steps.
fn run_job(job: Job, scope: &Scope, filter: &PathFilter) -> Result<(), Failure> {
    let name = job.name();
    eprintln!("running check={name}");
    for step in job.steps(scope)? {
        run_step(name, job == Job::Test, &step)?;
    }
    if job == Job::Fmt {
        attribute_width::check(cargo::root(), filter)?;
        style::check(cargo::root(), filter)?;
    }
    eprintln!("passed check={name}");
    Ok(())
}

/// Executes one cargo [`Step`] for `job_name`.
fn run_step(job_name: &str, cap_lavapipe: bool, step: &Step) -> Result<(), Failure> {
    let mut invocation = cargo::command();
    invocation.args(&step.args);
    let set_lavapipe = cap_lavapipe && env::var_os("LP_NUM_THREADS").is_none();
    if set_lavapipe {
        // Cap Mesa lavapipe rasterizer threads so parallel nextest workers do not oversubscribe cores.
        invocation.env("LP_NUM_THREADS", "2");
    }
    for (key, value) in &step.env {
        invocation.env(key, value);
    }

    cargo::run(&mut invocation, &format!("check={job_name}"))
}

/// Resolves the workspace [`PathFilter`] implied by `base`.
fn resolve_path_filter(base: &BaseScope) -> Result<PathFilter, Failure> {
    let BaseScope::Since(base_ref) = base else {
        return Ok(PathFilter::All);
    };
    let root = cargo::root();
    let resolved = affected::resolve_working_base(root, base_ref)?;
    let changed = affected::working_changed_paths(root, &resolved)?;
    Ok(PathFilter::Only(changed.into_iter().collect()))
}

/// Runs the single fast pre-push preflight: scoped format/style checks on changed files, then stubbed clippy, stubbed
/// rustdoc, and browser wasm32 lints when affected.
fn run_preflight(scope: &Scope, base: &BaseScope) -> Result<(), Failure> {
    let effective_base = match base {
        BaseScope::All => affected::Base::MergeBase,
        BaseScope::Since(base_ref) => base_ref.clone(),
    };
    let (changed, selection) = affected::select_working(cargo::root(), &effective_base)?;
    let filter = PathFilter::Only(changed.into_iter().collect());
    run_job(Job::Fmt, &Scope::Workspace, &filter)?;

    let target_scope = match scope {
        Scope::Packages(_) => scope.clone(),
        Scope::Workspace => match selection {
            Selection::Nothing => {
                eprintln!("passed check=preflight packages=none");
                return Ok(());
            }
            Selection::Packages(packages) => Scope::Packages(packages),
            Selection::Every(_) => Scope::Workspace,
        },
    };

    eprintln!("running check=preflight");
    for step in preflight_steps(&target_scope) {
        run_step("preflight", false, &step)?;
    }
    eprintln!("passed check=preflight");
    Ok(())
}

/// Runs each job's commands, in order, stopping at the first that fails.
pub fn run(jobs: &[Job], scope: &Scope, base: &BaseScope) -> Result<(), Failure> {
    for job in jobs {
        match *job {
            Job::Hygiene => {
                for hygiene_job in Job::HYGIENE_JOBS {
                    run_job(hygiene_job, &Scope::Workspace, &PathFilter::All)?;
                }
            }
            Job::Preflight => run_preflight(scope, base)?,
            Job::Fmt => {
                let filter = resolve_path_filter(base)?;
                run_job(Job::Fmt, scope, &filter)?;
            }
            other => run_job(other, scope, &PathFilter::All)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ECHO_MANIFEST, Job, PathFilter, Scope, browser_affected, preflight_steps, test_steps};
    use std::collections::BTreeSet;

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_selection_s_doctests_name_only_its_packages_with_a_library_and_share_lib_unification() {
        // Catches `cargo test --doc -p xtask`, which cargo refuses as xtask has no library, and catches mixing
        // binary-only `xtask` into the library `nextest` invocation, which changes feature unification and forces
        // `cargo test --doc` to recompile the dependency graph.
        let libraries = names(&["aethereal-data", "aethereal-ui"]);

        let mixed = test_steps(&Scope::Packages(names(&["aethereal-ui", "xtask"])), &libraries);
        assert_eq!(mixed.len(), 3, "library nextest, library doctests, then binary-only nextest");
        assert_eq!(mixed[0].args, ["nextest", "run", "-p", "aethereal-ui", "--all-features"]);
        assert_eq!(mixed[1].args, ["test", "-p", "aethereal-ui", "--all-features", "--doc"]);
        assert_eq!(mixed[2].args, ["nextest", "run", "-p", "xtask", "--all-features"]);

        let bin_only = test_steps(&Scope::Packages(names(&["xtask"])), &libraries);
        assert_eq!(bin_only.len(), 1, "no doctest command at all when no package selected has a library");
        assert_eq!(bin_only[0].args, ["nextest", "run", "-p", "xtask", "--all-features"]);
    }

    #[test]
    fn a_crate_a_guest_addresses_is_tested_as_a_guest_builds_it() {
        // Catches a selection that tests the renderer only with `host`: its erased state, and the kind a guest
        // computes from it, would never be built by a test, and a layout that drifted from the host's would pass.
        let libraries = names(&["aethereal-render", "aethereal-ui"]);

        let selected = test_steps(&Scope::Packages(names(&["aethereal-render", "aethereal-ui"])), &libraries);
        let Some(guest) = selected.last() else {
            panic!("the selection's commands");
        };
        assert_eq!(guest.args, ["nextest", "run", "-p", "aethereal-render", "--no-default-features", "--lib"]);

        let unselected = test_steps(&Scope::Packages(names(&["aethereal-ui"])), &libraries);
        assert!(unselected.iter().all(|step| !step.args.iter().any(|arg| arg == "--no-default-features")));

        let reactor = test_steps(
            &Scope::Packages(names(&["aethereal-bloomery-reactor"])),
            &names(&["aethereal-bloomery-reactor"]),
        );
        let Some(reactor_mail) = reactor.last() else {
            panic!("the reactor selection's commands");
        };
        assert_eq!(
            reactor_mail.args,
            [
                "nextest",
                "run",
                "-p",
                "aethereal-bloomery-reactor",
                "--no-default-features",
                "--features",
                "mail",
                "--lib"
            ],
        );
    }

    #[test]
    fn test_job_stubs_unselected_test_only_wasm_crates_only() {
        // Catches compiling 11 headless test guests during Bloomery PRs, and catches stubbing headless or an Ichor
        // crate when its own tests are actually selected.
        let libraries = names(&["aethereal-chassis-bloomery", "aethereal-chassis-headless", "aethereal-ichor-mesh"]);

        let bloomery_only = test_steps(&Scope::Packages(names(&["aethereal-chassis-bloomery"])), &libraries);
        assert_eq!(
            bloomery_only[0].env,
            [(
                "AETHEREAL_STUB_BUNDLED_WASM",
                String::from("aethereal-chassis-headless,aethereal-ichor-mesh,aethereal-ichor-render")
            )],
        );

        let with_headless = test_steps(&Scope::Packages(names(&["aethereal-chassis-headless"])), &libraries);
        assert_eq!(
            with_headless[0].env,
            [("AETHEREAL_STUB_BUNDLED_WASM", String::from("aethereal-ichor-mesh,aethereal-ichor-render"))]
        );

        let workspace = test_steps(&Scope::Workspace, &libraries);
        assert!(workspace.iter().all(|step| step.env.is_empty()), "full workspace tests build all real wasm guests");
    }

    #[test]
    fn clippy_job_scopes_packages_and_omits_rustdoc() {
        // Catches PR clippy falling back to full-workspace rustdoc or ignoring `-p` package selections.
        let Ok(workspace_steps) = Job::Clippy.steps(&Scope::Workspace) else {
            panic!("workspace clippy steps build");
        };
        assert_eq!(workspace_steps.len(), 1);
        assert_eq!(
            workspace_steps[0].args,
            ["clippy", "--workspace", "--no-deps", "--all-targets", "--all-features", "--", "-D", "warnings"]
        );
        assert_eq!(workspace_steps[0].env, [("AETHEREAL_STUB_BUNDLED_WASM", String::from("1"))]);

        let Ok(scoped_steps) = Job::Clippy.steps(&Scope::Packages(names(&["aethereal-ui", "xtask"]))) else {
            panic!("scoped clippy steps build");
        };
        assert_eq!(scoped_steps.len(), 1);
        assert_eq!(
            scoped_steps[0].args,
            [
                "clippy",
                "-p",
                "aethereal-ui",
                "-p",
                "xtask",
                "--no-deps",
                "--all-targets",
                "--all-features",
                "--",
                "-D",
                "warnings",
            ]
        );
    }

    #[test]
    fn pedantic_job_enforces_pedantic_nursery_and_rustdoc_with_warnings_denied() {
        let Ok(steps) = Job::Pedantic.steps(&Scope::Workspace) else {
            panic!("pedantic steps build");
        };
        assert_eq!(steps.len(), 2);
        assert!(steps[0].args.windows(2).any(|pair| pair == ["-p", "xtask"]), "explicit members are linted");
        assert!(
            !steps[0].args.iter().any(|arg| arg == "aethereal-guest-echo"),
            "excluded standalone guest fixtures are not forced through workspace pedantic lints",
        );
        assert!(steps[0].args.iter().any(|arg| arg == "clippy::pedantic"));
        assert!(steps[0].args.iter().any(|arg| arg == "clippy::nursery"));
        assert!(steps[0].args.iter().any(|arg| arg == "unfulfilled_lint_expectations"));
        assert_eq!(steps[1].args, ["doc", "--workspace", "--no-deps", "--all-features"]);
        assert!(steps[1].env.iter().any(|(key, value)| *key == "RUSTDOCFLAGS" && value.contains("-D warnings")));
    }

    #[test]
    fn browser_affected_matches_browser_echo_and_guest_named_crates() {
        assert!(!browser_affected(&names(&["aethereal-bloomery-desk", "aethereal-chassis-bloomery", "xtask"])));
        assert!(!browser_affected(&names(&["aethereal-ui", "aethereal-lattice", "xtask"])));
        assert!(browser_affected(&names(&["aethereal-chassis-browser", "xtask"])));
        assert!(browser_affected(&names(&["aethereal-chassis-headless", "xtask"])));
        assert!(browser_affected(&names(&["aethereal-ichor-mesh", "xtask"])));
        assert!(browser_affected(&names(&["aethereal-bloomery-reactor", "xtask"])));
    }

    #[test]
    fn fmt_and_browser_jobs_cover_the_echo_guest() {
        let Ok(fmt_steps) = Job::Fmt.steps(&Scope::Workspace) else {
            panic!("fmt steps build");
        };
        assert!(
            fmt_steps
                .iter()
                .any(|step| step.args == ["fmt", "--manifest-path", ECHO_MANIFEST, "--all", "--", "--check"]),
            "fmt job must check the excluded echo guest",
        );

        let Ok(browser_steps) = Job::Browser.steps(&Scope::Workspace) else {
            panic!("browser steps build");
        };
        assert!(
            browser_steps.iter().any(|step| {
                step.args
                    == [
                        "clippy",
                        "--manifest-path",
                        ECHO_MANIFEST,
                        "--all-targets",
                        "--target",
                        "wasm32-unknown-unknown",
                        "--",
                        "-D",
                        "warnings",
                    ]
            }),
            "browser job must lint the excluded echo guest for wasm32",
        );
    }

    #[test]
    fn preflight_steps_stub_bundled_wasm_and_add_browser_only_when_affected() {
        // Catches preflight rebuilding bundled wasm cdylibs during clippy/rustdoc, dropping rustdoc link checks, or
        // running full wasm32 browser checks for native-only Bloomery changes.
        let native_only = preflight_steps(&Scope::Packages(names(&["aethereal-chassis-bloomery", "xtask"])));
        assert_eq!(native_only.len(), 2, "clippy and rustdoc only when browser crates are unaffected");
        assert_eq!(native_only[0].env, [("AETHEREAL_STUB_BUNDLED_WASM", String::from("1"))]);
        assert!(native_only[1].args.starts_with(&[String::from("doc"), String::from("-p")]));
        assert!(
            native_only[1].env.iter().any(|(key, value)| *key == "AETHEREAL_STUB_BUNDLED_WASM" && value == "1"),
            "preflight rustdoc stubs bundled wasm",
        );
        assert!(
            native_only[1].env.iter().any(|(key, value)| *key == "RUSTDOCFLAGS" && value.contains("-D warnings")),
            "preflight rustdoc denies broken or private intra-doc links",
        );

        let browser_hit = preflight_steps(&Scope::Packages(names(&["aethereal-bloomery-reactor", "xtask"])));
        assert!(browser_hit.len() > 2, "browser wasm32 lint steps run when guest-named crates are affected");
    }

    #[test]
    fn path_filter_scopes_changed_paths_and_allows_all_in_workspace_mode() {
        // Catches a changed-file filter either letting unrelated workspace files fail local fmt checks or excluding
        // touched files from AST style gates.
        assert!(PathFilter::All.includes("crates/aethereal-ui/src/lib.rs"));

        let scoped = PathFilter::Only(names(&["xtask/src/args.rs"]));
        assert!(scoped.includes("xtask/src/args.rs"));
        assert!(!scoped.includes("crates/aethereal-ui/src/lib.rs"));
    }
}
