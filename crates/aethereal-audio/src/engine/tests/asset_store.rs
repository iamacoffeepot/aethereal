//! Tests for [`MemoryAudioAssetStore`], [`FsAudioAssetStore`], and path-traversal rejection (ADR-0073 §5).

#[cfg(not(target_arch = "wasm32"))]
use crate::FsAudioAssetStore;
use crate::{AssetKey, AssetStoreError, AudioAssetStore, MemoryAudioAssetStore};
use aethereal_actor::SendServiceFuture;
use aethereal_data::{Str, text};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
#[cfg(not(target_arch = "wasm32"))]
use {
    alloc::format,
    core::sync::atomic::{AtomicU64, Ordering},
    std::env,
    std::fs,
    std::path::{Path, PathBuf},
    std::process,
};

fn poll_ready<T: Unpin>(mut future: SendServiceFuture<'_, T>) -> T {
    assert!(future.is_ready(), "in-memory and fs asset store futures must resolve inline");
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    match Pin::new(&mut future).poll(&mut cx) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("ready SendServiceFuture returned Pending"),
    }
}

const INVALID_KEYS: &[&str] = &[
    "",
    ".",
    "..",
    "../secret",
    "piano/../secret",
    "/etc/passwd",
    "piano/grand/",
    "piano//grand",
    "foo\\bar",
    "C:piano",
    "C:/piano",
    "piano\0grand",
];

#[test]
fn memory_audio_asset_store_reads_assets_and_rejects_missing_or_traversal_keys() {
    // Catches broken lookups, silent normalization of traversal paths, or missing AssetStoreError distinctions.
    let key = AssetKey::new(text!("piano/studio-grand"));
    let reverb_key = AssetKey::new(text!("reverb/hall"));

    let mut files: BTreeMap<Str, Vec<u8>> = BTreeMap::new();
    files.insert(text!("samples/c4.wav"), vec![1, 2, 3, 4]);

    let store = MemoryAudioAssetStore::new()
        .with_instrument(key.clone(), b"<region> sample=samples/c4.wav".to_vec(), files)
        .with_reverb_ir(reverb_key.clone(), vec![9, 8, 7]);

    assert_eq!(poll_ready(store.read_instrument_manifest(&key)), Ok(b"<region> sample=samples/c4.wav".to_vec()));
    assert_eq!(poll_ready(store.read_instrument_file(&key, "samples/c4.wav")), Ok(vec![1, 2, 3, 4]));
    assert_eq!(poll_ready(store.read_reverb_ir(&reverb_key)), Ok(vec![9, 8, 7]));

    let missing = AssetKey::new(text!("piano/not-installed"));
    assert_eq!(poll_ready(store.read_instrument_manifest(&missing)), Err(AssetStoreError::Missing));
    assert_eq!(poll_ready(store.read_instrument_file(&key, "samples/missing.wav")), Err(AssetStoreError::Missing));
    assert_eq!(poll_ready(store.read_reverb_ir(&missing)), Err(AssetStoreError::Missing));

    for &bad in INVALID_KEYS {
        let bad_key = AssetKey::new(Str::copy_str(bad));
        assert_eq!(
            poll_ready(store.read_instrument_manifest(&bad_key)),
            Err(AssetStoreError::InvalidKey),
            "manifest must reject invalid key {bad:?}"
        );
        assert_eq!(
            poll_ready(store.read_instrument_file(&bad_key, "samples/c4.wav")),
            Err(AssetStoreError::InvalidKey),
            "file read must reject invalid asset key {bad:?}"
        );
        assert_eq!(
            poll_ready(store.read_instrument_file(&key, bad)),
            Err(AssetStoreError::InvalidKey),
            "file read must reject invalid relative path {bad:?}"
        );
        assert_eq!(
            poll_ready(store.read_reverb_ir(&bad_key)),
            Err(AssetStoreError::InvalidKey),
            "reverb read must reject invalid key {bad:?}"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub struct TempAssetDir {
    path: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl TempAssetDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture creates a unique temporary asset directory on disk")]
    pub fn create(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = process::id();
        let path = env::temp_dir().join(format!("aethereal-audio-{tag}-{pid}-{serial}"));
        fs::create_dir_all(&path).expect("temporary asset directory creates cleanly");

        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "test fixture writes SFZ and WAV files inside its temporary directory"
    )]
    pub fn write_file(&self, relative: &str, bytes: &[u8]) {
        let full = self.path.join(relative);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("parent directory creates cleanly");
        }
        fs::write(&full, bytes).expect("fixture file writes cleanly");
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for TempAssetDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture removes its temporary asset directory on drop")]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fs_audio_asset_store_loads_both_layouts_and_blocks_path_traversal() {
    // Catches broken directory/file fallback resolution or path-traversal escapes outside the asset store root.
    let dir = TempAssetDir::create("fs-store");
    dir.write_file("secret.txt", b"outside-instruments");

    // Directory layout: <root>/instruments/piano/grand/instrument.sfz + samples/c4.wav
    dir.write_file("instruments/piano/grand/instrument.sfz", b"<region> sample=samples/c4.wav");
    dir.write_file("instruments/piano/grand/samples/c4.wav", b"DIR_WAV");

    // Flat .sfz layout: <root>/instruments/upright.sfz + samples/a4.wav
    dir.write_file("instruments/upright.sfz", b"<region> sample=samples/a4.wav");
    dir.write_file("instruments/samples/a4.wav", b"FLAT_WAV");

    // Reverb file layout (<root>/reverbs/hall.wav) and directory layout (<root>/reverbs/studio/room/ir.wav)
    dir.write_file("reverbs/hall.wav", b"HALL_IR");
    dir.write_file("reverbs/studio/room/ir.wav", b"ROOM_IR");

    let store = FsAudioAssetStore::new(dir.path());
    assert_eq!(store.root(), dir.path());

    let grand = AssetKey::new(text!("piano/grand"));
    assert_eq!(poll_ready(store.read_instrument_manifest(&grand)), Ok(b"<region> sample=samples/c4.wav".to_vec()));
    assert_eq!(poll_ready(store.read_instrument_file(&grand, "samples/c4.wav")), Ok(b"DIR_WAV".to_vec()));

    let upright = AssetKey::new(text!("upright"));
    assert_eq!(poll_ready(store.read_instrument_manifest(&upright)), Ok(b"<region> sample=samples/a4.wav".to_vec()));
    assert_eq!(poll_ready(store.read_instrument_file(&upright, "samples/a4.wav")), Ok(b"FLAT_WAV".to_vec()));

    let hall = AssetKey::new(text!("hall"));
    let room = AssetKey::new(text!("studio/room"));
    assert_eq!(poll_ready(store.read_reverb_ir(&hall)), Ok(b"HALL_IR".to_vec()));
    assert_eq!(poll_ready(store.read_reverb_ir(&room)), Ok(b"ROOM_IR".to_vec()));

    // Missing assets return AssetStoreError::Missing.
    let missing = AssetKey::new(text!("piano/missing"));
    assert_eq!(poll_ready(store.read_instrument_manifest(&missing)), Err(AssetStoreError::Missing));
    assert_eq!(poll_ready(store.read_instrument_file(&grand, "samples/nope.wav")), Err(AssetStoreError::Missing));
    assert_eq!(poll_ready(store.read_reverb_ir(&missing)), Err(AssetStoreError::Missing));

    // Traversal and invalid keys return AssetStoreError::InvalidKey even when a file exists at the parent.
    for &bad in INVALID_KEYS {
        let bad_key = AssetKey::new(Str::copy_str(bad));
        assert_eq!(
            poll_ready(store.read_instrument_manifest(&bad_key)),
            Err(AssetStoreError::InvalidKey),
            "fs manifest must reject {bad:?}"
        );
        assert_eq!(
            poll_ready(store.read_instrument_file(&grand, bad)),
            Err(AssetStoreError::InvalidKey),
            "fs sample file must reject {bad:?}"
        );
        assert_eq!(
            poll_ready(store.read_reverb_ir(&bad_key)),
            Err(AssetStoreError::InvalidKey),
            "fs reverb IR must reject {bad:?}"
        );
    }
}
