//! Shared HTTP build cache for `sccache` (ADR-0057): serves `GET`, `HEAD`, and `PUT` on `/sccache/.sccache_check`,
//! `/sccache/{d0}/{d1}/{d2}/{key}`, and `/sccache/preprocessor/{d0}/{d1}/{d2}/{key}` over the hub's existing
//! bearer-authenticated `ContainerStack`, streaming request and response bodies in chunks with parallel blocking-pool
//! disk I/O behind one LRU-owning actor.

mod jobs;
mod key;
mod lru;
mod settings;
#[cfg(test)]
mod tests;

pub use key::CacheKey;
pub use settings::BuildCacheSettings;

use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Enough, Fault, Held, JobId, Later, More, Number, Open, Part, Reply, Serving,
    Sleep, Slept, Speaks, StreamKey, Streams, Taken, Turn, Unsent, actor,
};
use aethereal_data::{Bound, Plain};
use aethereal_http::stack::{
    BodyHandle, BodyLength, BodyRead, FromStack, InboundBody, OutboundBody, Request, Response, ResponseBody,
    ResponseBytes, ResponseLength, SendBody, SourceEnd, StreamedBody,
};
use aethereal_http::{Header, Method, Status};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::Caller;
use core::num::NonZeroU32;
use core::time::Duration;
use jobs::{
    ChunkRead, CommitTmp, CommittingTmp, FilesRemoved, ReadChunk, ReadingChunk, RemoveFiles, RemovingFiles, ScanDir,
    Scanned, Scanning, StatFile, Stated, Stating, TMP_DIR, TmpCommitted, TmpWritten, WriteTmp, WritingTmp,
};
use key::CHECK_KEY;
use lru::LruIndex;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

/// Number of body chunks granted ahead on streaming `PUT` uploads.
const UPLOAD_WINDOW: NonZeroU32 = NonZeroU32::new(8).expect("8 is not zero");

/// How long a streamed `GET` response waits for the HTTP stack to open its body before dropping its download state.
const OPENED_WITHIN: Duration = Duration::from_mins(1);

/// Sleep key for cleaning up a `GET` download whose stack never opened its body stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.unopened")]
pub struct Unopened {
    download: u64,
}

/// Whether a stat lookup is serving `GET` or `HEAD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum LookupKind {
    Get,
    Head,
}

/// An in-flight `GET` or `HEAD` stat lookup.
#[derive(Bound)]
struct Lookup {
    key: String,
    path: String,
    kind: LookupKind,
    held: Held<Response>,
}

/// Lifecycle of a streaming `GET` download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum DownloadPhase {
    /// Response head answered; waiting for the stack's `Open<OutboundBody>` (holding its timeout `JobId`).
    WaitingOpen(JobId),
    /// Stream open; no disk read currently in flight.
    Idle { stream: StreamKey },
    /// Stream open; waiting for a [`ReadChunk`] job to answer.
    Reading { stream: StreamKey },
}

/// One streaming `GET` response reading chunks off disk on demand.
#[derive(Bound)]
struct Download {
    path: String,
    len: u64,
    offset: u64,
    phase: DownloadPhase,
    waiting: VecDeque<Bytes>,
}

/// State of an upload's inbound HTTP body stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum UploadStream {
    Open(Number),
    Complete,
}

/// State of an upload's disk writer job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum UploadDisk {
    Idle,
    Writing,
    Committing,
}

/// One streaming `PUT` upload writing chunks sequentially to a temporary file before atomic rename.
#[derive(Bound)]
struct Upload {
    key: String,
    tmp: String,
    dst: String,
    held: Held<Response>,
    received: u64,
    written: u64,
    created: bool,
    queued: VecDeque<Bytes>,
    stream: UploadStream,
    disk: UploadDisk,
}

/// Root actor owning the hub's `/sccache` HTTP blob cache and its LRU size limit.
#[derive(Bound)]
#[kind(name = "aether.hub.build_cache")]
pub struct BuildCache {
    settings: BuildCacheSettings,
    lru: LruIndex,
    next_id: u64,
    lookups: BTreeMap<u64, Lookup>,
    downloads: BTreeMap<u64, Download>,
    uploads: BTreeMap<u64, Upload>,
    bodies: Streams<InboundBody, u64>,
    responses: Serving<OutboundBody>,
}

impl<H: Host> Bootstrap<H> for BuildCache {
    const SECTION: &'static str = "sccache";
    type Settings = BuildCacheSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: BuildCacheSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;

        Ok(())
    }
}

impl BuildCache {
    fn disk_path(&self, key: &str) -> String {
        PathBuf::from(&self.settings.dir).join(key).to_string_lossy().into_owned()
    }

    fn tmp_path(&self, upload: u64) -> String {
        PathBuf::from(&self.settings.dir).join(TMP_DIR).join(format!("upload-{upload}")).to_string_lossy().into_owned()
    }

    fn handle_key(
        &mut self,
        method: Method,
        key: String,
        body: BodyHandle,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        if self.settings.most_bytes == 0 {
            return Ok(Reply::Now(Response::empty(Status::ServiceUnavailable)));
        }
        match method {
            Method::Get => self.start_lookup(key, LookupKind::Get, turn),
            Method::Head => self.start_lookup(key, LookupKind::Head, turn),
            Method::Put => self.start_upload(key, body, turn),
            Method::Post | Method::Delete | Method::Patch | Method::Options => {
                Ok(Reply::Now(Response::empty(Status::MethodNotAllowed)))
            }
        }
    }

    fn start_lookup(
        &mut self,
        key: String,
        kind: LookupKind,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        let lookup = self.next_id;
        self.next_id += 1;
        let path = self.disk_path(&key);
        let (held, later) = turn.hold();
        self.lookups.insert(lookup, Lookup { key, path: path.clone(), kind, held });
        turn.run(&StatFile { path }, &Stating { lookup })?;

        Ok(Reply::Later(later))
    }

    fn start_upload(
        &mut self,
        key: String,
        body: BodyHandle,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        if let BodyLength::Known(len) = body.length
            && len > self.settings.most_entry_bytes
        {
            return Ok(Reply::Now(Response::empty(Status::ContentTooLarge)));
        }

        let upload = self.next_id;
        self.next_id += 1;
        let number = self.bodies.open(turn, body.reader, body.read(), upload)?;
        let (held, later) = turn.hold();
        let tmp = self.tmp_path(upload);
        let dst = self.disk_path(&key);
        self.uploads.insert(
            upload,
            Upload {
                key,
                tmp,
                dst,
                held,
                received: 0,
                written: 0,
                created: false,
                queued: VecDeque::new(),
                stream: UploadStream::Open(number),
                disk: UploadDisk::Idle,
            },
        );

        Ok(Reply::Later(later))
    }

    fn download_for_stream(&self, stream: StreamKey) -> Option<u64> {
        self.downloads.iter().find_map(|(id, download)| match download.phase {
            DownloadPhase::Idle { stream: at } | DownloadPhase::Reading { stream: at } if at == stream => Some(*id),
            DownloadPhase::WaitingOpen(_) | DownloadPhase::Idle { .. } | DownloadPhase::Reading { .. } => None,
        })
    }

    fn pump_download(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(download) = self.downloads.get_mut(&id) else {
            return Ok(());
        };
        let stream = match download.phase {
            DownloadPhase::Idle { stream } | DownloadPhase::Reading { stream } => stream,
            DownloadPhase::WaitingOpen(_) => return Ok(()),
        };
        let Some(streaming) = self.responses.get_mut(stream) else {
            self.downloads.remove(&id);
            return Ok(());
        };
        while let Some(bytes) = download.waiting.pop_front() {
            match streaming.send(turn, ResponseBytes { bytes }) {
                Ok(()) => {}
                Err(Unsent::NoCredit(unsent)) => {
                    download.waiting.push_front(unsent.bytes);
                    return Ok(());
                }
                Err(Unsent::Unwritable(error)) => {
                    self.downloads.remove(&id);
                    return Err(error.into());
                }
            }
        }
        if matches!(download.phase, DownloadPhase::Reading { .. }) {
            return Ok(());
        }
        if download.offset >= download.len {
            self.downloads.remove(&id);
            if let Some(streaming) = self.responses.take(stream) {
                streaming.finish(turn, &SourceEnd::Whole)?;
            }
            return Ok(());
        }

        let remaining = download.len - download.offset;
        let chunk_cap = u64::from(self.settings.chunk_bytes.max(1));
        let want = u32::try_from(remaining.min(chunk_cap)).unwrap_or(u32::MAX);
        let path = download.path.clone();
        let offset = download.offset;
        download.phase = DownloadPhase::Reading { stream };
        turn.run(&ReadChunk { path, offset, len: want }, &ReadingChunk { download: id })?;

        Ok(())
    }

    fn fail_download(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(download) = self.downloads.remove(&id) else {
            return Ok(());
        };
        let stream = match download.phase {
            DownloadPhase::Idle { stream } | DownloadPhase::Reading { stream } => stream,
            DownloadPhase::WaitingOpen(timer) => {
                turn.cancel(timer);
                return Ok(());
            }
        };
        if let Some(streaming) = self.responses.take(stream) {
            streaming.finish(turn, &SourceEnd::Failed)?;
        }

        Ok(())
    }

    fn pump_upload(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(upload) = self.uploads.get_mut(&id) else {
            return Ok(());
        };
        if upload.disk != UploadDisk::Idle {
            return Ok(());
        }
        if let Some(bytes) = upload.queued.pop_front() {
            let chunk_len = u64::try_from(turn.read(&bytes).len()).unwrap_or(u64::MAX);
            let create = !upload.created;
            upload.created = true;
            upload.written = upload.written.saturating_add(chunk_len);
            upload.disk = UploadDisk::Writing;
            let path = upload.tmp.clone();
            turn.run(&WriteTmp { path, create, bytes }, &WritingTmp { upload: id })?;
            return Ok(());
        }
        if upload.stream != UploadStream::Complete {
            return Ok(());
        }
        if !upload.created {
            let Ok(bytes) = turn.put(Vec::new()) else {
                return self.abort_upload(id, Status::InternalServerError, turn);
            };
            upload.created = true;
            upload.disk = UploadDisk::Writing;
            let path = upload.tmp.clone();
            turn.run(&WriteTmp { path, create: true, bytes }, &WritingTmp { upload: id })?;
            return Ok(());
        }
        upload.disk = UploadDisk::Committing;
        let tmp = upload.tmp.clone();
        let dst = upload.dst.clone();
        turn.run(&CommitTmp { tmp, dst }, &CommittingTmp { upload: id })?;

        Ok(())
    }

    fn abort_upload(&mut self, id: u64, status: Status, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(upload) = self.uploads.remove(&id) else {
            return Ok(());
        };
        if let UploadStream::Open(number) = upload.stream {
            self.bodies.stop(turn, number)?;
        }
        if upload.created {
            turn.run(&RemoveFiles { paths: vec![upload.tmp] }, &RemovingFiles)?;
        }
        turn.answer(upload.held, &Response::empty(status))?;

        Ok(())
    }

    fn evict_keys(&self, keys: Vec<String>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if keys.is_empty() {
            return Ok(());
        }
        let paths = keys.into_iter().map(|key| self.disk_path(&key)).collect();
        turn.run(&RemoveFiles { paths }, &RemovingFiles)?;

        Ok(())
    }
}

#[actor]
impl BuildCache {
    /// Starts the cache actor and scans any existing cache files on disk to seed its LRU index.
    fn begin(settings: BuildCacheSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if settings.most_bytes > 0 {
            turn.run(&ScanDir { root: settings.dir.clone() }, &Scanning)?;
        }

        Ok(Self {
            settings,
            lru: LruIndex::default(),
            next_id: 0,
            lookups: BTreeMap::new(),
            downloads: BTreeMap::new(),
            uploads: BTreeMap::new(),
            bodies: Streams::new(UPLOAD_WINDOW),
            responses: Serving::new(),
        })
    }

    /// Handles `GET`, `HEAD`, and `PUT` for `/sccache/.sccache_check`.
    #[request]
    fn check_request(
        &mut self,
        request: Request<Caller, ()>,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        self.handle_key(request.method, String::from(CHECK_KEY), request.body, turn)
    }

    /// Handles `GET`, `HEAD`, and `PUT` for `/sccache/{d0}/{d1}/{d2}/{key}` and
    /// `/sccache/preprocessor/{d0}/{d1}/{d2}/{key}`.
    #[request]
    fn object_request(
        &mut self,
        request: Request<Caller, CacheKey>,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        let key = request.captures.relative_path(&request.path);
        self.handle_key(request.method, key, request.body, turn)
    }

    /// Startup disk scan completed: seed LRU and evict any excess entries.
    #[answer]
    fn scanned(
        &mut self,
        (answered, _): (Answered<Scanned>, Scanning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Scanned { entries }) = answered else {
            return Ok(());
        };
        let evicted = self.lru.seed(entries, self.settings.most_bytes);
        self.evict_keys(evicted, turn)
    }

    /// Stat lookup completed for a `GET` or `HEAD` request.
    #[answer]
    fn stated(
        &mut self,
        (answered, Stating { lookup }): (Answered<Stated>, Stating),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(entry) = self.lookups.remove(&lookup) else {
            return Ok(());
        };
        let Answered::Yes(Stated { len: Some(len) }) = answered else {
            self.lru.remove(&entry.key);
            turn.answer(entry.held, &Response::empty(Status::NotFound))?;
            return Ok(());
        };
        self.lru.touch(&entry.key);

        if len == 0 {
            turn.answer(entry.held, &Response::empty(Status::Ok))?;
            return Ok(());
        }

        let download = self.next_id;
        self.next_id += 1;
        let until = turn.now() + OPENED_WITHIN;
        let timer = turn.run(&Sleep { until }, &Unopened { download })?;
        let offset = match entry.kind {
            LookupKind::Head => len,
            LookupKind::Get => 0,
        };
        self.downloads.insert(
            download,
            Download {
                path: entry.path,
                len,
                offset,
                phase: DownloadPhase::WaitingOpen(timer),
                waiting: VecDeque::new(),
            },
        );
        let response = Response {
            status: Status::Ok,
            headers: vec![Header::new("content-type", "application/octet-stream")],
            body: ResponseBody::Streamed(StreamedBody {
                source: turn.me().protocol(),
                body: download,
                length: ResponseLength::Known(len),
            }),
        };
        turn.answer(entry.held, &response)?;

        Ok(())
    }

    /// Stack opened the body stream of a `GET` response.
    #[request]
    fn open(
        &mut self,
        open: Open<OutboundBody>,
        turn: &mut Turn<'_, Self, Speaks<(Part<OutboundBody>,)>>,
    ) -> Result<Later<SourceEnd>, Fault> {
        let (stream, SendBody { body: download }, later) = self.responses.open(turn, open);
        let Some(DownloadPhase::WaitingOpen(timer)) = self.downloads.get(&download).map(|item| item.phase) else {
            if let Some(streaming) = self.responses.take(stream) {
                streaming.finish(turn, &SourceEnd::Failed)?;
            }
            return Ok(later);
        };
        turn.cancel(timer);
        if let Some(item) = self.downloads.get_mut(&download) {
            item.phase = DownloadPhase::Idle { stream };
        }
        turn.unguarded(|turn| self.pump_download(download, turn))?;

        Ok(later)
    }

    /// Stack granted more credit for a streaming `GET` response.
    #[tell]
    fn more(&mut self, more: More, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(stream) = self.responses.more(turn, &more) else {
            return Ok(());
        };
        let Some(download) = self.download_for_stream(stream) else {
            return Ok(());
        };

        self.pump_download(download, turn)
    }

    /// Stack stopped reading a streaming `GET` response.
    #[tell]
    fn enough(&mut self, enough: Enough, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(stopped) = self.responses.stop(turn, &enough) else {
            return Ok(());
        };
        let stream = stopped.key();
        stopped.finish(turn, &SourceEnd::Stopped)?;
        if let Some(download) = self.download_for_stream(stream) {
            self.downloads.remove(&download);
        }

        Ok(())
    }

    /// One disk chunk read finished for a streaming `GET` download.
    #[answer]
    fn chunk_read(
        &mut self,
        (answered, ReadingChunk { download }): (Answered<ChunkRead>, ReadingChunk),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(item) = self.downloads.get_mut(&download) else {
            return Ok(());
        };
        let DownloadPhase::Reading { stream } = item.phase else {
            return Ok(());
        };
        let Answered::Yes(ChunkRead::Bytes(bytes)) = answered else {
            return self.fail_download(download, turn);
        };
        let got = u64::try_from(turn.read(&bytes).len()).unwrap_or(0);
        if got == 0 {
            return self.fail_download(download, turn);
        }
        item.offset = item.offset.saturating_add(got);
        item.phase = DownloadPhase::Idle { stream };
        item.waiting.push_back(bytes);

        self.pump_download(download, turn)
    }

    /// Inbound `PUT` body chunk arrived.
    #[tell]
    fn body(&mut self, part: Part<InboundBody>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { value, kept, .. }) = self.bodies.part_held(turn, part) else {
            return Ok(());
        };
        let id = *kept;
        let Some(upload) = self.uploads.get_mut(&id) else {
            return Ok(());
        };
        let chunk_len = u64::try_from(turn.read(&value.bytes).len()).unwrap_or(u64::MAX);
        let next_received = upload.received.saturating_add(chunk_len);
        if next_received > self.settings.most_entry_bytes {
            return self.abort_upload(id, Status::ContentTooLarge, turn);
        }
        upload.received = next_received;
        upload.queued.push_back(value.bytes);

        self.pump_upload(id, turn)
    }

    /// Inbound `PUT` body stream ended.
    #[answer]
    fn body_read(
        &mut self,
        (answered, number): (Answered<BodyRead>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(id) = self.bodies.answered(turn, &answered, number)? else {
            return Ok(());
        };
        if !matches!(answered, Answered::Yes(BodyRead::Whole)) {
            return self.abort_upload(id, Status::BadRequest, turn);
        }
        let Some(upload) = self.uploads.get_mut(&id) else {
            return Ok(());
        };
        upload.stream = UploadStream::Complete;

        self.pump_upload(id, turn)
    }

    /// One chunk written to an upload's temporary file on disk.
    #[answer]
    fn tmp_written(
        &mut self,
        (answered, WritingTmp { upload: id }): (Answered<TmpWritten>, WritingTmp),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(upload) = self.uploads.get_mut(&id) else {
            return Ok(());
        };
        if !matches!(answered, Answered::Yes(TmpWritten { ok: true })) {
            return self.abort_upload(id, Status::InternalServerError, turn);
        }
        upload.disk = UploadDisk::Idle;
        if let UploadStream::Open(number) = upload.stream {
            self.bodies.grant(turn, number, NonZeroU32::MIN)?;
        }

        self.pump_upload(id, turn)
    }

    /// Atomic rename of a completed upload into its final cache path finished.
    #[answer]
    fn tmp_committed(
        &mut self,
        (answered, CommittingTmp { upload: id }): (Answered<TmpCommitted>, CommittingTmp),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(upload) = self.uploads.remove(&id) else {
            return Ok(());
        };
        if !matches!(answered, Answered::Yes(TmpCommitted { ok: true })) {
            turn.answer(upload.held, &Response::empty(Status::InternalServerError))?;
            return Ok(());
        }
        let evicted = self.lru.put(upload.key, upload.written, self.settings.most_bytes);
        self.evict_keys(evicted, turn)?;
        turn.answer(upload.held, &Response::empty(Status::Created))?;

        Ok(())
    }

    /// Best-effort disk removal completed.
    #[answer]
    #[allow(clippy::unnecessary_wraps, clippy::unused_self, reason = "actor answer handler")]
    fn files_removed(&mut self, _: (Answered<FilesRemoved>, RemovingFiles)) -> Result<(), Fault> {
        Ok(())
    }

    /// Cleans up a `GET` download if the stack never opened its body stream.
    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler")]
    fn unopened(&mut self, (_, Unopened { download }): (Answered<Slept>, Unopened)) -> Result<(), Fault> {
        if matches!(self.downloads.get(&download).map(|item| item.phase), Some(DownloadPhase::WaitingOpen(_))) {
            self.downloads.remove(&download);
        }

        Ok(())
    }

    /// Cleans up downloads if the HTTP stack actor ends.
    #[ended]
    #[allow(clippy::unnecessary_wraps, reason = "actor ended handler")]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        let streams: Vec<_> = self.responses.ended(&ended).iter().map(aethereal_actor::Streaming::key).collect();
        for stream in streams {
            if let Some(download) = self.download_for_stream(stream) {
                self.downloads.remove(&download);
            }
        }

        Ok(())
    }
}
