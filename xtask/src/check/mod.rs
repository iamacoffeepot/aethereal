//! What CI runs, one list for CI and a local run: each of CI's jobs calls `cargo xtask check <job>`, and a bare
//! `cargo xtask check` runs every job, in order, stopping at the first that fails.
//!
//! The format job also fails on an attribute line wider than rustfmt's `max_width`, which rustfmt itself leaves as
//! written ([`attribute_width`]), and enforces workspace AST style gates against `xtask/style-baseline.toml`
//! ([`style`]).
//!
//! The test job runs every package's tests, or, given `-p <package>` flags, those packages' alone: a pull request's CI
//! hands it what `cargo xtask affected` selects, and a push to `main` runs it bare.

mod attribute_width;
pub mod style;

use crate::affected::graph::Workspace;
use crate::cargo;
use crate::failure::Failure;
use std::collections::BTreeSet;

/// One of CI's jobs, as the cargo commands it runs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// Format: the code is as rustfmt writes it, and no attribute line is wider than its `max_width`.
    Fmt,
    /// Deny: dependencies checked against advisories, licences, bans, and sources (`deny.toml`).
    Deny,
    /// Clippy and rustdoc: the workspace linted and documented with warnings denied for the machine it is built on.
    Clippy,
    /// Browser host: the workspace linted for wasm32, where a browser's host itself runs (ADR-0001).
    Browser,
    /// Test: the tests, then the doctests, of the packages [`Tests`] names.
    Test,
}

/// Whose tests the test job runs.
pub enum Tests {
    /// Every package's: a bare `check`, and every push to `main`.
    Workspace,
    /// These packages', never none: what `cargo xtask affected` selects for a pull request.
    Packages(BTreeSet<String>),
}

/// One cargo invocation belonging to a [`Job`]: its arguments and any extra environment variables it sets.
#[derive(Debug, PartialEq, Eq)]
struct Step {
    args: Vec<String>,
    env: &'static [(&'static str, &'static str)],
}

/// Static specification for one lint step.
struct LintStep {
    args: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
}

const NO_ENV: &[(&str, &str)] = &[];
const STUB_BUNDLED_WASM: &[(&str, &str)] = &[("AETHEREAL_STUB_BUNDLED_WASM", "1")];
const CLIPPY_DOC_ENV: &[(&str, &str)] = &[("AETHEREAL_STUB_BUNDLED_WASM", "1"), ("RUSTDOCFLAGS", "-D warnings")];
const ECHO_MANIFEST: &str = "crates/aethereal-chassis-headless/guests/echo/Cargo.toml";

/// The crates whose roots a guest asks, built without `host`, and tested in that build too, where their pinned kinds
/// must come to the ids a host's build computes: those whose actors only a build with it runs (`#[actor(run(with =
/// "host"))]`) write their state erased without it, the WASI root, whose state holds nothing of its host's, keeps
/// its one layout, and the build driver's crate, whose journal vocabulary a guest reads without the driver
/// (ADR-0006, ADR-0059, ADR-0071).
const ADDRESSED_WITHOUT_HOST: [&str; 4] =
    ["aethereal-bloomery-acp", "aethereal-bloomery-build", "aethereal-render", "aethereal-wasi"];

/// Capability crate whose guest-addressable actor marker lives behind `mail` so view/reactor bundles can still depend
/// on its bare vocabulary without the actor runtime (ADR-0006, ADR-0065).
const REACTOR_MAIL_PACKAGE: &str = "aethereal-bloomery-reactor";

impl Job {
    /// Every job, in the order a bare `check` runs them: the lints first, as they fail soonest.
    pub const ALL: [Self; 5] = [Self::Fmt, Self::Deny, Self::Clippy, Self::Browser, Self::Test];

    /// The job a command line names.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|job| job.name() == name)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Fmt => "fmt",
            Self::Deny => "deny",
            Self::Clippy => "clippy",
            Self::Browser => "browser",
            Self::Test => "test",
        }
    }

    /// The cargo commands the lint jobs run, in order, each with its arguments and environment.
    const fn lints(self) -> &'static [LintStep] {
        match self {
            Self::Fmt => &[
                LintStep { args: &["fmt", "--all", "--", "--check"], env: NO_ENV },
                // Excluded from the workspace because the headless chassis builds it separately for wasm32.
                LintStep { args: &["fmt", "--manifest-path", ECHO_MANIFEST, "--all", "--", "--check"], env: NO_ENV },
            ],
            Self::Deny => &[LintStep { args: &["deny", "check"], env: NO_ENV }],
            Self::Clippy => &[
                LintStep {
                    args: &["clippy", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings"],
                    env: STUB_BUNDLED_WASM,
                },
                LintStep { args: &["doc", "--workspace", "--no-deps", "--all-features"], env: CLIPPY_DOC_ENV },
            ],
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
                LintStep {
                    args: &[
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
                        "aethereal-wasi",
                        "--no-default-features",
                        "--target",
                        "wasm32-unknown-unknown",
                        "--",
                        "-D",
                        "warnings",
                    ],
                    env: NO_ENV,
                },
                // Reactor mail interface an actor guest addresses without the host runtime (ADR-0006, ADR-0065).
                LintStep {
                    args: &[
                        "clippy",
                        "-p",
                        REACTOR_MAIL_PACKAGE,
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
            Self::Test => &[],
        }
    }

    /// The cargo steps the job runs, in order.
    fn steps(self, tests: &Tests) -> Result<Vec<Step>, Failure> {
        let steps = match (self, tests) {
            (Self::Test, Tests::Workspace) => {
                test_commands(tests, &BTreeSet::new()).into_iter().map(|args| Step { args, env: NO_ENV }).collect()
            }
            (Self::Test, Tests::Packages(_)) => test_commands(tests, &Workspace::load()?.libraries())
                .into_iter()
                .map(|args| Step { args, env: NO_ENV })
                .collect(),
            (Self::Fmt | Self::Deny | Self::Clippy | Self::Browser, _) => self
                .lints()
                .iter()
                .map(|step| Step { args: command(step.args, Vec::new(), &[]), env: step.env })
                .collect(),
        };
        Ok(steps)
    }
}

/// The test job's commands for `tests`, given the members with a library target.
///
/// nextest runs each test in a process of its own, and runs no doctests: the doctests, which hold the `compile_fail`
/// checks of what a declaration refuses, run after it under `cargo test`. nextest reads its profile from
/// `NEXTEST_PROFILE`, which CI sets to `ci`. `cargo test --doc` refuses a `-p` naming a package with no library, so the
/// doctests of a selection run only for its packages with one, and not at all when none has. Last, the libraries of the
/// [`ADDRESSED_WITHOUT_HOST`] crates the selection names are tested again without their default `host`, as a guest
/// builds them.
fn test_commands(tests: &Tests, libraries: &BTreeSet<String>) -> Vec<Vec<String>> {
    let addressed: Vec<String> = ADDRESSED_WITHOUT_HOST.iter().map(|name| (*name).to_owned()).collect();
    let (tested, documented, guests) = match tests {
        Tests::Workspace => {
            (vec![String::from("--workspace")], vec![String::from("--workspace")], package_args(addressed.iter()))
        }
        Tests::Packages(packages) => (
            package_args(packages.iter()),
            package_args(packages.intersection(libraries)),
            package_args(addressed.iter().filter(|name| packages.contains(*name))),
        ),
    };

    let mut commands = vec![command(&["nextest", "run"], tested, &["--all-features"])];
    if !documented.is_empty() {
        commands.push(command(&["test"], documented, &["--all-features", "--doc"]));
    }
    if !guests.is_empty() {
        commands.push(command(&["nextest", "run"], guests, &["--no-default-features", "--lib"]));
    }
    let test_reactor_mail = match tests {
        Tests::Workspace => true,
        Tests::Packages(packages) => packages.contains(REACTOR_MAIL_PACKAGE),
    };
    if test_reactor_mail {
        commands.push(command(
            &["nextest", "run"],
            vec![String::from("-p"), String::from(REACTOR_MAIL_PACKAGE)],
            &["--no-default-features", "--features", "mail", "--lib"],
        ));
    }

    commands
}

/// `-p <package>` for each of `packages`.
fn package_args<'name>(packages: impl Iterator<Item = &'name String>) -> Vec<String> {
    packages.flat_map(|name| [String::from("-p"), name.clone()]).collect()
}

/// One command's arguments: `head`, the packages it runs for, and `tail`.
fn command(head: &[&str], packages: Vec<String>, tail: &[&str]) -> Vec<String> {
    head.iter().map(|arg| (*arg).to_owned()).chain(packages).chain(tail.iter().map(|arg| (*arg).to_owned())).collect()
}

/// Runs each job's commands, in order, stopping at the first that fails.
pub fn run(jobs: &[Job], tests: &Tests) -> Result<(), Failure> {
    for job in jobs {
        let name = job.name();
        eprintln!("running check={name}");
        for step in job.steps(tests)? {
            let mut invocation = cargo::command();
            invocation.args(step.args).envs(step.env.iter().copied());
            cargo::run(&mut invocation, &format!("check={name}"))?;
        }
        if *job == Job::Fmt {
            attribute_width::check(cargo::root())?;
            style::check(cargo::root())?;
        }
        eprintln!("passed check={name}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CLIPPY_DOC_ENV, ECHO_MANIFEST, Job, Tests, test_commands};
    use std::collections::BTreeSet;

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_selection_s_doctests_name_only_its_packages_with_a_library() {
        // Catches `cargo test --doc -p xtask`, which cargo refuses as xtask has no library: a pull request that
        // changed xtask's own commands alone would fail its test job before a test ran.
        let libraries = names(&["aethereal-data", "aethereal-ui"]);

        let mixed = test_commands(&Tests::Packages(names(&["aethereal-ui", "xtask"])), &libraries);
        assert_eq!(mixed.len(), 2, "the tests, then the doctests");
        assert!(mixed[0].windows(2).any(|pair| pair == ["-p", "xtask"]), "xtask's tests run");
        assert!(!mixed[1].iter().any(|arg| arg == "xtask"), "xtask is never named for doctests");
        assert!(mixed[1].windows(2).any(|pair| pair == ["-p", "aethereal-ui"]), "the library's doctests run");

        let bin_only = test_commands(&Tests::Packages(names(&["xtask"])), &libraries);
        assert_eq!(bin_only.len(), 1, "no doctest command at all when no package selected has a library");
    }

    #[test]
    fn a_crate_a_guest_addresses_is_tested_as_a_guest_builds_it() {
        // Catches a selection that tests the renderer only with `host`: its erased state, and the kind a guest
        // computes from it, would never be built by a test, and a layout that drifted from the host's would pass.
        let libraries = names(&["aethereal-render", "aethereal-ui"]);

        let selected = test_commands(&Tests::Packages(names(&["aethereal-render", "aethereal-ui"])), &libraries);
        let Some(guest) = selected.last() else {
            panic!("the selection's commands");
        };
        assert_eq!(guest, &["nextest", "run", "-p", "aethereal-render", "--no-default-features", "--lib"]);

        let unselected = test_commands(&Tests::Packages(names(&["aethereal-ui"])), &libraries);
        assert!(unselected.iter().all(|args| !args.iter().any(|arg| arg == "--no-default-features")));

        let reactor = test_commands(
            &Tests::Packages(names(&["aethereal-bloomery-reactor"])),
            &names(&["aethereal-bloomery-reactor"]),
        );
        let Some(reactor_mail) = reactor.last() else {
            panic!("the reactor selection's commands");
        };
        assert_eq!(
            reactor_mail,
            &[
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
    fn clippy_job_enforces_rustdoc_lints_with_warnings_denied() {
        let Ok(steps) = Job::Clippy.steps(&Tests::Workspace) else {
            panic!("clippy steps build");
        };
        let doc = steps.iter().find(|step| step.args.first().map(String::as_str) == Some("doc"));
        let Some(doc) = doc else {
            panic!("clippy job must include a cargo doc step");
        };
        assert_eq!(doc.args, ["doc", "--workspace", "--no-deps", "--all-features"]);
        assert_eq!(doc.env, CLIPPY_DOC_ENV);
    }

    #[test]
    fn fmt_and_browser_jobs_cover_the_echo_guest() {
        let Ok(fmt_steps) = Job::Fmt.steps(&Tests::Workspace) else {
            panic!("fmt steps build");
        };
        assert!(
            fmt_steps
                .iter()
                .any(|step| step.args == ["fmt", "--manifest-path", ECHO_MANIFEST, "--all", "--", "--check"]),
            "fmt job must check the excluded echo guest",
        );

        let Ok(browser_steps) = Job::Browser.steps(&Tests::Workspace) else {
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
    fn deny_job_runs_cargo_deny_check() {
        let Ok(steps) = Job::Deny.steps(&Tests::Workspace) else {
            panic!("deny steps build");
        };
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].args, ["deny", "check"]);
    }
}
