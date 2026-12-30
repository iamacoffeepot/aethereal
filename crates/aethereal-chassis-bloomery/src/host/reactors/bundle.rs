//! What makes a bundle's `.wasm` a view module or a reactor module the executors run: its manifest, and a module that
//! imports nothing and exports its memory and the functions its views or reactions are driven through (ADR-0065, §5).

use aethereal_bloomery_reactor::{
    ReactorBundleManifest, ReactorName, ViewBundleManifest, ViewName, read_reactor_manifest, read_view_manifest,
};
use aethereal_chassis_headless::wasm::{
    DiskCache, Export, Origin, check, check_optional_packed, check_optional_unit, refused,
};
use aethereal_data::Str;
use std::sync::Arc;
use wasmtime::{Engine, Module};

/// What a view module is called, in what its host says of it.
pub const VIEW: &str = "view";
/// What a reactor module is called, in what its host says of it.
pub const REACTOR: &str = "reactor";

/// The export that opens a view from the inbox, and answers where its reply lies: `(u32) -> u64`.
pub const VIEW_INIT: &str = "aethereal_view_init";
/// The export that folds a batch of entries from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const VIEW_FOLD: &str = "aethereal_view_fold";
/// The export that resumes a fold from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const VIEW_RESUME: &str = "aethereal_view_resume";
/// The export that answers the query in the inbox, and answers where its reply lies: `(u32) -> u64`.
pub const VIEW_QUERY: &str = "aethereal_view_query";
/// Optional export that captures the open view's snapshot, answering where its reply lies: `() -> u64`.
pub const VIEW_SNAPSHOT: &str = "aethereal_view_snapshot";
/// Optional export that restores the open view from snapshot bytes in the inbox, answering where its reply lies:
/// `(u32) -> u64`.
pub const VIEW_RESTORE: &str = "aethereal_view_restore";
/// The export that starts a reaction from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const REACT_START: &str = "aethereal_react_start";
/// The export that resumes a reaction from the inbox, and answers where its step lies: `(u32) -> u64`.
pub const REACT_RESUME: &str = "aethereal_react_resume";

/// A view module compiled, and the manifest it declares.
#[derive(Clone)]
pub struct Views {
    module: Module,
    manifest: Arc<ViewBundleManifest>,
}

impl Views {
    /// The module.
    pub const fn module(&self) -> &Module {
        &self.module
    }

    /// Whether the bundle declares the view `name`.
    pub fn declares(&self, name: &ViewName) -> bool {
        self.manifest.view(name).is_some()
    }
}

/// A reactor module compiled, and the manifest it declares.
#[derive(Clone)]
pub struct Reactors {
    module: Module,
    manifest: Arc<ReactorBundleManifest>,
}

impl Reactors {
    /// The module.
    pub const fn module(&self) -> &Module {
        &self.module
    }

    /// Whether the bundle declares the reactor `name`.
    pub fn declares(&self, name: &ReactorName) -> bool {
        self.manifest.reactor(name).is_some()
    }
}

/// The view module the bundle `wasm` compiles to with `engine`, or loads from `disk` when it holds it, and where it came
/// from: refused, saying why, when its manifest does not read, it does not compile, it imports anything, or it lacks an
/// export of the shape the boundary needs.
pub fn compile_views(engine: &Engine, disk: Option<&DiskCache>, wasm: &[u8]) -> Result<(Views, Origin), Str> {
    let manifest = read_view_manifest(wasm).map_err(|error| refused(VIEW, "its manifest does not read", error))?;
    let exports =
        [Export::packed(VIEW_INIT), Export::packed(VIEW_FOLD), Export::packed(VIEW_RESUME), Export::packed(VIEW_QUERY)];
    let (module, origin) = check(engine, disk, wasm, VIEW, &exports)?;
    check_optional_unit(&module, VIEW, VIEW_SNAPSHOT)?;
    check_optional_packed(&module, VIEW, VIEW_RESTORE)?;

    Ok((Views { module, manifest: Arc::new(manifest) }, origin))
}

/// The reactor module the bundle `wasm` compiles to with `engine`, or loads from `disk` when it holds it, and where it
/// came from: refused, saying why, when its manifest does not read, it does not compile, it imports anything, or it
/// lacks an export of the shape the boundary needs.
pub fn compile_reactors(engine: &Engine, disk: Option<&DiskCache>, wasm: &[u8]) -> Result<(Reactors, Origin), Str> {
    let manifest =
        read_reactor_manifest(wasm).map_err(|error| refused(REACTOR, "its manifest does not read", error))?;
    let (module, origin) =
        check(engine, disk, wasm, REACTOR, &[Export::packed(REACT_START), Export::packed(REACT_RESUME)])?;

    Ok((Reactors { module, manifest: Arc::new(manifest) }, origin))
}
