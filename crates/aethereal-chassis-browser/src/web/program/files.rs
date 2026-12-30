//! The file capability bootstrapped on the browser: the program's assets and code fetched relative to the page, and its
//! saves and its cache in the origin private file system, mounted beside it (ADR-0029, ADR-0032, ADR-0054).

use super::super::files::{BrowserMount, BrowserMountConfig, Fetching, FileUrls};
use crate::{Browser, Performance};
use aethereal_actor::Service;
use aethereal_files::{Files, FilesConfig, RegisterMount};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use std::sync::Arc;

/// Begins a [`BrowserMount`] and, beside it, the file capability, serving every namespace through it from its first
/// turn on. The mount's jobs reach the page through a `Fetching` beneath the URLs its settings name, which refuses a
/// range past the engine's budget for blobs.
impl Bootstrap<Browser<Performance>> for Files {
    const SECTION: &'static str = "files";
    type Settings = FileUrls;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        urls: FileUrls,
        (): (),
        cx: &mut Bootstrapping<'_, Browser<Performance>, Self>,
    ) -> Result<(), Unbuilt> {
        cx.serve(Service::<Fetching>::of(Arc::new(Fetching::new(&urls, cx.blob_bytes()))));
        let mount = cx.begin_beside::<BrowserMount>(&(), BrowserMountConfig)?;
        cx.begin(&(), FilesConfig::mounting(RegisterMount::namespaces(mount.protocol())))?;

        Ok(())
    }
}
