//! What the browser reads and writes files with: the program's assets and guest modules fetched relative to the page,
//! whole or a range at a time, or stated by a `HEAD` request, the modules listed from a manifest beside them, and its
//! saves in the origin private file system, listed by walking it (ADR-0032, ADR-0039, ADR-0054).

use super::FileUrls;
use aethereal_actor::WallTime;
use aethereal_data::FilePath;
use aethereal_files::{ByteRange, FileEntry, FileStat, Manifest, Mount, UsageStat};
use js_sys::{AsyncIterator, Date, IteratorNext, Promise, Reflect, Uint8Array};
use std::cell::RefCell;
use std::collections::HashMap;
use std::iter;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, Blob, DomException, File, FileSystemCreateWritableOptions, FileSystemDirectoryHandle,
    FileSystemFileHandle, FileSystemGetDirectoryOptions, FileSystemGetFileOptions, FileSystemHandle,
    FileSystemWritableFileStream, Headers, RequestInit, Response, StorageManager,
};

/// The directory of the origin private file system the program's saves are in, so each mount written there has a
/// directory of its own.
const SAVES: &str = "save";

/// The directory of the origin private file system the program's cache is in, beside the saves', so a cache is
/// evicted or cleared without touching a save.
const CACHE: &str = "cache";

/// The number of the next `Fetching` made, which keys its staged writes apart from another's. An atomic, as it is a
/// static, which a page with threads could reach from any of them; it only numbers.
static NEXT_FETCHING: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Each staged write open, by the number of the `Fetching` that opened it and the number `Files` gave it. A
    /// writable stream is a value of the page's thread and cannot cross to another, so it is kept on the thread that
    /// opened it, which polls every job of the page's runner, rather than in the `Fetching`, which is a service, and so
    /// may be shared between threads.
    static STAGED: RefCell<HashMap<(u64, u64), StagedStream>> = RefCell::default();
}

/// A staged write open: the writable stream its parts are written to, the directory its file is in, and the file's
/// name in it.
struct StagedStream {
    stream: FileSystemWritableFileStream,
    directory: FileSystemDirectoryHandle,
    name: String,
    /// Whether the file was made as the staged write was opened, so is removed again when it is discarded: the
    /// origin private file system makes a file to open a writable stream on it.
    made: bool,
}

impl StagedStream {
    /// Aborts the stream, which leaves its file as it was, and removes the file when the staged write made it.
    async fn discard(self) -> Result<(), Refused> {
        // What the abort answers changes nothing of the file.
        let _ = JsFuture::from(self.stream.abort()).await;
        self.unmake().await
    }

    /// Removes the file when the staged write made it, as it was missing before.
    async fn unmake(&self) -> Result<(), Refused> {
        if self.made {
            JsFuture::from(self.directory.remove_entry(&self.name)).await.map_err(|error| refused(&error))?;
        }

        Ok(())
    }
}

/// The mounts as a page reaches them (ADR-0032, ADR-0039, ADR-0054): each asset and module fetched from beneath its
/// URL, the modules listed from the [`Manifest`] beneath theirs, and each save and each file of the cache read,
/// written, and removed in the origin private file system, in a directory for each. A writable stream there replaces a
/// file whole as it is closed, or, keeping its data, appends to it. A staged write is one writable stream, written part
/// by part and closed as it is committed.
///
/// It is the service the [`BrowserMount`](super::BrowserMount)'s jobs reach the page through, and private to the mount:
/// each of its futures is a promise the page's event loop drives, so a job holds it and no turn does. The mount has
/// refused what is not allowed before a job asks it. Dropping it aborts each staged write it holds open.
pub struct Fetching {
    /// The URL of the program's assets, with no `/` at its end.
    assets: String,
    /// The URL of the program's guest modules, with no `/` at its end.
    code: String,
    /// The engine's budget for blobs, which a range asking more is refused past before it is fetched.
    most_bytes: usize,
    /// The number its staged writes are kept under.
    staging: u64,
}

impl Fetching {
    /// Fetches from beneath the URLs `urls` names, refusing a range asking more than `most_bytes`.
    pub fn new(urls: &FileUrls, most_bytes: usize) -> Self {
        Self {
            assets: String::from(urls.assets.trim_end_matches('/')),
            code: String::from(urls.code.trim_end_matches('/')),
            most_bytes,
            staging: NEXT_FETCHING.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The staged write `number` it holds open, taken out: none when it holds none.
    fn take_staged(&self, number: u64) -> Option<StagedStream> {
        STAGED.with_borrow_mut(|staged| staged.remove(&(self.staging, number)))
    }

    /// The stream of the staged write `number` it holds open: none when it holds none.
    fn stream(&self, number: u64) -> Option<FileSystemWritableFileStream> {
        STAGED.with_borrow(|staged| staged.get(&(self.staging, number)).map(|open| open.stream.clone()))
    }
}

/// Aborts each staged write it holds open, which no commit or discard will now come for.
impl Drop for Fetching {
    fn drop(&mut self) {
        let open: Vec<StagedStream> = STAGED.with_borrow_mut(|staged| {
            staged.extract_if(|(staging, _), _| *staging == self.staging).map(|(_, open)| open).collect()
        });
        for staged in open {
            // The page's event loop drives each abort on, though no one waits on it.
            wasm_bindgen_futures::spawn_local(async move {
                let _ = staged.discard().await;
            });
        }
    }
}

/// Where the files of a mount are.
enum Place<'a> {
    /// Beneath a URL the page fetches from.
    Page(&'a str),
    /// In a directory of the origin private file system.
    Origin(&'static str),
}

impl Fetching {
    /// Where the files of `mount` are: unavailable for a mount that is not one of the four.
    fn place(&self, mount: &Mount) -> Result<Place<'_>, Refused> {
        let places = [
            (Mount::assets(), Place::Page(&self.assets)),
            (Mount::code(), Place::Page(&self.code)),
            (Mount::save(), Place::Origin(SAVES)),
            (Mount::cache(), Place::Origin(CACHE)),
        ];

        places.into_iter().find(|(named, _)| named == mount).map(|(_, place)| place).ok_or(Refused::Unavailable)
    }

    /// The directory of the origin private file system `mount` is written in: failed for one that is fetched, which the
    /// mount's actor refuses before it is asked of the page.
    fn written_in(&self, mount: &Mount) -> Result<&'static str, Refused> {
        match self.place(mount)? {
            Place::Origin(root) => Ok(root),
            Place::Page(_) => Err(Refused::Failed),
        }
    }

    /// The whole of the file at `path` in `mount`.
    pub async fn read(&self, mount: &Mount, path: &FilePath) -> Result<Uint8Array, Refused> {
        match self.place(mount)? {
            Place::Page(url) => fetch(format!("{url}/{path}")).await,
            Place::Origin(root) => read_saved(root, path).await,
        }
    }

    /// The bytes of `range` of the file at `path` in `mount`, and how many the whole file holds: failed, and
    /// nothing fetched, for a range asking more than the engine's budget for blobs.
    pub async fn read_range(
        &self,
        mount: &Mount,
        path: &FilePath,
        range: ByteRange,
    ) -> Result<(Uint8Array, u64), Refused> {
        if range.is_over(self.most_bytes) {
            return Err(Refused::Failed);
        }

        match self.place(mount)? {
            Place::Page(url) => fetch_range(format!("{url}/{path}"), range).await,
            Place::Origin(root) => read_saved_range(root, path, range).await,
        }
    }

    /// What the file at `path` in `mount` is, without reading it.
    pub async fn stat(&self, mount: &Mount, path: &FilePath) -> Result<FileStat, Refused> {
        match self.place(mount)? {
            Place::Page(url) => stat_fetched(format!("{url}/{path}")).await,
            Place::Origin(root) => stat_saved(root, path).await,
        }
    }

    /// Writes `bytes` as the whole of the file at `path` in `mount`.
    pub async fn write(&self, mount: &Mount, path: &FilePath, bytes: &[u8]) -> Result<(), Refused> {
        write_saved(self.written_in(mount)?, path, bytes).await
    }

    /// Writes `bytes` after what the file at `path` in `mount` holds.
    pub async fn append(&self, mount: &Mount, path: &FilePath, bytes: &[u8]) -> Result<(), Refused> {
        append_saved(self.written_in(mount)?, path, bytes).await
    }

    /// Removes the file at `path` in `mount`.
    pub async fn remove(&self, mount: &Mount, path: &FilePath) -> Result<(), Refused> {
        remove_saved(self.written_in(mount)?, path).await
    }

    /// Opens the staged write `number` of the file at `path` in `mount`, and holds it open.
    pub async fn open_staged(&self, number: u64, mount: &Mount, path: &FilePath) -> Result<(), Refused> {
        let opened = open_staged(self.written_in(mount)?, path).await?;
        STAGED.with_borrow_mut(|staged| staged.insert((self.staging, number), opened));

        Ok(())
    }

    /// Writes `bytes` after what the staged write `number` holds: one that failed is aborted, and holds nothing more.
    pub async fn write_staged(&self, number: u64, bytes: &[u8]) -> Result<(), Refused> {
        let stream = self.stream(number).ok_or(Refused::Failed)?;
        let written = match stream.write_with_u8_array(bytes) {
            Ok(writing) => JsFuture::from(writing).await.map(drop),
            Err(error) => Err(error),
        };
        // A part that failed may have left some of its bytes in the stream, so the staged write is aborted.
        if written.is_err() {
            if let Some(open) = self.take_staged(number) {
                let _ = open.discard().await;
            }
            return Err(Refused::Failed);
        }

        Ok(())
    }

    /// Lands what the staged write `number` holds as the whole file.
    pub async fn commit_staged(&self, number: u64) -> Result<(), Refused> {
        let open = self.take_staged(number).ok_or(Refused::Failed)?;
        let closed = JsFuture::from(open.stream.close()).await;
        if let Err(error) = closed {
            // A stream that did not close left its file as it was.
            let _ = open.unmake().await;
            return Err(refused(&error));
        }

        Ok(())
    }

    /// Lets go of what the staged write `number` holds: done already when it is not open.
    pub async fn discard_staged(&self, number: u64) -> Result<(), Refused> {
        let Some(open) = self.take_staged(number) else {
            return Ok(());
        };

        open.discard().await
    }

    /// The paths of the files of `mount`, as the manifest beneath its URL lists them: missing when the server
    /// answers it is not found, as a page built with no code has none, and failed for a mount that is not fetched.
    pub async fn list(&self, mount: &Mount) -> Result<Vec<FilePath>, Refused> {
        let Place::Page(url) = self.place(mount)? else {
            return Err(Refused::Failed);
        };
        let array = fetch(format!("{url}/{}", Manifest::PATH)).await?;

        Manifest::read(&array.to_vec()).map(Manifest::into_paths).map_err(|_| Refused::Failed)
    }

    /// Every file of `mount` beneath `prefix`, or all of them with none.
    pub async fn list_entries(&self, mount: &Mount, prefix: Option<&FilePath>) -> Result<Vec<FileEntry>, Refused> {
        list_saved(self.written_in(mount)?, prefix).await
    }

    /// How many files and bytes `mount` holds beneath `prefix`, or in all of it with none.
    pub async fn stat_usage(&self, mount: &Mount, prefix: Option<&FilePath>) -> Result<UsageStat, Refused> {
        stat_usage_saved(self.written_in(mount)?, prefix).await
    }
}

/// Aborts an in-flight `fetch` if its future is dropped before completing, as when the job running it is stopped
/// (ADR-0018).
struct FetchGuard {
    controller: AbortController,
    completed: bool,
}

impl Drop for FetchGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.controller.abort();
        }
    }
}

/// A fetch the server has answered, whose body is still to be read: dropping it before then aborts it.
struct Fetched {
    response: Response,
    guard: FetchGuard,
}

impl Fetched {
    /// The fetch of `url` by `method` with `headers`, once the server has answered it: failed when it cannot be made.
    async fn of(url: &str, method: &str, headers: Option<&Headers>) -> Result<Self, Refused> {
        let window = web_sys::window().ok_or(Refused::Unavailable)?;
        let controller = AbortController::new().map_err(|_| Refused::Failed)?;
        let init = RequestInit::new();
        init.set_method(method);
        init.set_signal(Some(&controller.signal()));
        if let Some(headers) = headers {
            init.set_headers(headers);
        }
        let guard = FetchGuard { controller, completed: false };
        let answered = JsFuture::from(window.fetch_with_str_and_init(url, &init)).await.map_err(|_| Refused::Failed)?;
        let response: Response = answered.dyn_into().map_err(|_| Refused::Failed)?;

        Ok(Self { response, guard })
    }

    /// The status the server answered.
    fn status(&self) -> u16 {
        self.response.status()
    }

    /// Whether the server answered it succeeded, any status of `200` to `299`.
    fn is_success(&self) -> bool {
        self.response.ok()
    }

    /// The header `name` the server answered, when it answered one the page may read.
    fn header(&self, name: &str) -> Option<String> {
        self.response.headers().get(name).ok().flatten()
    }

    /// Its body, read whole.
    async fn body(mut self) -> Result<Uint8Array, Refused> {
        let body = self.response.array_buffer().map_err(|_| Refused::Failed)?;
        let buffer = JsFuture::from(body).await.map_err(|_| Refused::Failed)?;
        self.guard.completed = true;

        Ok(Uint8Array::new(&buffer))
    }
}

/// The bytes at `url`: missing when the server answers it is not found, and failed when the fetch cannot be made or
/// the server answers anything else but success. Dropping the future aborts the in-flight fetch.
async fn fetch(url: String) -> Result<Uint8Array, Refused> {
    let fetched = Fetched::of(&url, "GET", None).await?;
    if fetched.status() == 404 {
        return Err(Refused::Missing);
    }
    if !fetched.is_success() {
        return Err(Refused::Failed);
    }

    fetched.body().await
}

/// How many bytes the file at `url` holds, and when it last changed, as the server answers a `HEAD` request for it,
/// which fetches no body: missing when the server answers it is not found, and failed when the fetch cannot be made,
/// the server answers anything else but success, or its answer has no `Content-Length` to say the file's size. Its
/// time of change is the `Last-Modified` it answers, none when it answers none or one that is no date. Dropping the
/// future aborts the fetch.
async fn stat_fetched(url: String) -> Result<FileStat, Refused> {
    let fetched = Fetched::of(&url, "HEAD", None).await?;
    if fetched.status() == 404 {
        return Err(Refused::Missing);
    }
    if !fetched.is_success() {
        return Err(Refused::Failed);
    }
    let bytes =
        fetched.header("Content-Length").and_then(|length| length.trim().parse().ok()).ok_or(Refused::Failed)?;
    let modified = fetched.header("Last-Modified").as_deref().and_then(http_date);
    // A `HEAD` answer has no body to read, so the fetch is done, and dropping it aborts nothing.

    Ok(FileStat::Found { bytes, modified })
}

/// The wall time `date`, an HTTP date such as a `Last-Modified` header holds, says: none when it is no date, or one
/// before the Unix epoch.
fn http_date(date: &str) -> Option<WallTime> {
    let millis = Date::parse(date);
    if !millis.is_finite() || millis < 0.0 {
        return None;
    }

    Some(wall_time_from_millis(millis))
}

/// The wall time `millis`, milliseconds since the Unix epoch as a page's dates count them, says, cut to whole
/// milliseconds. It is finite and not negative.
fn wall_time_from_millis(millis: f64) -> WallTime {
    // A page's date is a whole number of milliseconds within ±8.64e15, which a `u64` holds exactly.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a date is whole and not negative")]
    let millis = millis as u64;

    WallTime::from_millis(millis)
}

/// The bytes of `range` of the file at `url`, and how many the whole file holds, fetched with a `Range` header. The
/// server answers a range it serves `206 Partial Content`, its `Content-Range` saying where it begins and the file's
/// total; one that begins past the file's end `416 Range Not Satisfiable`, its `Content-Range` saying the total, which
/// reads no bytes; and, when it serves no ranges, `200 OK` with the whole file, whose range is cut from it. A range of
/// no bytes cannot be spelled in a header, so it asks for one and reads none. Dropping the future aborts the fetch.
async fn fetch_range(url: String, range: ByteRange) -> Result<(Uint8Array, u64), Refused> {
    let last = range.offset.saturating_add(range.bytes.max(1) - 1);
    let headers = Headers::new().map_err(|_| Refused::Failed)?;
    headers.set("Range", &format!("bytes={}-{last}", range.offset)).map_err(|_| Refused::Failed)?;
    let fetched = Fetched::of(&url, "GET", Some(&headers)).await?;
    match fetched.status() {
        404 => Err(Refused::Missing),
        416 => {
            let total_bytes = fetched.header("Content-Range").as_deref().and_then(unsatisfied_total);
            total_bytes.map(|total_bytes| (Uint8Array::new_with_length(0), total_bytes)).ok_or(Refused::Failed)
        }
        206 => {
            let served = fetched.header("Content-Range").as_deref().and_then(served_range).ok_or(Refused::Failed)?;
            // A server may serve less than was asked, never another place.
            if served.start != range.offset {
                return Err(Refused::Failed);
            }
            let within = range.within(served.total_bytes);
            let array = fetched.body().await?;
            Ok((cut(&array, 0..within.end - within.start)?, served.total_bytes))
        }
        200 => {
            let array = fetched.body().await?;
            let total_bytes = u64::from(array.length());
            Ok((cut(&array, range.within(total_bytes))?, total_bytes))
        }
        _ => Err(Refused::Failed),
    }
}

/// What a `206 Partial Content`'s `Content-Range` says: where the bytes served begin, and how many the whole file
/// holds.
struct Served {
    start: u64,
    total_bytes: u64,
}

/// What `header`, a `206 Partial Content`'s `Content-Range`, `bytes <first>-<last>/<total>`, says: none when it is not
/// one, or its total is unknown, `*`, which leaves an asker no way to know where the file ends.
fn served_range(header: &str) -> Option<Served> {
    let (span, total) = header.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (first, _) = span.split_once('-')?;

    Some(Served { start: first.trim().parse().ok()?, total_bytes: total.trim().parse().ok()? })
}

/// The total a `416 Range Not Satisfiable`'s `Content-Range`, `bytes */<total>`, says the file holds.
fn unsatisfied_total(header: &str) -> Option<u64> {
    header.trim().strip_prefix("bytes */")?.trim().parse().ok()
}

/// The bytes of `array` `within` names, cut back to its end: a view of the same buffer, copied out once it is filled.
fn cut(array: &Uint8Array, within: Range<u64>) -> Result<Uint8Array, Refused> {
    let length = u64::from(array.length());
    let start = u32::try_from(within.start.min(length)).map_err(|_| Refused::Failed)?;
    let end = u32::try_from(within.end.min(length)).map_err(|_| Refused::Failed)?;

    Ok(array.subarray(start, end))
}

/// Why the page did not do what was asked, as what the server answered, or the exception a promise rejected with, says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Nothing is at a path, or a file is where a directory was asked for, or a directory where a file was.
    Missing,
    /// The browser gives this page no storage, as a private window or a sandboxed frame may.
    Unavailable,
    /// Anything else.
    Failed,
}

/// Why `error`, a promise's rejection, refused.
fn refused(error: &JsValue) -> Refused {
    let name = error.dyn_ref::<DomException>().map(DomException::name);
    match name.as_deref() {
        Some("NotFoundError" | "TypeMismatchError") => Refused::Missing,
        Some("SecurityError" | "NotAllowedError") => Refused::Unavailable,
        _ => Refused::Failed,
    }
}

/// What `promise` resolves to, as a `T`.
async fn resolved<T: JsCast>(promise: Promise) -> Result<T, Refused> {
    let value = JsFuture::from(promise).await.map_err(|error| refused(&error))?;

    value.dyn_into().map_err(|_| Refused::Failed)
}

/// The page's origin private file system root, probed before calling so an insecure context or a browser without
/// `navigator.storage` or `getDirectory` answers [`Refused::Unavailable`] rather than throwing.
async fn storage_root() -> Result<FileSystemDirectoryHandle, Refused> {
    let window = web_sys::window().ok_or(Refused::Unavailable)?;
    let navigator = window.navigator();
    let storage = Reflect::get(&navigator, &JsValue::from_str("storage"))
        .ok()
        .and_then(|value| value.dyn_into::<StorageManager>().ok())
        .ok_or(Refused::Unavailable)?;
    let has_directory =
        Reflect::get(&storage, &JsValue::from_str("getDirectory")).ok().is_some_and(|value| value.is_function());
    if !has_directory {
        return Err(Refused::Unavailable);
    }

    resolved(storage.get_directory()).await
}

/// Checks that `handle` exposes `createWritable` before calling it, so browsers that expose origin private file system
/// reads without main-thread writable streams answer [`Refused::Unavailable`] rather than throwing.
fn check_writable(handle: &FileSystemFileHandle) -> Result<(), Refused> {
    let has_writable =
        Reflect::get(handle, &JsValue::from_str("createWritable")).ok().is_some_and(|value| value.is_function());
    if !has_writable {
        return Err(Refused::Unavailable);
    }

    Ok(())
}

/// The directory the file at `path` of the mount written in `root`, [`SAVES`] or [`CACHE`], is in, each directory
/// on the way made when `make` says so, and the file's name in it.
async fn directory_of<'a>(
    root: &str,
    path: &'a FilePath,
    make: bool,
) -> Result<(FileSystemDirectoryHandle, &'a str), Refused> {
    let options = FileSystemGetDirectoryOptions::new();
    options.set_create(make);
    let (folders, name) = path.as_str().rsplit_once('/').unwrap_or(("", path.as_str()));
    let mut directory = storage_root().await?;
    for folder in iter::once(root).chain(folders.split('/').filter(|folder| !folder.is_empty())) {
        directory = resolved(directory.get_directory_handle_with_options(folder, &options)).await?;
    }

    Ok((directory, name))
}

/// The whole of the file at `path` of the mount written in `root`.
async fn read_saved(root: &str, path: &FilePath) -> Result<Uint8Array, Refused> {
    let (directory, name) = directory_of(root, path, false).await?;
    let handle: FileSystemFileHandle = resolved(directory.get_file_handle(name)).await?;
    let file: File = resolved(handle.get_file()).await?;
    let buffer = JsFuture::from(file.array_buffer()).await.map_err(|_| Refused::Failed)?;

    Ok(Uint8Array::new(&buffer))
}

/// How many bytes the file at `path` of the mount written in `root` holds, and when it last changed, as its file
/// says, without reading it. A directory of that name is missing, as a read of it is.
async fn stat_saved(root: &str, path: &FilePath) -> Result<FileStat, Refused> {
    let (directory, name) = directory_of(root, path, false).await?;
    let handle: FileSystemFileHandle = resolved(directory.get_file_handle(name)).await?;
    let file: File = resolved(handle.get_file()).await?;
    // A file's size is a whole number of bytes, far below where an `f64` stops counting each one.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a size is a whole, positive number")]
    let bytes = file.size() as u64;
    // A file's time of change is a page's date, which is finite; one before the epoch is the epoch.
    let modified = wall_time_from_millis(file.last_modified().max(0.0));

    Ok(FileStat::Found { bytes, modified: Some(modified) })
}

/// The bytes of `range` of the file at `path` of the mount written in `root`, a slice of its file, and how many the
/// whole file holds.
async fn read_saved_range(root: &str, path: &FilePath, range: ByteRange) -> Result<(Uint8Array, u64), Refused> {
    let (directory, name) = directory_of(root, path, false).await?;
    let handle: FileSystemFileHandle = resolved(directory.get_file_handle(name)).await?;
    let file: File = resolved(handle.get_file()).await?;
    // A file's size is a whole number of bytes, far below where an `f64` stops counting each one.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a size is a whole, positive number")]
    let total_bytes = file.size() as u64;
    let within = range.within(total_bytes);
    // Its ends are at most the file's size, which an `f64` holds exactly.
    #[expect(clippy::cast_precision_loss, reason = "each end is at most a file's size")]
    let slice: Blob =
        file.slice_with_f64_and_f64(within.start as f64, within.end as f64).map_err(|_| Refused::Failed)?;
    let buffer = JsFuture::from(slice.array_buffer()).await.map_err(|_| Refused::Failed)?;

    Ok((Uint8Array::new(&buffer), total_bytes))
}

/// Writes `bytes` as the whole of the file at `path` of the mount written in `root`, making the directories it
/// names. The writable stream writes beside the file and replaces it as it is closed, so a reader never sees half of
/// it; one that could not be written is aborted, and the file is left as it was.
async fn write_saved(root: &str, path: &FilePath, bytes: &[u8]) -> Result<(), Refused> {
    let (directory, name) = directory_of(root, path, true).await?;
    let options = FileSystemGetFileOptions::new();
    options.set_create(true);
    let handle: FileSystemFileHandle = resolved(directory.get_file_handle_with_options(name, &options)).await?;
    check_writable(&handle)?;
    let stream: FileSystemWritableFileStream = resolved(handle.create_writable()).await?;
    let writing = stream.write_with_u8_array(bytes).map_err(|error| refused(&error))?;
    let written = JsFuture::from(writing).await;
    if written.is_err() {
        // The stream's file is left as it was; what the abort answers changes nothing of it.
        let _ = JsFuture::from(stream.abort()).await;
        return Err(Refused::Failed);
    }
    JsFuture::from(stream.close()).await.map_err(|error| refused(&error))?;

    Ok(())
}

/// Opens a writable stream on the file at `path` of the mount written in `root`, making the directories it names,
/// and the file when it is missing.
async fn open_staged(root: &str, path: &FilePath) -> Result<StagedStream, Refused> {
    let (directory, name) = directory_of(root, path, true).await?;
    let found: Result<FileSystemFileHandle, Refused> = resolved(directory.get_file_handle(name)).await;
    let (handle, made) = match found {
        Ok(handle) => (handle, false),
        Err(Refused::Missing) => {
            let options = FileSystemGetFileOptions::new();
            options.set_create(true);
            (resolved(directory.get_file_handle_with_options(name, &options)).await?, true)
        }
        Err(refused) => return Err(refused),
    };
    let name = String::from(name);
    let writable = match check_writable(&handle) {
        Ok(()) => resolved::<FileSystemWritableFileStream>(handle.create_writable()).await,
        Err(refused) => Err(refused),
    };
    let stream = match writable {
        Ok(stream) => stream,
        Err(refused) => {
            // A file made for a stream that never opened is removed again; what the removal answers changes nothing.
            if made {
                let _ = JsFuture::from(directory.remove_entry(&name)).await;
            }
            return Err(refused);
        }
    };

    Ok(StagedStream { stream, directory, name, made })
}

/// Appends `bytes` after what the file at `path` of the mount written in `root` holds, making it and the
/// directories it names when they are missing. The writable stream keeps the file's data, is moved to its end, and
/// lands what it wrote as it is closed; one that could not be written is aborted, and the file is left as it was.
async fn append_saved(root: &str, path: &FilePath, bytes: &[u8]) -> Result<(), Refused> {
    let (directory, name) = directory_of(root, path, true).await?;
    let options = FileSystemGetFileOptions::new();
    options.set_create(true);
    let handle: FileSystemFileHandle = resolved(directory.get_file_handle_with_options(name, &options)).await?;
    let file: File = resolved(handle.get_file()).await?;
    check_writable(&handle)?;
    let keeping = FileSystemCreateWritableOptions::new();
    keeping.set_keep_existing_data(true);
    let stream: FileSystemWritableFileStream = resolved(handle.create_writable_with_options(&keeping)).await?;
    let seeking = stream.seek_with_f64(file.size()).map_err(|error| refused(&error))?;
    landed(&stream, seeking).await?;
    let writing = stream.write_with_u8_array(bytes).map_err(|error| refused(&error))?;
    landed(&stream, writing).await?;
    JsFuture::from(stream.close()).await.map_err(|error| refused(&error))?;

    Ok(())
}

/// Removes the file at `path` of the mount written in `root`. Its handle is found first, so a directory of that
/// name is missing, as a read of it is, and never removed; the directories its path names are left as they are.
async fn remove_saved(root: &str, path: &FilePath) -> Result<(), Refused> {
    let (directory, name) = directory_of(root, path, false).await?;
    let _: FileSystemFileHandle = resolved(directory.get_file_handle(name)).await?;
    JsFuture::from(directory.remove_entry(name)).await.map_err(|error| refused(&error))?;

    Ok(())
}

/// Every file of the mount written in `root` beneath the directory `prefix` names, or beneath its root with none,
/// however deep, walked with a stack of the directories still to read rather than by recursion. Each name is taken by
/// [`FileEntry::path_of`], so a hidden one, or one no path spells, is left out, and a directory so named is not walked.
/// A file or a directory removed while it is walked is left out. No directory of the mount yet, or a prefix naming
/// nothing or a file, is missing.
async fn list_saved(root: &str, prefix: Option<&FilePath>) -> Result<Vec<FileEntry>, Refused> {
    let folders = prefix.map(FilePath::as_str).into_iter().flat_map(|prefix| prefix.split('/'));
    let mut start = storage_root().await?;
    for folder in iter::once(root).chain(folders) {
        start = resolved(start.get_directory_handle(folder)).await?;
    }
    let mut entries = Vec::new();
    let mut directories = vec![(start, prefix.cloned())];
    while let Some((directory, at)) = directories.pop() {
        let handles = directory.values();
        loop {
            let next = match next_of(&handles).await {
                Ok(next) => next,
                // Removed since it was found: nothing beneath it is there to list.
                Err(Refused::Missing) => break,
                Err(refused) => return Err(refused),
            };
            if next.done() {
                break;
            }
            let Ok(handle) = next.value().dyn_into::<FileSystemHandle>() else {
                continue;
            };
            let Some(path) = FileEntry::path_of(at.as_ref(), &handle.name()) else {
                continue;
            };
            if let Some(found) = handle.dyn_ref::<FileSystemDirectoryHandle>() {
                directories.push((found.clone(), Some(path)));
                continue;
            }
            let Some(found) = handle.dyn_ref::<FileSystemFileHandle>() else {
                continue;
            };
            match entry_of(found, path).await {
                Ok(entry) => entries.push(entry),
                // Removed since it was found.
                Err(Refused::Missing) => {}
                Err(refused) => return Err(refused),
            }
        }
    }

    Ok(FileEntry::in_order(entries))
}

/// The next of `handles`, a directory's entries, as its iterator resolves it.
async fn next_of(handles: &AsyncIterator) -> Result<IteratorNext, Refused> {
    let promise = handles.next().map_err(|error| refused(&error))?;
    let next = JsFuture::from(promise).await.map_err(|error| refused(&error))?;

    Ok(next.unchecked_into())
}

/// The entry of the file `handle` is, at `path`: its size, and when it was last written.
async fn entry_of(handle: &FileSystemFileHandle, path: FilePath) -> Result<FileEntry, Refused> {
    let file: File = resolved(handle.get_file()).await?;
    // A size and a time are whole numbers far below where an `f64` stops counting each one; a time before the epoch is
    // cast to the epoch.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "each is a whole, positive number")]
    let (bytes, millis) = (file.size() as u64, file.last_modified() as u64);

    Ok(FileEntry { path, bytes, modified: WallTime::from_millis(millis) })
}

/// How many files and total bytes lie beneath `prefix` in the origin private file system directory `root`, or beneath
/// `root` with none, walked with an explicit stack rather than recursion. Unlike [`list_saved`], every file handle is
/// counted (including hidden names and names no [`FilePath`] spells) and no entry vector is allocated.
async fn stat_usage_saved(root: &str, prefix: Option<&FilePath>) -> Result<UsageStat, Refused> {
    let folders = prefix.map(FilePath::as_str).into_iter().flat_map(|prefix| prefix.split('/'));
    let mut start = storage_root().await?;
    for folder in iter::once(root).chain(folders) {
        start = resolved(start.get_directory_handle(folder)).await?;
    }

    let mut files = 0_u64;
    let mut bytes = 0_u64;
    let mut directories = vec![start];
    while let Some(directory) = directories.pop() {
        let handles = directory.values();
        loop {
            let next = match next_of(&handles).await {
                Ok(next) => next,
                // Removed since it was found: nothing beneath it is there to count.
                Err(Refused::Missing) => break,
                Err(refused) => return Err(refused),
            };
            if next.done() {
                break;
            }
            let Ok(handle) = next.value().dyn_into::<FileSystemHandle>() else {
                continue;
            };
            if let Some(found) = handle.dyn_ref::<FileSystemDirectoryHandle>() {
                directories.push(found.clone());
                continue;
            }
            let Some(found) = handle.dyn_ref::<FileSystemFileHandle>() else {
                continue;
            };
            match file_bytes(found).await {
                Ok(size) => {
                    files = files.saturating_add(1);
                    bytes = bytes.saturating_add(size);
                }
                // Removed since it was found.
                Err(Refused::Missing) => {}
                Err(refused) => return Err(refused),
            }
        }
    }

    Ok(UsageStat::Found { files, bytes })
}

/// How many bytes the file `handle` holds.
async fn file_bytes(handle: &FileSystemFileHandle) -> Result<u64, Refused> {
    let file: File = resolved(handle.get_file()).await?;
    // A file's size is a whole number of bytes, far below where an `f64` stops counting each one.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a size is a whole, positive number")]
    let bytes = file.size() as u64;

    Ok(bytes)
}

/// Waits for `step`, a promise of `stream`'s; one that fails aborts the stream, which leaves its file as it was.
async fn landed(stream: &FileSystemWritableFileStream, step: Promise) -> Result<(), Refused> {
    let done = JsFuture::from(step).await;
    if done.is_err() {
        // What the abort answers changes nothing of the file.
        let _ = JsFuture::from(stream.abort()).await;
        return Err(Refused::Failed);
    }

    Ok(())
}
