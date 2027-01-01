//! Typed proof keys: scope, kind, and prover identity for one verifiable claim against a tree.

use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Plain, Str};

/// Location of a crate manifest within a content-addressed tree.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.proof.crate_root")]
pub enum CrateRoot {
    /// A crate whose manifest lives at the root of the tree.
    #[default]
    RepoRoot,
    /// A crate whose manifest lives in a subdirectory of the tree.
    Directory(TreePath),
}

/// Which slice of a tree a proof claim covers.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.proof.scope")]
pub enum ProofScope {
    /// The entire tree.
    #[default]
    Tree,
    /// One crate within the tree.
    Crate(CrateRoot),
    /// One file or directory path within the tree.
    Path(TreePath),
    /// One named item within a crate (such as a specific test, benchmark, or scenario).
    Item {
        /// The crate holding the item.
        crate_root: CrateRoot,
        /// The item name within that crate.
        name: Str,
    },
}

/// What kind of verification a proof claim asserts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.proof.kind")]
pub enum ProofKind {
    /// Compilation or artifact build check.
    Build,
    /// Formatting check.
    Format,
    /// Static analysis or linter check.
    Lint,
    /// Automated test execution.
    Test,
    /// End-to-end or multi-actor scenario check.
    Scenario,
    /// Prover-defined verification kind outside the built-in categories.
    Custom {
        /// Namespace identifying the owning domain.
        domain: Str,
        /// Verification name within `domain`.
        name: Str,
    },
}

/// Which prover produced a proof claim.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.proof.prover")]
pub enum ProverKind {
    /// Bloomery in-process Sabi compiler prover.
    BloomerySabi,
    /// Bloomery in-process WASM guest prover.
    BloomeryWasm,
    /// Bloomery host environment or sandbox prover.
    BloomeryEnvironment,
    /// An external CI or remote runner prover.
    External {
        /// Identifier of the external runner.
        runner: Str,
    },
    /// Explicit human review or sign-off.
    Human,
}

/// Canonical identity of one proof claim against a tree: `(scope, kind, prover)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.proof.key")]
pub struct ProofKey {
    /// Which part of the tree was checked.
    pub scope: ProofScope,
    /// What property was checked.
    pub kind: ProofKind,
    /// Which prover produced the verdict.
    pub prover: ProverKind,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, text, to_bytes};

    fn tree_path(raw: &str) -> TreePath {
        TreePath::parse(raw).expect("valid test tree path")
    }

    #[test]
    fn crate_root_variants_roundtrip_and_order_deterministically() {
        // Catches broken Plain encoding or unstable Ord ordering across RepoRoot and Directory paths.
        let repo = CrateRoot::RepoRoot;
        let nested = CrateRoot::Directory(tree_path("crates/alpha"));
        let sibling = CrateRoot::Directory(tree_path("crates/beta"));

        assert!(repo < nested);
        assert!(nested < sibling);

        for root in [&repo, &nested, &sibling] {
            let bytes = to_bytes(root).expect("encode CrateRoot");
            let decoded: CrateRoot = from_bytes(&bytes, &mut Budget::new(4096)).expect("decode CrateRoot");
            assert_eq!(&decoded, root);
        }
    }

    #[test]
    fn proof_key_variants_roundtrip_through_plain() {
        // Catches any scope, kind, or prover variant losing fields during Plain encoding/decoding.
        let keys = [
            ProofKey { scope: ProofScope::Tree, kind: ProofKind::Format, prover: ProverKind::BloomeryEnvironment },
            ProofKey {
                scope: ProofScope::Crate(CrateRoot::RepoRoot),
                kind: ProofKind::Build,
                prover: ProverKind::BloomerySabi,
            },
            ProofKey {
                scope: ProofScope::Path(tree_path("crates/a/src/lib.rs")),
                kind: ProofKind::Lint,
                prover: ProverKind::BloomeryWasm,
            },
            ProofKey {
                scope: ProofScope::Item {
                    crate_root: CrateRoot::Directory(tree_path("crates/a")),
                    name: text!("smoke::boots"),
                },
                kind: ProofKind::Scenario,
                prover: ProverKind::External { runner: text!("ci-linux") },
            },
            ProofKey {
                scope: ProofScope::Tree,
                kind: ProofKind::Custom { domain: text!("audio"), name: text!("zero_clipping") },
                prover: ProverKind::Human,
            },
        ];

        for key in &keys {
            let bytes = to_bytes(key).expect("encode ProofKey");
            let decoded: ProofKey = from_bytes(&bytes, &mut Budget::new(8192)).expect("decode ProofKey");
            assert_eq!(&decoded, key);
        }
    }
}
