//! CLI subcommands for `.bloom` project bundles: `bloomery pack`, `bloomery pack-samples`, `bloomery inspect`,
//! `bloomery unpack`, and `bloomery open <file.bloom>` (or `bloomery <file.bloom>` for OS file associations).

#![allow(
    clippy::disallowed_methods,
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "CLI subcommands read/write user-named bundle files and print formatted reports outside the actor runtime"
)]

use super::jobs::{builtin_screen_manifest, builtin_screen_wasm, default_samples_dir};
use aethereal_bloomery_bundle::fs::{pack_directory, read_bloom_file, unpack_to_directory, write_bloom_file};
use aethereal_bloomery_bundle::{BloomBundle, BloomInspection, BundleMode, CapabilityTier, inspect_bloom};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// Outcome of routing `bloomery`'s process command-line arguments.
#[derive(Debug, PartialEq, Eq)]
pub enum CliAction {
    /// A standalone `.bloom` subcommand ran and printed its output; exit with code 0.
    Handled(String),
    /// Launch the full Bloomery desktop window with an optional `.bloom` bundle to open on boot plus filtered args.
    Launch { open_bloom: Option<String>, remaining_args: Vec<String> },
}

/// Inspects raw `argv` (excluding `argv[0]`) and either executes a standalone `.bloom` subcommand (`pack`, `inspect`,
/// `unpack`) or prepares [`CliAction::Launch`] (supporting `bloomery open <file.bloom>` and `bloomery <file.bloom>`).
///
/// # Errors
///
/// Returns a human-readable error message when arguments are malformed or bundle I/O/validation fails.
pub fn dispatch(args: &[String]) -> Result<CliAction, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(CliAction::Launch { open_bloom: None, remaining_args: Vec::new() });
    };

    match first {
        "pack" => run_pack(&args[1..]).map(CliAction::Handled),
        "pack-samples" => run_pack_samples(&args[1..]).map(CliAction::Handled),
        "inspect" => run_inspect(&args[1..]).map(CliAction::Handled),
        "unpack" => run_unpack(&args[1..]).map(CliAction::Handled),
        "open" => {
            let Some(path) = args.get(1) else {
                return Err(String::from("usage: bloomery open <file.bloom> [options...]"));
            };
            Ok(CliAction::Launch { open_bloom: Some(path.clone()), remaining_args: args[2..].to_vec() })
        }
        other if is_bloom_path(other) => {
            Ok(CliAction::Launch { open_bloom: Some(String::from(other)), remaining_args: args[1..].to_vec() })
        }
        _ => Ok(CliAction::Launch { open_bloom: None, remaining_args: args.to_vec() }),
    }
}

/// Whether `arg` looks like a `.bloom` file path rather than a flag.
fn is_bloom_path(arg: &str) -> bool {
    !arg.starts_with('-') && Path::new(arg).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bloom"))
}

/// Executes `bloomery pack <dir> [--wasm <path> | --builtin <name>] [--mode hybrid|play-only|source-only] [-o <out>]`.
fn run_pack(args: &[String]) -> Result<String, String> {
    let mut project_dir: Option<PathBuf> = None;
    let mut wasm_path: Option<PathBuf> = None;
    let mut builtin: Option<String> = None;
    let mut mode_override: Option<BundleMode> = None;
    let mut output: Option<PathBuf> = None;

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--wasm" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| String::from("--wasm requires a file path"))?;
                wasm_path = Some(PathBuf::from(value));
            }
            "--builtin" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| String::from("--builtin requires a screen name"))?;
                builtin = Some(value.clone());
            }
            "--mode" => {
                index += 1;
                let value =
                    args.get(index).ok_or_else(|| String::from("--mode requires hybrid|play-only|source-only"))?;
                let parsed = BundleMode::parse(value).map_err(|why| format!("{why}"))?;
                mode_override = Some(parsed);
            }
            "-o" | "--output" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| String::from("-o/--output requires a file path"))?;
                output = Some(PathBuf::from(value));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for `bloomery pack`"));
            }
            positional => {
                if project_dir.is_some() {
                    return Err(format!("unexpected extra argument '{positional}' for `bloomery pack`"));
                }
                project_dir = Some(PathBuf::from(positional));
            }
        }
        index += 1;
    }

    let project_dir = project_dir.ok_or_else(|| {
        String::from(
            "usage: bloomery pack <project-dir> [--wasm <path> | --builtin <name>] [--mode hybrid|play-only|source-only] [-o <out.bloom>]",
        )
    })?;
    let wasm = if let Some(path) = wasm_path {
        Some(fs::read(&path).map_err(|why| format!("failed to read wasm '{}': {why}", path.display()))?)
    } else if let Some(name) = builtin {
        let bytes = builtin_screen_wasm(&name).ok_or_else(|| {
            format!("built-in screen '{name}' is unknown or Bloomery was built without the 'bundled' feature")
        })?;
        Some(bytes.to_vec())
    } else {
        None
    };

    let bundle = pack_directory(&project_dir, wasm, mode_override).map_err(|why| format!("{why}"))?;
    let report = inspect_bloom(&bundle).map_err(|why| format!("bundle validation failed: {why}"))?;
    let destination = output.unwrap_or_else(|| PathBuf::from(format!("{}.bloom", bundle.manifest.id)));
    let written = write_bloom_file(&bundle, &destination).map_err(|why| format!("{why}"))?;

    Ok(format!(
        "Packed '{}' ({}) -> {} ({written} bytes, mode={}, wasm={} bytes, source={} files)",
        report.manifest.title,
        report.manifest.id,
        destination.display(),
        report.manifest.mode,
        report.wasm_bytes,
        report.source_file_count,
    ))
}

/// Built-in standalone sample projects packaged by `bloomery pack-samples`.
/// Each entry names its `id`, manifest path relative to the workspace root, and manifest path relative to this crate.
const SAMPLE_PROJECTS: &[(&str, &str, &str)] = &[
    ("pong", "crates/aethereal-chassis-bloomery/guests/pong/bloom.toml", "guests/pong/bloom.toml"),
    ("sandbox", "crates/aethereal-chassis-bloomery/guests/sandbox/bloom.toml", "guests/sandbox/bloom.toml"),
];

/// Resolves a sample project directory containing `bloom.toml` when running inside a workspace checkout.
fn locate_sample_project_dir(workspace_manifest: &str, crate_manifest: &str) -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(workspace_manifest),
        PathBuf::from(crate_manifest),
        Path::new(env!("CARGO_MANIFEST_DIR")).join(crate_manifest),
    ];
    candidates
        .into_iter()
        .find(|manifest| manifest.is_file())
        .and_then(|manifest| manifest.parent().map(Path::to_path_buf))
}

/// Executes `bloomery pack-samples [output-dir]` (or `bloomery pack-samples -o <output-dir>`).
fn run_pack_samples(args: &[String]) -> Result<String, String> {
    let mut output_dir: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-o" | "--output" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| String::from("-o/--output requires a directory path"))?;
                output_dir = Some(PathBuf::from(value));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for `bloomery pack-samples`"));
            }
            positional => {
                if output_dir.is_some() {
                    return Err(format!("unexpected extra argument '{positional}' for `bloomery pack-samples`"));
                }
                output_dir = Some(PathBuf::from(positional));
            }
        }
        index += 1;
    }

    let destination_dir = output_dir.unwrap_or_else(default_samples_dir);
    fs::create_dir_all(&destination_dir)
        .map_err(|why| format!("could not create sample directory '{}': {why}", destination_dir.display()))?;

    let mut summary = String::new();
    for (id, workspace_manifest, crate_manifest) in SAMPLE_PROJECTS {
        let wasm = builtin_screen_wasm(id)
            .ok_or_else(|| format!("sample '{id}' requires Bloomery compiled with the 'bundled' feature"))?;
        let bundle = if let Some(project_dir) = locate_sample_project_dir(workspace_manifest, crate_manifest) {
            pack_directory(&project_dir, Some(wasm.to_vec()), Some(BundleMode::Hybrid))
                .map_err(|why| format!("failed to pack sample '{id}' from '{}': {why}", project_dir.display()))?
        } else {
            let manifest =
                builtin_screen_manifest(id).ok_or_else(|| format!("missing built-in manifest for sample '{id}'"))?;
            BloomBundle::play_only(manifest, wasm.to_vec())
        };
        let report = inspect_bloom(&bundle).map_err(|why| format!("sample '{id}' validation failed: {why}"))?;
        let destination = destination_dir.join(format!("{id}.bloom"));
        let written = write_bloom_file(&bundle, &destination).map_err(|why| format!("{why}"))?;
        let _ = writeln!(
            summary,
            "Packed '{}' ({}) -> {} ({written} bytes, mode={}, wasm={} bytes, source={} files)",
            report.manifest.title,
            report.manifest.id,
            destination.display(),
            report.manifest.mode,
            report.wasm_bytes,
            report.source_file_count,
        );
    }
    let _ = write!(
        summary,
        "Open any sample on demand with `bloomery open <file.bloom>` or `+ New Project -> Import .bloom...`."
    );
    Ok(summary)
}

/// Executes `bloomery inspect <file.bloom>`.
fn run_inspect(args: &[String]) -> Result<String, String> {
    let [path] = args else {
        return Err(String::from("usage: bloomery inspect <file.bloom>"));
    };
    let bundle = read_bloom_file(Path::new(path)).map_err(|why| format!("{why}"))?;
    let report = inspect_bloom(&bundle).map_err(|why| format!("{why}"))?;

    Ok(format_inspection(&report))
}

/// Executes `bloomery unpack <file.bloom> <dest-dir>`.
fn run_unpack(args: &[String]) -> Result<String, String> {
    let [path, dest] = args else {
        return Err(String::from("usage: bloomery unpack <file.bloom> <dest-dir>"));
    };
    let bundle = read_bloom_file(Path::new(path)).map_err(|why| format!("{why}"))?;
    unpack_to_directory(&bundle, Path::new(dest)).map_err(|why| format!("{why}"))?;

    Ok(format!("Unpacked '{}' ({}) -> {dest}", bundle.manifest.title, bundle.manifest.id))
}

/// Renders a human-readable capability audit report for `bloomery inspect`.
#[must_use]
pub fn format_inspection(report: &BloomInspection) -> String {
    let m = &report.manifest;
    let mut out = String::new();
    let _ = writeln!(out, "{} ({}) v{}", m.title, m.id, m.version);
    if !m.author.is_empty() {
        let _ = writeln!(out, "  Author:       {}", m.author);
    }
    if !m.description.is_empty() {
        let _ = writeln!(out, "  Description:  {}", m.description);
    }
    let _ = writeln!(out, "  Mode:         {}", m.mode);
    let _ = writeln!(
        out,
        "  Entry:        pin='{}' kind='{}' layer={}",
        m.entry.pin_name, m.entry.actor_kind, m.entry.layer
    );
    let _ = writeln!(out, "  WASM payload: {} bytes", report.wasm_bytes);
    let _ = writeln!(out, "  Source tree:  {} files ({} bytes)", report.source_file_count, report.source_bytes);
    if !report.declared_actors.is_empty() {
        out.push_str("  Declared actors:\n");
        for actor in &report.declared_actors {
            let _ = writeln!(
                out,
                "    - {} ({} deps, {} handlers)",
                actor.name, actor.dependency_count, actor.handler_count
            );
        }
    }
    if !report.capabilities.is_empty() {
        out.push_str("  Capabilities (verified from aethereal.declared):\n");
        for cap in &report.capabilities {
            let tag = match cap.tier {
                CapabilityTier::Elevated => "ELEVATED",
                CapabilityTier::Standard => "standard",
            };
            let _ = writeln!(out, "    - [{tag}] {} — {}", cap.root_kind, cap.label);
        }
    }

    out
}
