//! The file capability bootstrapped on the browser: the program's assets and code fetched relative to the page, served
//! to the host for its runner (ADR-0029, ADR-0032, ADR-0054).

use super::super::files::{Fetching, FileUrls};
use crate::{Browser, Performance};
use aethereal_actor::Service;
use aethereal_files::{Files, FilesConfig, Storage};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use std::sync::Arc;

/// Begins the file capability, and gives the browser its storage: fetches beneath the URLs its settings name, refusing a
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
        cx.serve(Service::<dyn Storage>::of(Arc::new(Fetching::new(&urls, cx.blob_bytes()))));
        cx.begin(&(), FilesConfig)?;

        Ok(())
    }
}
