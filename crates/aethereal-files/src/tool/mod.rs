//! The file capability's tools (ADR-0037, ADR-0039): an agent lists the mounts registered, and reads and writes the
//! files of any of them, naming each by its kind and its target as JSON.

mod host;
mod mounts;
mod read;
mod target;
#[cfg(test)]
mod tests;
mod write;

pub use host::HostReader;
pub use mounts::{ListMountsTool, ListMountsToolConfig, MountListOutput, MountListing};
pub use read::{FileContents, FileEncoding, ReadFileInput, ReadTool, ReadToolConfig};
pub use target::MountInput;
pub use write::{FileWrittenOutput, WriteContent, WriteFileInput, WriteTool, WriteToolConfig};

use aethereal_data::Str;
use aethereal_tools::Called;

/// The most bytes of a file one call reads, or writes inline. An answer holds what it read in a blob, which no mail's
/// `read_limit` weighs (ADR-0042).
const MOST_BYTES: usize = 256 * 1024;
/// The most bytes an input's path and names may take to read, beside its mount's target and its content.
const INPUT_BYTES: usize = 8 * 1024;

/// A refusal saying `why`.
const fn refused(why: &'static str) -> Called {
    Called::Refused(Str::from_static(why))
}
