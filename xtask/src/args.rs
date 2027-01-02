//! The command line, read into the command it asks for.

use crate::affected;
use crate::check::{BaseScope, Job, Scope};
use crate::failure::Failure;
use crate::release;
use crate::sabi_base;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The port `--serve` listens on when no `--port` names one.
const DEFAULT_PORT: u16 = 8000;

const USAGE: &str = "usage: cargo xtask example <example> [--serve [--port <port>]]
       cargo xtask check [fmt | deny | clippy | pedantic | browser | test | hygiene | preflight]... [-p <package>]... [--base <ref>]
       cargo xtask affected [--base <ref>] [--github-output] [--run]
       cargo xtask secrets <command> [<argument>...]
       cargo xtask pack-release [--output <path>] [--check]
       cargo xtask pack-sabi-base --sabi-repo <dir> --programs <file> --store <dir> --out <file>
           [--work <dir>] [--pipe <sabi-pipe>] [--raw]
       cargo xtask pack-sabi-base --from-graph <build-graph.json> --pipe-log <file> --store <dir> --out <file>
           [--programs <file>] [--raw]
       cargo xtask style-breath [<path-prefix>]
       cargo xtask style-baseline";

/// What the command line asks for.
pub enum Command {
    /// One browser example's page built, and served when asked.
    Example { name: String, serving: Serving },
    /// The checks named, in CI's order, every core check when none is named; which packages clippy/test/preflight run
    /// for; and the optional git base scoping `fmt` or `preflight` style checks.
    Check { jobs: Vec<Job>, scope: Scope, base: BaseScope },
    /// The packages a change selects the tests of, printed, and written or run when asked.
    Affected(affected::Request),
    /// The host's secrets tool, run with these arguments as given (ADR-0067).
    Secrets(Vec<String>),
    /// Packs the workspace source tree as a deterministic genesis `TreeArchive`.
    PackRelease(release::Request),
    /// Packs the libraries Bloomery's guests are built against as a `WRB1` bundle of Sabi's (ADR-0071).
    PackSabiBase(sabi_base::Request),
    /// Reports candidate missing subject-lifecycle paragraph breaths under an optional path prefix.
    StyleBreath { prefix: Option<String> },
    /// Refreshes `xtask/style-baseline.toml` with current workspace AST style counts.
    StyleBaseline,
}

/// Whether a built example's page is served, and on which port of localhost.
#[derive(Clone, Copy)]
pub enum Serving {
    Not,
    At(u16),
}

/// Reads the command line, the program's own name left off.
pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Command, Failure> {
    let command = args.next();
    match command.as_deref() {
        Some("example") => example(args),
        Some("check") => check(args),
        Some("affected") => affected(args),
        Some("secrets") => Ok(Command::Secrets(args.collect())),
        Some("pack-release") => pack_release(args),
        Some("pack-sabi-base") => pack_sabi_base(args),
        Some("style-breath") => Ok(Command::StyleBreath { prefix: args.next() }),
        Some("style-baseline") => Ok(Command::StyleBaseline),
        _ => Err(Failure::usage(USAGE)),
    }
}

fn example(mut args: impl Iterator<Item = String>) -> Result<Command, Failure> {
    let mut names = Vec::new();
    let mut serve = false;
    // The port `--port` named, where it named one.
    let mut port = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--serve" => serve = true,
            "--port" => {
                port = Some(args.next().and_then(|port| port.parse().ok()).ok_or_else(|| Failure::usage(USAGE))?);
            }
            flag if flag.starts_with('-') => return Err(Failure::usage(USAGE)),
            _ => names.push(arg),
        }
    }

    let [name] = <[String; 1]>::try_from(names).map_err(|_| Failure::usage(USAGE))?;
    let serving = match (serve, port) {
        (true, port) => Serving::At(port.unwrap_or(DEFAULT_PORT)),
        (false, None) => Serving::Not,
        (false, Some(_)) => return Err(Failure::usage(USAGE)),
    };
    Ok(Command::Example { name, serving })
}

fn check(mut args: impl Iterator<Item = String>) -> Result<Command, Failure> {
    let mut named = Vec::new();
    let mut packages = BTreeSet::new();
    let mut base = BaseScope::All;
    while let Some(arg) = args.next() {
        if arg == "-p" {
            packages.insert(args.next().ok_or_else(|| Failure::usage(USAGE))?);
        } else if arg == "--base" {
            let reference = args.next().ok_or_else(|| Failure::usage(USAGE))?;
            base = BaseScope::Since(affected::Base::Named(reference));
        } else {
            named.push(Job::named(&arg).ok_or_else(|| Failure::usage(USAGE))?);
        }
    }

    let jobs: Vec<Job> = if named.is_empty() {
        Job::ALL.to_vec()
    } else {
        Job::ALL_NAMED.into_iter().filter(|job| named.contains(job)).collect()
    };
    let scope = if packages.is_empty() {
        Scope::Workspace
    } else {
        Scope::Packages(packages)
    };
    // `-p` narrows `clippy`, `test`, and `preflight`; combining it with `hygiene` or jobs that ignore it is an error.
    let narrowed = matches!(scope, Scope::Packages(_));
    let has_narrowable = jobs.contains(&Job::Test) || jobs.contains(&Job::Clippy) || jobs.contains(&Job::Preflight);
    let has_hygiene = jobs.contains(&Job::Hygiene);
    let bad_scope = narrowed && (!has_narrowable || has_hygiene);
    if bad_scope {
        return Err(Failure::usage(format_args!(
            "refused -p: it narrows clippy, test, and preflight checks, and cannot be combined with hygiene\n{USAGE}"
        )));
    }

    // `--base` scopes changed-file checks for `fmt` and `preflight`; combining it with `hygiene` or unrelated jobs is
    // refused so it is never silently ignored.
    let has_base = matches!(base, BaseScope::Since(_));
    let has_base_job = jobs.contains(&Job::Fmt) || jobs.contains(&Job::Preflight);
    let bad_base = has_base && (!has_base_job || has_hygiene);
    if bad_base {
        return Err(Failure::usage(format_args!(
            "refused --base: it scopes fmt and preflight checks, and cannot be combined with hygiene\n{USAGE}"
        )));
    }

    Ok(Command::Check { jobs, scope, base })
}

fn affected(mut args: impl Iterator<Item = String>) -> Result<Command, Failure> {
    let mut base = affected::Base::MergeBase;
    let mut github_output = false;
    let mut run = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--base" => base = affected::Base::Named(args.next().ok_or_else(|| Failure::usage(USAGE))?),
            "--github-output" => github_output = true,
            "--run" => run = true,
            _ => return Err(Failure::usage(USAGE)),
        }
    }
    Ok(Command::Affected(affected::Request { base, github_output, run }))
}

fn pack_release(mut args: impl Iterator<Item = String>) -> Result<Command, Failure> {
    let mut output = None;
    let mut check = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--output" => {
                let path = args.next().ok_or_else(|| Failure::usage(USAGE))?;
                output = Some(PathBuf::from(path));
            }
            "--check" => check = true,
            _ => return Err(Failure::usage(USAGE)),
        }
    }

    Ok(Command::PackRelease(release::Request { output, check }))
}

fn pack_sabi_base(mut args: impl Iterator<Item = String>) -> Result<Command, Failure> {
    // Each path flag as named, where it was: which of them must be named depends on where the libraries come from.
    let mut paths: BTreeMap<&'static str, PathBuf> = BTreeMap::new();
    let mut raw = false;
    while let Some(flag) = args.next() {
        let named = ["--sabi-repo", "--programs", "--store", "--out", "--work", "--pipe", "--from-graph", "--pipe-log"]
            .into_iter()
            .find(|name| *name == flag);
        match named {
            Some(name) => {
                let path = args.next().ok_or_else(|| Failure::usage(USAGE))?;
                paths.insert(name, PathBuf::from(path));
            }
            None if flag == "--raw" => raw = true,
            None => return Err(Failure::usage(USAGE)),
        }
    }

    let mut take = |name: &str| paths.remove(name);
    let required = |name: &str, path: Option<PathBuf>| {
        path.ok_or_else(|| Failure::usage(format_args!("refused: pack-sabi-base needs {name}\n{USAGE}")))
    };
    let out = required("--out", take("--out"))?;
    let store = required("--store", take("--store"))?;
    let programs = take("--programs");
    let source = if let Some(graph) = take("--from-graph") {
        let pipe_log = required("--pipe-log", take("--pipe-log"))?;
        sabi_base::Source::Built { graph, pipe_log, store, programs }
    } else {
        let sabi_repo = required("--sabi-repo", take("--sabi-repo"))?;
        let programs = required("--programs", programs)?;
        sabi_base::Source::Build { sabi_repo, programs, store, work: take("--work"), pipe: take("--pipe") }
    };
    // A flag of the other source is a mistake, not a no-op.
    if let Some(name) = paths.keys().next() {
        return Err(Failure::usage(format_args!(
            "refused {name}: it names nothing where the libraries come from\n{USAGE}"
        )));
    }

    Ok(Command::PackSabiBase(sabi_base::Request { source, out, raw }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command `args` ask for, which must parse.
    fn parsed(args: &[&str]) -> Command {
        match parse(args.iter().map(|arg| (*arg).to_owned())) {
            Ok(command) => command,
            Err(failure) => panic!("{args:?} parses: {}", failure.message()),
        }
    }

    #[test]
    fn secrets_hands_every_argument_after_it_on_as_given() {
        // Catches `secrets` reading its arguments as this tool's own, refusing a flag it does not know or eating one
        // such as `--help`, or reordering or dropping them on their way to the secrets tool.
        let cases: [&[&str]; 3] = [
            &["--help"],
            &["set", "--vault", "vault.bin", "--kek", "master.key", "app/token", "--scope", "https:a", "--raw"],
            &[],
        ];
        for forwarded in cases {
            let args = [&["secrets"], forwarded].concat();
            let Command::Secrets(handed) = parsed(&args) else {
                panic!("{args:?} asks for the secrets tool");
            };
            assert_eq!(handed, forwarded, "{args:?}");
        }
    }

    #[test]
    fn pack_release_parses_flags() {
        let Command::PackRelease(req) = parsed(&["pack-release"]) else {
            panic!("pack-release parses");
        };
        assert_eq!(req.output, None);
        assert!(!req.check);

        let Command::PackRelease(req) = parsed(&["pack-release", "--output", "out/source.pack", "--check"]) else {
            panic!("pack-release with flags parses");
        };
        assert_eq!(req.output, Some(PathBuf::from("out/source.pack")));
        assert!(req.check);

        assert!(parse(["pack-release", "--output"].into_iter().map(str::to_owned)).is_err());
        assert!(parse(["pack-release", "--unknown"].into_iter().map(str::to_owned)).is_err());
    }

    #[test]
    fn pack_sabi_base_reads_where_its_libraries_come_from_and_refuses_a_flag_of_the_other_source() {
        // Catches a built graph's flags read as a build's, a required path left to fail later as a missing file, a
        // flag of the other source silently ignored, and `--raw` lost.
        let Command::PackSabiBase(request) = parsed(&[
            "pack-sabi-base",
            "--sabi-repo",
            "sabi",
            "--programs",
            "programs",
            "--store",
            "store",
            "--out",
            "base.bundle.gz",
        ]) else {
            panic!("pack-sabi-base parses");
        };
        let from_checkout = sabi_base::Source::Build {
            sabi_repo: PathBuf::from("sabi"),
            programs: PathBuf::from("programs"),
            store: PathBuf::from("store"),
            work: None,
            pipe: None,
        };
        assert_eq!(
            request,
            sabi_base::Request { source: from_checkout, out: PathBuf::from("base.bundle.gz"), raw: false }
        );
        assert!(request.gzipped());

        let Command::PackSabiBase(request) = parsed(&[
            "pack-sabi-base",
            "--from-graph",
            "base-graph.json",
            "--pipe-log",
            "pipe.log",
            "--store",
            "store",
            "--out",
            "base.bundle.gz",
            "--raw",
        ]) else {
            panic!("pack-sabi-base from a graph parses");
        };
        let from_graph = sabi_base::Source::Built {
            graph: PathBuf::from("base-graph.json"),
            pipe_log: PathBuf::from("pipe.log"),
            store: PathBuf::from("store"),
            programs: None,
        };
        assert_eq!(request.source, from_graph);
        assert!(!request.gzipped(), "--raw writes it raw");

        let refused: [&[&str]; 4] = [
            &["pack-sabi-base", "--sabi-repo", "sabi", "--store", "store", "--out", "base.bundle"],
            &["pack-sabi-base", "--from-graph", "graph.json", "--store", "store", "--out", "base.bundle"],
            &["pack-sabi-base", "--from-graph", "g", "--pipe-log", "l", "--store", "s", "--out", "o", "--pipe", "p"],
            &["pack-sabi-base", "--out"],
        ];
        for args in refused {
            assert!(parse(args.iter().map(|arg| (*arg).to_owned())).is_err(), "{args:?} is refused");
        }
    }

    #[test]
    fn check_parses_scoped_clippy_pedantic_hygiene_and_preflight_and_refuses_invalid_flags() {
        // Catches `-p` or `--base` rejected on jobs that support them or silently accepted on jobs that ignore them.
        let clippy_cmd = parsed(&["check", "clippy", "-p", "xtask", "-p", "aethereal-ui"]);
        let Command::Check { jobs, scope, base } = clippy_cmd else {
            panic!("check clippy -p parses");
        };
        assert_eq!(jobs, [Job::Clippy]);
        assert_eq!(scope, Scope::Packages(BTreeSet::from([String::from("aethereal-ui"), String::from("xtask")])));
        assert_eq!(base, BaseScope::All);

        let Command::Check { jobs, scope, base } = parsed(&["check", "pedantic"]) else {
            panic!("check pedantic parses");
        };
        assert_eq!(jobs, [Job::Pedantic]);
        assert_eq!(scope, Scope::Workspace);
        assert_eq!(base, BaseScope::All);

        let Command::Check { jobs, scope, base } = parsed(&["check", "hygiene"]) else {
            panic!("check hygiene parses");
        };
        assert_eq!(jobs, [Job::Hygiene]);
        assert_eq!(scope, Scope::Workspace);
        assert_eq!(base, BaseScope::All);

        let Command::Check { jobs, scope, base } = parsed(&["check", "fmt", "--base", "origin/main"]) else {
            panic!("check fmt --base parses");
        };
        assert_eq!(jobs, [Job::Fmt]);
        assert_eq!(scope, Scope::Workspace);
        assert_eq!(base, BaseScope::Since(affected::Base::Named(String::from("origin/main"))));

        let preflight_cmd = parsed(&["check", "preflight", "-p", "xtask", "--base", "origin/main"]);
        let Command::Check { jobs, scope, base } = preflight_cmd else {
            panic!("check preflight -p --base parses");
        };
        assert_eq!(jobs, [Job::Preflight]);
        assert_eq!(scope, Scope::Packages(BTreeSet::from([String::from("xtask")])));
        assert_eq!(base, BaseScope::Since(affected::Base::Named(String::from("origin/main"))));

        assert!(parse(["check", "fmt", "-p", "xtask"].into_iter().map(str::to_owned)).is_err());
        assert!(parse(["check", "hygiene", "-p", "xtask"].into_iter().map(str::to_owned)).is_err());
        assert!(parse(["check", "clippy", "--base", "origin/main"].into_iter().map(str::to_owned)).is_err());
        assert!(parse(["check", "hygiene", "--base", "origin/main"].into_iter().map(str::to_owned)).is_err());
    }
}
