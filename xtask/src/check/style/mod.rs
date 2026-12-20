//! Workspace AST style gates (wired into `cargo xtask check fmt`) and the experimental subject-lifecycle breathing
//! report (`cargo xtask style-breath [<path>]`).

mod breath;
mod rules;

use crate::failure::Failure;
use rules::{Rule, Violation};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};
use toml::Value;
use toml::map::Map;

/// Directories scanned relative to the workspace root.
const SCANNED: [&str; 2] = ["crates", "xtask"];

/// Path to the shrinking legacy style ratchet table, relative to the workspace root.
const BASELINE_PATH: &str = "xtask/style-baseline.toml";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Counts {
    glued: usize,
    visibility: usize,
    guards: usize,
    actor_options: usize,
}

impl Counts {
    fn from_violations(violations: &[Violation]) -> Self {
        let mut counts = Self::default();
        for violation in violations {
            match violation.rule {
                Rule::GluedItem => counts.glued += 1,
                Rule::RestrictedVisibility => counts.visibility += 1,
                Rule::ComplexGuard => counts.guards += 1,
                Rule::OptionActorState => counts.actor_options += 1,
            }
        }
        counts
    }

    fn count_for(self, rule: Rule) -> usize {
        match rule {
            Rule::GluedItem => self.glued,
            Rule::RestrictedVisibility => self.visibility,
            Rule::ComplexGuard => self.guards,
            Rule::OptionActorState => self.actor_options,
        }
    }

    fn is_zero(self) -> bool {
        self.glued == 0 && self.visibility == 0 && self.guards == 0 && self.actor_options == 0
    }
}

/// Checks every `.rs` file under `crates/` and `xtask/` against the AST style gates and shrinking baseline ratchet.
pub fn check(root: &Path) -> Result<(), Failure> {
    let baseline = load_baseline(&root.join(BASELINE_PATH))?;
    let mut failures = Vec::new();

    for path in scanned_rust_files(root) {
        let relative = relative_posix(root, &path);
        let text = fs::read_to_string(&path)?;
        let Ok(parsed) = syn::parse_file(&text) else {
            continue;
        };

        let violations = rules::scan_file(&parsed);
        let actual = Counts::from_violations(&violations);
        let allowed = baseline.get(&relative).copied().unwrap_or_default();

        for rule in [Rule::GluedItem, Rule::RestrictedVisibility, Rule::ComplexGuard, Rule::OptionActorState] {
            let found = actual.count_for(rule);
            let limit = allowed.count_for(rule);
            if found <= limit {
                continue;
            }

            let rule_name = rule.name();
            failures.push(format!("{relative}: {rule_name} count={found} exceeds baseline={limit}"));
            for violation in violations.iter().filter(|v| v.rule == rule) {
                failures.push(format!("  {relative}:{}: [{}] {}", violation.line, rule_name, violation.detail));
            }
        }
    }

    if failures.is_empty() {
        return Ok(());
    }

    Err(Failure::new(failures.join("\n")))
}

/// Prints a subject-lifecycle breathing report for all scanned `.rs` files (or those starting with `filter`).
pub fn report_breath(root: &Path, filter: Option<&str>) -> Result<(), Failure> {
    let mut total_hints = 0usize;
    let mut total_files = 0usize;

    for path in scanned_rust_files(root) {
        let relative = relative_posix(root, &path);
        if let Some(prefix) = filter {
            if !relative.starts_with(prefix) {
                continue;
            }
        }

        let text = fs::read_to_string(&path)?;
        let Ok(parsed) = syn::parse_file(&text) else {
            continue;
        };

        let hints = breath::scan_file(&parsed, &text);
        if hints.is_empty() {
            continue;
        }

        total_files += 1;
        total_hints += hints.len();
        for hint in hints {
            let names = hint.finished_subjects.join(", ");
            println!("{relative}:{}: missing breath after `{names}`", hint.line);
        }
    }

    eprintln!("style-breath files={total_files} hints={total_hints}");
    Ok(())
}

/// Writes the current workspace violation counts to `xtask/style-baseline.toml`.
pub fn write_baseline(root: &Path) -> Result<(), Failure> {
    let mut table: BTreeMap<String, Counts> = BTreeMap::new();

    for path in scanned_rust_files(root) {
        let relative = relative_posix(root, &path);
        let text = fs::read_to_string(&path)?;
        let Ok(parsed) = syn::parse_file(&text) else {
            continue;
        };

        let counts = Counts::from_violations(&rules::scan_file(&parsed));
        if !counts.is_zero() {
            table.insert(relative, counts);
        }
    }

    let mut out = String::from(
        "# Shrinking legacy baseline for `cargo xtask check fmt` AST style gates.\n\
         # Files not listed here must have 0 violations; listed files may only decrease.\n\n",
    );
    for (path, counts) in &table {
        let _ = writeln!(
            out,
            "[\"{path}\"]\nglued = {}\nvisibility = {}\nguards = {}\nactor_options = {}\n",
            counts.glued, counts.visibility, counts.guards, counts.actor_options
        );
    }

    let target = root.join(BASELINE_PATH);
    fs::write(&target, out)?;
    eprintln!("wrote {} with {} legacy entries", target.display(), table.len());
    Ok(())
}

fn load_baseline(path: &Path) -> Result<BTreeMap<String, Counts>, Failure> {
    let text = fs::read_to_string(path)?;
    let value: Value = toml::from_str(&text).map_err(|err| Failure::new(format!("style baseline: {err}")))?;
    let Some(root_table) = value.as_table() else {
        return Ok(BTreeMap::new());
    };

    let mut result = BTreeMap::new();
    for (file_path, entry) in root_table {
        let Some(fields) = entry.as_table() else {
            continue;
        };

        let counts = Counts {
            glued: read_usize(fields, "glued"),
            visibility: read_usize(fields, "visibility"),
            guards: read_usize(fields, "guards"),
            actor_options: read_usize(fields, "actor_options"),
        };
        result.insert(file_path.clone(), counts);
    }

    Ok(result)
}

fn read_usize(table: &Map<String, Value>, key: &str) -> usize {
    table.get(key).and_then(Value::as_integer).and_then(|v| usize::try_from(v).ok()).unwrap_or(0)
}

fn scanned_rust_files(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = SCANNED.iter().flat_map(|directory| rust_files(&root.join(directory))).collect();
    files.sort();
    files
}

fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];

    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let is_target = path.file_name().is_some_and(|name| name == "target");
                if !is_target {
                    pending.push(path);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }

    files.extend(iter::empty::<PathBuf>());
    files
}

fn relative_posix(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}
