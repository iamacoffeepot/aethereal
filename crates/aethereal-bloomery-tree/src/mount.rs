//! Typed file-capability mount parameters addressing a Bloomery journal branch tree (ADR-0032, ADR-0068).

use aethereal_bloomery_journal::Symbol;
use aethereal_data::Plain;

/// The mount of one branch: the files of the tree its head points at (ADR-0068).
///
/// `engine/main`, `engine/upstream`, `engine/deployed`, and each `project/<id>` are read alone. A `branch/<name>` is
/// written too, and the first write of one that is not set makes it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.files.branch")]
pub struct BranchMount {
    /// The branch's head, such as `branch/assets`.
    pub branch: Symbol,
}
