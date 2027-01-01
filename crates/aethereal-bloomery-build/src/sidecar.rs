//! `.sources.toml` sidecar and `Cargo.lock` parsing/rendering shared between `cargo xtask pack-sabi-base` and
//! Bloomery's `SabiSeed` incremental base-bundle self-repacker (ADR-0071).

use crate::repack::{BuildScriptOutputs, RepackCrate, RepackDep, RepackProcMacro, RepackRecipe};
use aethereal_data::{Digest, Str, text};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// Suffix appended to a `WRB1` bundle path for its guest ABI, crate digest, and incremental repack sidecar.
pub const SOURCES_SIDECAR_SUFFIX: &str = ".sources.toml";

/// Sidecar path beside `bundle_path` (`<bundle>.sources.toml`).
#[must_use]
pub fn sidecar_path(bundle_path: &Path) -> PathBuf {
    let mut name = OsString::from(bundle_path.as_os_str());
    name.push(SOURCES_SIDECAR_SUFFIX);

    PathBuf::from(name)
}

/// Guest ABI stamp recorded under `[abi]` in `<bundle>.sources.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiStamp {
    /// The `GUEST_ABI_HASH` of the guest SDK packed in the bundle.
    pub guest_abi_hash: u64,
}

impl AbiStamp {
    /// Reads `[abi].guest_abi_hash` from a parsed TOML sidecar table.
    #[must_use]
    pub fn read(sidecar: &Table) -> Option<Self> {
        let abi = sidecar.get("abi")?.as_table()?;
        let guest_abi_hash = parse_abi_hash(abi.get("guest_abi_hash")?.as_str()?)?;

        Some(Self { guest_abi_hash })
    }

    /// Formats this stamp as the `[abi]` TOML table (`"0x"` followed by 16 lowercase hex digits, since 64 bits do not
    /// fit a signed TOML integer).
    #[must_use]
    pub fn to_table(self) -> Table {
        let hash = self.guest_abi_hash;
        let mut table = Table::new();
        table.insert(String::from("guest_abi_hash"), Value::String(format!("{hash:#018x}")));

        table
    }
}

/// Displays a bundle's guest ABI stamp beside a host binary's stamp.
#[derive(Debug, Clone, Copy)]
pub struct AbiDifference<'a> {
    pub bundle: &'a AbiStamp,
    pub host: &'a AbiStamp,
}

impl fmt::Display for AbiDifference<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (bundle, host) = (self.bundle.guest_abi_hash, self.host.guest_abi_hash);

        write!(f, "guest_abi_hash bundle={bundle:#018x} host={host:#018x}")
    }
}

/// Whether a `.sources.toml` sidecar records a valid `[abi]` stamp.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SidecarAbi {
    /// The sidecar omits `[abi]` or its `guest_abi_hash` is malformed.
    #[default]
    Missing,
    /// The sidecar records this guest ABI stamp.
    Recorded(AbiStamp),
}

impl SidecarAbi {
    /// The recorded stamp, if present.
    #[must_use]
    pub const fn stamp(self) -> Option<AbiStamp> {
        match self {
            Self::Missing => None,
            Self::Recorded(stamp) => Some(stamp),
        }
    }
}

/// Whether a `.sources.toml` sidecar includes a `[repack]` recipe for incremental self-repacking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SidecarRecipe {
    /// Older sidecar written without a `[repack]` section.
    #[default]
    Absent,
    /// Incremental repack recipe recorded by `cargo xtask pack-sabi-base`.
    Present(RepackRecipe),
}

impl SidecarRecipe {
    /// The recipe, if present.
    #[must_use]
    pub const fn recipe(&self) -> Option<&RepackRecipe> {
        match self {
            Self::Absent => None,
            Self::Present(recipe) => Some(recipe),
        }
    }
}

/// Parsed representation of `<bundle>.sources.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BaseSidecar {
    /// Recorded guest ABI stamp under `[abi]`.
    pub abi: SidecarAbi,
    /// Workspace-relative crate directory -> BLAKE3 snapshot digest under `[crates]`.
    pub crates: BTreeMap<Str, Str>,
    /// Incremental self-repack recipe under `[repack]`.
    pub recipe: SidecarRecipe,
}

/// Parses `<bundle>.sources.toml` text into a [`BaseSidecar`].
///
/// # Errors
///
/// Malformed TOML or a malformed `[repack]` section.
pub fn parse_sidecar(text: &str) -> Result<BaseSidecar, Str> {
    let table: Table = text.parse().map_err(|error| text!("sidecar TOML does not parse: {error}"))?;
    let abi = AbiStamp::read(&table).map_or(SidecarAbi::Missing, SidecarAbi::Recorded);

    let mut crates = BTreeMap::new();
    if let Some(crates_table) = table.get("crates").and_then(Value::as_table) {
        for (path, digest) in crates_table {
            if let Some(hex) = digest.as_str() {
                crates.insert(Str::copy_str(path), Str::copy_str(hex));
            }
        }
    }

    let recipe = match table.get("repack") {
        Some(value) => {
            let repack_table = value.as_table().ok_or_else(|| text!("sidecar `[repack]` is not a table"))?;
            SidecarRecipe::Present(parse_recipe(repack_table)?)
        }
        None => SidecarRecipe::Absent,
    };

    Ok(BaseSidecar { abi, crates, recipe })
}

/// Renders `sidecar` as pretty TOML text matching the schema read by [`parse_sidecar`].
///
/// # Errors
///
/// TOML serialization fails.
pub fn render_sidecar(sidecar: &BaseSidecar) -> Result<String, Str> {
    let mut root = Table::new();
    if let SidecarAbi::Recorded(abi) = sidecar.abi {
        root.insert(String::from("abi"), Value::Table(abi.to_table()));
    }
    if !sidecar.crates.is_empty() {
        let digests: Table = sidecar
            .crates
            .iter()
            .map(|(path, digest)| (String::from(path.as_str()), Value::String(String::from(digest.as_str()))))
            .collect();
        root.insert(String::from("crates"), Value::Table(digests));
    }
    if let SidecarRecipe::Present(recipe) = &sidecar.recipe {
        root.insert(String::from("repack"), Value::Table(render_recipe(recipe)));
    }

    toml::to_string_pretty(&root).map_err(|error| text!("sidecar does not serialize: {error}"))
}

/// Parses a `Cargo.lock` document into a map from package name to sorted version/source stamps.
///
/// Each stamp is `"<version>"` when `source` is omitted (path/workspace package) or `"<version>|<source>"` when
/// `source` is recorded (registry or git package).
#[must_use]
pub fn parse_lock_packages(lock_text: &str) -> BTreeMap<Str, Vec<Str>> {
    let Ok(table) = lock_text.parse::<Table>() else {
        return BTreeMap::new();
    };
    let mut packages: BTreeMap<Str, Vec<Str>> = BTreeMap::new();
    let Some(entries) = table.get("package").and_then(Value::as_array) else {
        return packages;
    };
    for entry in entries {
        let Some(pkg) = entry.as_table() else {
            continue;
        };
        let (Some(name), Some(version)) =
            (pkg.get("name").and_then(Value::as_str), pkg.get("version").and_then(Value::as_str))
        else {
            continue;
        };
        let stamp = match pkg.get("source").and_then(Value::as_str) {
            Some(source) => text!("{version}|{source}"),
            None => Str::copy_str(version),
        };
        packages.entry(Str::copy_str(name)).or_default().push(stamp);
    }
    for stamps in packages.values_mut() {
        stamps.sort();
        stamps.dedup();
    }

    packages
}

/// Parses a 64-bit guest ABI hash written as `"0x"` followed by 16 hex digits.
fn parse_abi_hash(text: &str) -> Option<u64> {
    let digits = text.strip_prefix("0x")?;
    let is_whole = digits.len() == 16;
    let is_hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    if !is_whole || !is_hex {
        return None;
    }

    u64::from_str_radix(digits, 16).ok()
}

/// Encodes `recipe` into the `[repack]` TOML table.
fn render_recipe(recipe: &RepackRecipe) -> Table {
    let mut table = Table::new();
    table.insert(String::from("version"), Value::Integer(i64::from(recipe.version)));
    table.insert(String::from("target"), Value::String(String::from(recipe.target.as_str())));
    table.insert(String::from("base_manifest"), Value::String(String::from(recipe.base_manifest.as_str())));
    table.insert(
        String::from("base_manifest_digest"),
        Value::String(String::from(recipe.base_manifest_digest.as_str())),
    );

    if !recipe.third_party_lock.is_empty() {
        let lock_table: Table = recipe
            .third_party_lock
            .iter()
            .map(|(pkg, stamps)| {
                let values = stamps.iter().map(|stamp| Value::String(String::from(stamp.as_str()))).collect();
                (String::from(pkg.as_str()), Value::Array(values))
            })
            .collect();
        table.insert(String::from("third_party_lock"), Value::Table(lock_table));
    }

    if !recipe.proc_macros.is_empty() {
        let macros: Vec<Value> = recipe
            .proc_macros
            .iter()
            .map(|proc_macro| {
                let mut item = Table::new();
                item.insert(String::from("crate_name"), Value::String(String::from(proc_macro.crate_name.as_str())));
                item.insert(
                    String::from("workspace_dir"),
                    Value::String(String::from(proc_macro.workspace_dir.as_str())),
                );
                Value::Table(item)
            })
            .collect();
        table.insert(String::from("proc_macros"), Value::Array(macros));
    }

    let crates: Vec<Value> = recipe.crates.iter().map(render_repack_crate).collect();
    table.insert(String::from("crates"), Value::Array(crates));

    table
}

/// Encodes one [`RepackCrate`] entry for `[[repack.crates]]`.
fn render_repack_crate(krate: &RepackCrate) -> Value {
    let mut item = Table::new();
    item.insert(String::from("crate_name"), Value::String(String::from(krate.crate_name.as_str())));
    item.insert(String::from("workspace_dir"), Value::String(String::from(krate.workspace_dir.as_str())));
    item.insert(String::from("manifest_digest"), Value::String(String::from(krate.manifest_digest.as_str())));
    item.insert(String::from("root"), Value::String(String::from(krate.root.as_str())));
    item.insert(String::from("edition"), Value::String(String::from(krate.edition.as_str())));
    item.insert(String::from("crate_type"), Value::String(String::from(krate.crate_type.as_str())));
    if !krate.cfgs.is_empty() {
        item.insert(
            String::from("cfgs"),
            Value::Array(krate.cfgs.iter().map(|cfg| Value::String(String::from(cfg.as_str()))).collect()),
        );
    }
    if !krate.extra_args.is_empty() {
        item.insert(
            String::from("extra_args"),
            Value::Array(krate.extra_args.iter().map(|arg| Value::String(String::from(arg.as_str()))).collect()),
        );
    }
    if let BuildScriptOutputs::StagedOutDir(out_dir) = &krate.build_script {
        item.insert(String::from("out_dir"), Value::String(String::from(out_dir.as_str())));
    }
    if !krate.env.is_empty() {
        let env_table: Table = krate
            .env
            .iter()
            .map(|(key, value)| (String::from(key.as_str()), Value::String(String::from(value.as_str()))))
            .collect();
        item.insert(String::from("env"), Value::Table(env_table));
    }
    if !krate.deps.is_empty() {
        item.insert(String::from("deps"), Value::Array(krate.deps.iter().map(render_repack_dep).collect()));
    }

    Value::Table(item)
}

/// Encodes one [`RepackDep`] entry.
fn render_repack_dep(dep: &RepackDep) -> Value {
    let mut item = Table::new();
    match dep {
        RepackDep::Workspace { extern_name, crate_name } => {
            item.insert(String::from("kind"), Value::String(String::from("workspace")));
            item.insert(String::from("extern_name"), Value::String(String::from(extern_name.as_str())));
            item.insert(String::from("crate_name"), Value::String(String::from(crate_name.as_str())));
        }
        RepackDep::Prebuilt { extern_name, crate_name, metadata } => {
            item.insert(String::from("kind"), Value::String(String::from("prebuilt")));
            item.insert(String::from("extern_name"), Value::String(String::from(extern_name.as_str())));
            item.insert(String::from("crate_name"), Value::String(String::from(crate_name.as_str())));
            item.insert(String::from("metadata"), Value::String(format!("{metadata}")));
        }
        RepackDep::ProcMacro { extern_name, crate_name, metadata } => {
            item.insert(String::from("kind"), Value::String(String::from("proc_macro")));
            item.insert(String::from("extern_name"), Value::String(String::from(extern_name.as_str())));
            item.insert(String::from("crate_name"), Value::String(String::from(crate_name.as_str())));
            item.insert(String::from("metadata"), Value::String(format!("{metadata}")));
        }
    }

    Value::Table(item)
}

/// Parses the `[repack]` TOML table back into a [`RepackRecipe`].
fn parse_recipe(table: &Table) -> Result<RepackRecipe, Str> {
    let version = table
        .get("version")
        .and_then(Value::as_integer)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| text!("sidecar `[repack].version` is missing or invalid"))?;
    let target = req_str(table, "target")?;
    let base_manifest = req_str(table, "base_manifest")?;
    let base_manifest_digest = opt_str(table, "base_manifest_digest").unwrap_or_default();

    let mut third_party_lock = BTreeMap::new();
    if let Some(lock_table) = table.get("third_party_lock").and_then(Value::as_table) {
        for (pkg, value) in lock_table {
            let stamps = value
                .as_array()
                .ok_or_else(|| text!("sidecar `[repack.third_party_lock].{pkg}` is not an array"))?
                .iter()
                .map(|entry| {
                    entry
                        .as_str()
                        .map(Str::copy_str)
                        .ok_or_else(|| text!("sidecar `[repack.third_party_lock].{pkg}` has non-string entry"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            third_party_lock.insert(Str::copy_str(pkg), stamps);
        }
    }

    let mut proc_macros = Vec::new();
    if let Some(macros) = table.get("proc_macros").and_then(Value::as_array) {
        for entry in macros {
            let item = entry.as_table().ok_or_else(|| text!("sidecar `repack.proc_macros` entry is not a table"))?;
            proc_macros.push(RepackProcMacro {
                crate_name: req_str(item, "crate_name")?,
                workspace_dir: req_str(item, "workspace_dir")?,
            });
        }
    }

    let crates_array = table
        .get("crates")
        .and_then(Value::as_array)
        .ok_or_else(|| text!("sidecar `[repack].crates` is missing or not an array"))?;
    let mut crates = Vec::with_capacity(crates_array.len());
    for entry in crates_array {
        let item = entry.as_table().ok_or_else(|| text!("sidecar `repack.crates` entry is not a table"))?;
        crates.push(parse_repack_crate(item)?);
    }

    Ok(RepackRecipe { version, target, base_manifest, base_manifest_digest, third_party_lock, proc_macros, crates })
}

/// Parses one `[[repack.crates]]` entry.
fn parse_repack_crate(item: &Table) -> Result<RepackCrate, Str> {
    let crate_name = req_str(item, "crate_name")?;
    let workspace_dir = req_str(item, "workspace_dir")?;
    let manifest_digest = opt_str(item, "manifest_digest").unwrap_or_default();
    let root = req_str(item, "root")?;
    let edition = req_str(item, "edition")?;
    let crate_type = req_str(item, "crate_type")?;
    let cfgs = opt_str_list(item, "cfgs")?;
    let extra_args = opt_str_list(item, "extra_args")?;
    let build_script = opt_str(item, "out_dir").map_or(BuildScriptOutputs::None, BuildScriptOutputs::StagedOutDir);

    let mut env = BTreeMap::new();
    if let Some(env_table) = item.get("env").and_then(Value::as_table) {
        for (key, value) in env_table {
            let val = value
                .as_str()
                .ok_or_else(|| text!("sidecar `repack.crates.{crate_name}.env.{key}` is not a string"))?;
            env.insert(Str::copy_str(key), Str::copy_str(val));
        }
    }

    let mut deps = Vec::new();
    if let Some(deps_array) = item.get("deps").and_then(Value::as_array) {
        for entry in deps_array {
            let dep_table = entry
                .as_table()
                .ok_or_else(|| text!("sidecar `repack.crates.{crate_name}.deps` entry is not a table"))?;
            deps.push(parse_repack_dep(dep_table)?);
        }
    }

    Ok(RepackCrate {
        crate_name,
        workspace_dir,
        manifest_digest,
        root,
        edition,
        crate_type,
        cfgs,
        extra_args,
        env,
        build_script,
        deps,
    })
}

/// Parses one dependency table from `repack.crates[].deps`.
fn parse_repack_dep(item: &Table) -> Result<RepackDep, Str> {
    let kind = req_str(item, "kind")?;
    let extern_name = req_str(item, "extern_name")?;
    let crate_name = req_str(item, "crate_name")?;
    match kind.as_str() {
        "workspace" => Ok(RepackDep::Workspace { extern_name, crate_name }),
        "prebuilt" => {
            let hex = req_str(item, "metadata")?;
            let metadata =
                Digest::from_hex(hex.as_str()).ok_or_else(|| text!("invalid prebuilt metadata digest `{hex}`"))?;
            Ok(RepackDep::Prebuilt { extern_name, crate_name, metadata })
        }
        "proc_macro" => {
            let hex = req_str(item, "metadata")?;
            let metadata =
                Digest::from_hex(hex.as_str()).ok_or_else(|| text!("invalid proc_macro metadata digest `{hex}`"))?;
            Ok(RepackDep::ProcMacro { extern_name, crate_name, metadata })
        }
        other => Err(text!("unknown repack dependency kind `{other}`")),
    }
}

fn req_str(table: &Table, field: &str) -> Result<Str, Str> {
    table
        .get(field)
        .and_then(Value::as_str)
        .map(Str::copy_str)
        .ok_or_else(|| text!("sidecar repack field `{field}` is missing or not a string"))
}

fn opt_str(table: &Table, field: &str) -> Option<Str> {
    table.get(field).and_then(Value::as_str).map(Str::copy_str)
}

fn opt_str_list(table: &Table, field: &str) -> Result<Vec<Str>, Str> {
    let Some(value) = table.get(field) else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or_else(|| text!("sidecar repack field `{field}` is not an array"))?;
    array
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(Str::copy_str)
                .ok_or_else(|| text!("sidecar repack field `{field}` contains a non-string entry"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repack::REPACK_RECIPE_VERSION;
    use alloc::vec;

    #[test]
    fn sidecar_without_recipe_matches_legacy_abi_and_crates_layout() {
        // Catches sidecar serialization drifting from the exact `[abi]` and `[crates]` TOML layout read by existing
        // bundles and tripwire tests.
        let sidecar = BaseSidecar {
            abi: SidecarAbi::Recorded(AbiStamp { guest_abi_hash: 0x0000_0000_0000_00ab }),
            crates: BTreeMap::from([(Str::from_static("crates/sample"), Str::from_static("abc123"))]),
            recipe: SidecarRecipe::Absent,
        };
        let rendered = render_sidecar(&sidecar).unwrap_or_else(|error| panic!("renders: {error}"));
        // Tripwire: legacy sidecar text layout without `[repack]`.
        assert_eq!(
            rendered,
            "[abi]\nguest_abi_hash = \"0x00000000000000ab\"\n\n[crates]\n\"crates/sample\" = \"abc123\"\n"
        );
        assert_eq!(parse_sidecar(&rendered), Ok(sidecar));
    }

    #[test]
    fn sidecar_round_trips_full_repack_recipe_and_lock_parser_tracks_versions_and_sources() {
        // Catches `[repack]` TOML serialization losing crate flags, OUT_DIR, metadata digests, or Cargo.lock package
        // stamps across write and read.
        let meta_digest = Digest::of(b"blake3-meta");
        let macro_digest = Digest::of(b"derive-meta");
        let recipe = RepackRecipe {
            version: REPACK_RECIPE_VERSION,
            target: Str::from_static("wasm32-unknown-unknown"),
            base_manifest: Str::from_static("crates/sample-sabi-base/Cargo.toml"),
            base_manifest_digest: Str::from_static("base-digest"),
            third_party_lock: BTreeMap::from([(
                Str::from_static("blake3"),
                vec![Str::from_static("1.8.2|registry+https://github.com/rust-lang/crates.io-index")],
            )]),
            proc_macros: vec![RepackProcMacro {
                crate_name: Str::from_static("aethereal_data_derive"),
                workspace_dir: Str::from_static("crates/sample-data-derive"),
            }],
            crates: vec![RepackCrate {
                crate_name: Str::from_static("aethereal_ichor_render"),
                workspace_dir: Str::from_static("crates/sample-ichor-render"),
                manifest_digest: Str::from_static("manifest-digest"),
                root: Str::from_static("src/lib.rs"),
                edition: Str::from_static("2024"),
                crate_type: Str::from_static("lib"),
                cfgs: vec![Str::from_static("feature=\"std\"")],
                extra_args: vec![Str::from_static("-C"), Str::from_static("opt-level=3")],
                env: BTreeMap::from([(Str::from_static("OUT_DIR"), Str::from_static("/_sabi_out"))]),
                build_script: BuildScriptOutputs::StagedOutDir(Str::from_static("/_sabi_out")),
                deps: vec![
                    RepackDep::Workspace {
                        extern_name: Str::from_static("aethereal_data"),
                        crate_name: Str::from_static("aethereal_data"),
                    },
                    RepackDep::Prebuilt {
                        extern_name: Str::from_static("blake3"),
                        crate_name: Str::from_static("blake3"),
                        metadata: meta_digest,
                    },
                    RepackDep::ProcMacro {
                        extern_name: Str::from_static("aethereal_data_derive"),
                        crate_name: Str::from_static("aethereal_data_derive"),
                        metadata: macro_digest,
                    },
                ],
            }],
        };
        let sidecar = BaseSidecar {
            abi: SidecarAbi::Recorded(AbiStamp { guest_abi_hash: 0x97c1_2dd7_9567_7443 }),
            crates: BTreeMap::from([(Str::from_static("crates/sample-ichor-render"), Str::from_static("deadbeef"))]),
            recipe: SidecarRecipe::Present(recipe),
        };
        let rendered = render_sidecar(&sidecar).unwrap_or_else(|error| panic!("renders: {error}"));
        let parsed = parse_sidecar(&rendered).unwrap_or_else(|error| panic!("parses: {error}"));
        assert_eq!(parsed, sidecar);

        let lock = r#"
[[package]]
name = "miniz_oxide"
version = "0.8.9"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "miniz_oxide"
version = "0.9.1"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "aethereal-data"
version = "0.1.0"
"#;
        let parsed_lock = parse_lock_packages(lock);
        assert_eq!(
            parsed_lock.get("miniz_oxide").map(Vec::as_slice),
            Some(
                [
                    Str::from_static("0.8.9|registry+https://github.com/rust-lang/crates.io-index"),
                    Str::from_static("0.9.1|registry+https://github.com/rust-lang/crates.io-index"),
                ]
                .as_slice()
            )
        );
        assert_eq!(parsed_lock.get("aethereal-data").map(Vec::as_slice), Some([Str::from_static("0.1.0")].as_slice()));
    }
}
