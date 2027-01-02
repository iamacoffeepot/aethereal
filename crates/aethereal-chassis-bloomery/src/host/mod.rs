//! Native host drivers and [`Boot`](aethereal_substrate::Boot) adapters for Bloomery roots: `SQLite` journal vault,
//! Wasmtime program driver, Wasmtime view/reactor executors, and ACP peer session bootstrap (ADR-0029, ADR-0063,
//! ADR-0064, ADR-0065, ADR-0070).

pub mod acp;
pub mod driver;
pub mod journal;
pub mod reactors;
pub mod test;

pub use acp::{NativeAcpSessions, bootstrap_acp_sessions};
pub use driver::{NativeDriver, WasmExecutor, bootstrap_driver};
pub use journal::{JournalDirectory, NativeJournal, ParentVault, bootstrap_journal};
pub use reactors::{NativeReactors, ViewSnapshotDirectory, WasmReactorExecutor, WasmViewExecutor, bootstrap_reactors};
pub use test::{NativeTestRunner, WasmTestExecutor, bootstrap_test_runner};
