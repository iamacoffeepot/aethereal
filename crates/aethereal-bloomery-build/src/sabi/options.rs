//! A crate's compiler options as Sabi's `Options`, from its node and the base layer's target.

use crate::CrateNode;
use aethereal_data::Str;
use alloc::string::String;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use sabi_contracts::{EnvironmentVariable, LintFlag, LintLevel, Options, UnstableFeatures};

/// The options `node` is compiled with as `crate_type`, for the target `triple`.
///
/// Its name is the one rustc gives it, its `--cfg`s, environment, and edition its node's, and its other flags read
/// from its `extra_args`. Everything else is rustc's default: stable features, rustc's own diagnostics as JSON items,
/// and `--emit` of what a link needs.
///
/// # Errors
///
/// [`FlagError`] when an extra argument is no flag this reads, or lacks its value, or the environment names a variable
/// twice.
pub fn options(node: &CrateNode, crate_type: &str, triple: &str) -> Result<Options, FlagError> {
    build_options(node, alloc::vec![String::from(crate_type)], false, triple)
}

/// The options `node` is compiled with as a `rustc --test` binary for `triple`: `options.test = true` and empty
/// `crate_types` so Sabi's `analyse.wasm` resolves `--test` to `["bin"]` and exports the test harness symbols.
///
/// # Errors
///
/// [`FlagError`] when an extra argument is no flag this reads, or lacks its value, or the environment names a variable
/// twice.
pub fn test_options(node: &CrateNode, triple: &str) -> Result<Options, FlagError> {
    build_options(node, Vec::new(), true, triple)
}

/// Shared builder behind [`options`] and [`test_options`].
fn build_options(node: &CrateNode, crate_types: Vec<String>, test: bool, triple: &str) -> Result<Options, FlagError> {
    let mut environment: Vec<EnvironmentVariable> = node
        .env
        .iter()
        .map(|variable| EnvironmentVariable { name: owned(&variable.name), value: owned(&variable.value) })
        .collect();
    environment.sort_by(|first, second| first.name.as_bytes().cmp(second.name.as_bytes()));
    let repeated = environment.windows(2).find(|pair| pair[0].name == pair[1].name);
    if let Some(pair) = repeated {
        return Err(FlagError::RepeatedVariable(Str::copy_str(&pair[0].name)));
    }

    let mut options = Options {
        crate_name: owned(&node.crate_name()),
        crate_types,
        edition: owned(&node.edition),
        target: String::from(triple),
        cfgs: node.cfgs.iter().map(|cfg| owned(cfg)).collect(),
        check_cfgs: Vec::new(),
        lints: Vec::new(),
        cap_lints: None,
        codegen: Vec::new(),
        unstable: Vec::new(),
        unstable_features: UnstableFeatures::Stable,
        environment,
        native_libraries: Vec::new(),
        prints: Vec::new(),
        explain: None,
        version: false,
        verbose: false,
        help: false,
        test,
        diagnostic_width: None,
        json: Vec::new(),
        color: String::new(),
        error_format: String::new(),
        emit: Vec::new(),
        remap_path_prefix: Vec::new(),
        remap_path_scope: Vec::new(),
    };
    read_flags(&node.extra_args, &mut options)?;

    Ok(options)
}

/// Reads `words` into `options`: each flag with its value, as one word or two.
fn read_flags(words: &[Str], options: &mut Options) -> Result<(), FlagError> {
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let (flag, joined) = split(word);
        let value = match joined {
            Some(value) => String::from(value),
            None => words.next().map(|value| owned(value)).ok_or_else(|| FlagError::MissingValue(word.clone()))?,
        };
        match flag {
            "-C" => options.codegen.push(value),
            "-Z" => options.unstable.push(value),
            "--check-cfg" => options.check_cfgs.push(value),
            "--cap-lints" => options.cap_lints = Some(level(&value).ok_or_else(|| FlagError::Level(word.clone()))?),
            lint => {
                let level = match lint {
                    "-A" => LintLevel::Allow,
                    "-W" => LintLevel::Warn,
                    "-D" => LintLevel::Deny,
                    "-F" => LintLevel::Forbid,
                    _ => return Err(FlagError::Unknown(word.clone())),
                };
                options.lints.push(LintFlag { level, name: value });
            }
        }
    }

    Ok(())
}

/// A word as its flag and the value joined to it: `--flag=value`, or a short flag with its value after it (`-Cx`).
fn split(word: &str) -> (&str, Option<&str>) {
    if word.starts_with("--") {
        return word.split_once('=').map_or((word, None), |(flag, value)| (flag, Some(value)));
    }
    let short = word.len() > 2 && word.starts_with('-') && word.is_char_boundary(2);
    if short {
        return (&word[..2], Some(&word[2..]));
    }

    (word, None)
}

/// The lint level rustc's `--cap-lints` names `value`.
fn level(value: &str) -> Option<LintLevel> {
    match value {
        "allow" => Some(LintLevel::Allow),
        "expect" => Some(LintLevel::Expect),
        "warn" => Some(LintLevel::Warn),
        "force-warn" => Some(LintLevel::ForceWarn),
        "deny" => Some(LintLevel::Deny),
        "forbid" => Some(LintLevel::Forbid),
        _ => None,
    }
}

/// `text` as the `String` Sabi's contract holds.
fn owned(text: &str) -> String {
    String::from(text)
}

/// Why a crate's flags are not options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlagError {
    /// The word is no flag this reads.
    Unknown(Str),
    /// The flag ends the arguments without its value.
    MissingValue(Str),
    /// `--cap-lints` names no lint level.
    Level(Str),
    /// The environment names this variable twice.
    RepeatedVariable(Str),
}

impl fmt::Display for FlagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(word) => write!(f, "`{word}` is no flag a build reads"),
            Self::MissingValue(word) => write!(f, "`{word}` has no value"),
            Self::Level(word) => write!(f, "`{word}` names no lint level"),
            Self::RepeatedVariable(name) => write!(f, "the environment names `{name}` twice"),
        }
    }
}

impl Error for FlagError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::node;
    use crate::{CrateType, EnvVar};
    use aethereal_data::text;
    use alloc::vec;
    use sabi_contracts::frame;

    #[test]
    fn a_node_s_flags_and_environment_become_its_options_in_order_and_sorted() {
        // Catches codegen flags reordered, which rustc reads in order, a value of a two-word flag lost, the crate named
        // with its `-` that rustc refuses, and an environment Sabi refuses as unsorted.
        let mut node = node("my-app", CrateType::Cdylib, &[]);
        node.env =
            vec![EnvVar { name: text!("ZED"), value: text!("z") }, EnvVar { name: text!("ALPHA"), value: text!("a") }];
        node.extra_args = ["-Copt-level=2", "-C", "panic=abort", "--cap-lints=warn", "-D", "warnings", "-Zfoo"]
            .into_iter()
            .map(Str::from_static)
            .collect();

        let options = options(&node, "cdylib", "wasm32-unknown-unknown").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(options.crate_name, "my_app");
        assert_eq!(options.crate_types, ["cdylib"]);
        assert_eq!(options.codegen, ["opt-level=2", "panic=abort"]);
        assert_eq!(options.unstable, ["foo"]);
        assert_eq!(options.cap_lints, Some(LintLevel::Warn));
        assert_eq!(options.lints, [LintFlag { level: LintLevel::Deny, name: String::from("warnings") }]);
        let names: Vec<&str> = options.environment.iter().map(|variable| variable.name.as_str()).collect();
        assert_eq!(names, ["ALPHA", "ZED"]);
        assert!(frame(&options).is_ok());
    }

    #[test]
    fn an_unknown_flag_or_one_missing_its_value_is_refused() {
        // Catches a flag dropped where the author meant it to change the build, and a value taken from nothing.
        let mut unknown = node("app", CrateType::Cdylib, &[]);
        unknown.extra_args = vec![text!("--emit=link")];
        assert_eq!(options(&unknown, "cdylib", "t"), Err(FlagError::Unknown(text!("--emit=link"))));

        let mut missing = node("app", CrateType::Cdylib, &[]);
        missing.extra_args = vec![text!("-C")];
        assert_eq!(options(&missing, "cdylib", "t"), Err(FlagError::MissingValue(text!("-C"))));
    }

    #[test]
    fn test_options_sets_test_flag_with_empty_crate_types() {
        // Catches `--test` builds passing `--crate-type cdylib` or dropping `options.test = true`, which would break
        // Sabi's `analyse.wasm` command-module resolution and harness symbol exports.
        let mut unit = node("aethereal-actor", CrateType::Test, &[]);
        unit.cfgs = vec![text!("feature=\"std\"")];
        unit.extra_args = vec![text!("-Cdebuginfo=0")];

        let opts = test_options(&unit, "wasm32-unknown-unknown").unwrap_or_else(|error| panic!("{error}"));
        assert!(opts.test);
        assert!(opts.crate_types.is_empty());
        assert_eq!(opts.crate_name, "aethereal_actor");
        assert_eq!(opts.cfgs, ["feature=\"std\""]);
        assert_eq!(opts.codegen, ["debuginfo=0"]);

        assert!(frame(&opts).is_ok());
    }
}
