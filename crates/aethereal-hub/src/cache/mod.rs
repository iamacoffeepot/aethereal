//! Shared HTTP build cache for `sccache` (ADR-0057): serves `GET`, `HEAD`, and `PUT` on `/sccache/.sccache_check`,
//! `/sccache/{d0}/{d1}/{d2}/{key}`, and `/sccache/preprocessor/{d0}/{d1}/{d2}/{key}` over the hub's existing
//! bearer-authenticated `ContainerStack`, streaming request and response bodies in chunks behind one LRU-owning actor.
//! Every entry is kept through `Files`, in its `Cache` namespace: stated and read in ranges as it is downloaded, written
//! as a staged write as it is uploaded, listed as the hub starts, and removed as it is evicted (ADR-0032, ADR-0039).

mod key;
mod lru;
mod settings;
#[cfg(test)]
mod tests;

pub use key::CacheKey;
pub use settings::BuildCacheSettings;

use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Enough, Fault, Held, JobId, Later, Level, More, Number, Open, Part,
    Reply, Serving, Sleep, Slept, Speaks, StreamKey, Streams, Taken, Turn, Unsent, actor, path,
};
use aethereal_data::{Bound, FilePath, Plain};
use aethereal_files::{
    CommitStaged, DiscardStaged, EntriesListed, FileEntry, FileRemoved, FileStat, FileWritten, Files, ListEntries,
    Namespace, OpenStaged, RangeRead, ReadRange, RemoveFile, Staged, StagedOpened, StatFile, WritePart,
};
use aethereal_http::stack::{
    BodyHandle, BodyLength, BodyRead, FromStack, InboundBody, OutboundBody, Request, Response, ResponseBody,
    ResponseBytes, ResponseLength, SendBody, SourceEnd, StreamedBody,
};
use aethereal_http::{Header, HeaderName, Method, Status};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::Caller;
use core::mem;
use core::num::NonZeroU32;
use core::time::Duration;
use key::{CHECK_PATH, SHARDS};
use lru::LruIndex;
use std::collections::{BTreeMap, VecDeque};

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

/// What the cache keeps for a listing of its entries it asked `Files`: the whole cache's, or one shard's, asked when
/// the whole cache's was too large for one piece of mail.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.scanning")]
pub enum Scanning {
    Whole,
    Shard { prefix: FilePath },
}

/// What the cache keeps for a stat of an entry it asked `Files`: the `GET` or `HEAD` lookup it was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.stating")]
pub struct Stating {
    lookup: u64,
}

/// What the cache keeps for a ranged read of an entry it asked `Files`: the `GET` download it reads for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.reading_chunk")]
pub struct ReadingChunk {
    download: u64,
}

/// What the cache keeps for a staged write it asked `Files` to open: the `PUT` upload it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.opening")]
pub struct Opening {
    upload: u64,
}

/// What the cache keeps for a step of a staged write it asked: a part of the `PUT` upload's body, or its commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.landing")]
pub enum Landing {
    Part { upload: u64 },
    Commit { upload: u64 },
}

/// What the cache keeps for a removal of an entry it evicted: the entry's path, to say which was not removed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.cache.evicting")]
pub struct Evicting {
    path: FilePath,
}

/// Where the startup listing of the cache stands.
#[derive(Bound)]
enum Scan {
    /// The whole cache is being listed.
    Listing,
    /// The cache is being listed a shard at a time, `left` of them still to answer, with the entries found so far.
    Sharding { left: u32, found: Vec<FileEntry> },
    /// The index is seeded from what was listed, or the cache was not listed.
    Seeded,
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
    path: FilePath,
    kind: LookupKind,
    held: Held<Response>,
}

/// Lifecycle of a streaming `GET` download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum DownloadPhase {
    /// Response head answered; waiting for the stack's `Open<OutboundBody>` (holding its timeout `JobId`).
    WaitingOpen(JobId),
    /// Stream open; no ranged read currently in flight.
    Idle { stream: StreamKey },
    /// Stream open; waiting for `Files` to answer a [`ReadRange`].
    Reading { stream: StreamKey },
}

/// One streaming `GET` response reading chunks of its entry on demand.
#[derive(Bound)]
struct Download {
    path: FilePath,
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

/// State of an upload's staged write in `Files`: at most one step of it in flight, so each part waits for the one
/// before, and the body's credit is granted only as parts land.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Writer {
    /// Waiting for `Files` to open the staged write.
    Opening,
    /// Open as `0`, with no step in flight.
    Idle(ActorRef<Staged>),
    /// Open as `0`, with a part in flight.
    Writing(ActorRef<Staged>),
    /// Its commit is in flight.
    Committing,
}

/// One streaming `PUT` upload writing chunks one after another to a staged write that lands whole as it commits.
#[derive(Bound)]
struct Upload {
    path: FilePath,
    held: Held<Response>,
    received: u64,
    queued: VecDeque<Bytes>,
    stream: UploadStream,
    writer: Writer,
}

/// Root actor owning the hub's `/sccache` HTTP blob cache and its LRU size limit, its entries kept through [`Files`].
#[derive(Bound)]
#[kind(name = "aether.hub.build_cache")]
pub struct BuildCache {
    settings: BuildCacheSettings,
    lru: LruIndex,
    scan: Scan,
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
    fn handle_key(
        &mut self,
        method: Method,
        path: FilePath,
        body: BodyHandle,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        if self.settings.most_bytes == 0 {
            return Ok(Reply::Now(Response::empty(Status::ServiceUnavailable)));
        }
        match method {
            Method::Get => self.start_lookup(path, LookupKind::Get, turn),
            Method::Head => self.start_lookup(path, LookupKind::Head, turn),
            Method::Put => self.start_upload(path, body, turn),
            Method::Post | Method::Delete | Method::Patch | Method::Options => {
                Ok(Reply::Now(Response::empty(Status::MethodNotAllowed)))
            }
        }
    }

    fn start_lookup(
        &mut self,
        file: FilePath,
        kind: LookupKind,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        let lookup = self.next_id;
        self.next_id += 1;
        let (held, later) = turn.hold();
        let stat = StatFile { namespace: Namespace::Cache, path: file.clone() };
        turn.to(path::<Files>(())).ask(&stat, &Stating { lookup })?;
        self.lookups.insert(lookup, Lookup { path: file, kind, held });

        Ok(Reply::Later(later))
    }

    fn start_upload(
        &mut self,
        file: FilePath,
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
        let open = OpenStaged { namespace: Namespace::Cache, path: file.clone() };
        turn.to(path::<Files>(())).ask(&open, &Opening { upload })?;
        self.uploads.insert(
            upload,
            Upload {
                path: file,
                held,
                received: 0,
                queued: VecDeque::new(),
                stream: UploadStream::Open(number),
                writer: Writer::Opening,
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
        let read = ReadRange {
            namespace: Namespace::Cache,
            path: download.path.clone(),
            offset: download.offset,
            bytes: remaining.min(chunk_cap),
        };
        download.phase = DownloadPhase::Reading { stream };
        turn.to(path::<Files>(())).ask(&read, &ReadingChunk { download: id })?;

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

    /// Asks the upload's staged write its next step: its next part, or once the body has ended and every part has
    /// landed, its commit. A body of no parts commits an empty entry.
    fn pump_upload(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(upload) = self.uploads.get_mut(&id) else {
            return Ok(());
        };
        let Writer::Idle(staged) = upload.writer else {
            return Ok(());
        };
        if let Some(bytes) = upload.queued.pop_front() {
            upload.writer = Writer::Writing(staged);
            turn.to(staged).ask(&WritePart { bytes }, &Landing::Part { upload: id })?;
            return Ok(());
        }
        if upload.stream != UploadStream::Complete {
            return Ok(());
        }
        upload.writer = Writer::Committing;
        turn.to(staged).ask(&CommitStaged, &Landing::Commit { upload: id })?;

        Ok(())
    }

    /// Ends the upload `id` unpublished, answering its request `status`: its body stopped, and its staged write
    /// discarded, so nothing it wrote lands.
    fn abort_upload(&mut self, id: u64, status: Status, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(upload) = self.uploads.remove(&id) else {
            return Ok(());
        };
        if let UploadStream::Open(number) = upload.stream {
            self.bodies.stop(turn, number)?;
        }
        match upload.writer {
            Writer::Idle(staged) | Writer::Writing(staged) => {
                turn.to(staged).send(&DiscardStaged)?;
            }
            // A staged write still opening is discarded as its opening is answered for an upload no longer here; and
            // a commit is asked only once the body has ended, after which nothing aborts the upload.
            Writer::Opening | Writer::Committing => {}
        }
        turn.answer(upload.held, &Response::empty(status))?;

        Ok(())
    }

    /// Asks `Files` to remove each entry of `paths`, evicted from the index.
    fn evict(paths: Vec<FilePath>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for evicted in paths {
            let remove = RemoveFile { namespace: Namespace::Cache, path: evicted.clone() };
            turn.to(path::<Files>(())).ask(&remove, &Evicting { path: evicted })?;
        }

        Ok(())
    }

    /// The whole cache's listing answered `listed`.
    fn listed_whole(&mut self, listed: EntriesListed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match listed {
            EntriesListed::Listed { entries } => self.seed(entries, turn),
            // Nothing has been written yet: the cache begins empty.
            EntriesListed::Missing => {
                self.scan = Scan::Seeded;
                Ok(())
            }
            // A cache too large to list in one piece of mail is listed again a shard at a time, each smaller.
            EntriesListed::Failed => self.shard(turn),
            EntriesListed::NotListed | EntriesListed::Unavailable => {
                turn.log(Level::Warn, format_args!("the build cache was not listed, so it begins empty: {listed:?}"));
                self.scan = Scan::Seeded;
                Ok(())
            }
        }
    }

    /// Asks `Files` to list each shard of the cache apart.
    fn shard(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for prefix in SHARDS {
            let list = ListEntries { namespace: Namespace::Cache, prefix: Some(prefix.clone()) };
            turn.to(path::<Files>(())).ask(&list, &Scanning::Shard { prefix })?;
        }
        // Seventeen shards, which a `u32` holds.
        let left = u32::try_from(SHARDS.len()).unwrap_or(u32::MAX);
        self.scan = Scan::Sharding { left, found: Vec::new() };

        Ok(())
    }

    /// The listing of the shard at `prefix` answered `listed`: once every shard has, the index is seeded from them all.
    fn listed_shard(
        &mut self,
        prefix: &FilePath,
        listed: EntriesListed,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Scan::Sharding { left, found } = &mut self.scan else {
            return Ok(());
        };
        match listed {
            EntriesListed::Listed { entries } => found.extend(entries),
            // A shard nothing has been written to yet.
            EntriesListed::Missing => {}
            EntriesListed::NotListed | EntriesListed::Unavailable | EntriesListed::Failed => {
                turn.log(Level::Warn, format_args!("the build cache's shard {prefix} was not listed: {listed:?}"));
            }
        }
        *left = left.saturating_sub(1);
        if *left > 0 {
            return Ok(());
        }

        let Scan::Sharding { found, .. } = mem::replace(&mut self.scan, Scan::Seeded) else {
            return Ok(());
        };
        self.seed(found, turn)
    }

    /// Seeds the index from `entries`, listed from the cache, the oldest written least recently used, and evicts what
    /// is past the cache's limit.
    fn seed(&mut self, mut entries: Vec<FileEntry>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        entries
            .sort_by(|first, second| first.modified.cmp(&second.modified).then_with(|| first.path.cmp(&second.path)));
        let evicted =
            self.lru.seed(entries.into_iter().map(|entry| (entry.path, entry.bytes)), self.settings.most_bytes);
        self.scan = Scan::Seeded;

        Self::evict(evicted, turn)
    }
}

#[actor(depends(Files))]
impl BuildCache {
    /// Starts the cache actor and asks `Files` to list the cache's existing entries to seed its LRU index. Requests are
    /// served while the listing runs: an entry stored meanwhile is tracked already, and the listing leaves it as it is.
    fn begin(settings: BuildCacheSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let scan = if settings.most_bytes > 0 {
            let list = ListEntries { namespace: Namespace::Cache, prefix: None };
            turn.to(path::<Files>(())).ask(&list, &Scanning::Whole)?;
            Scan::Listing
        } else {
            Scan::Seeded
        };

        Ok(Self {
            settings,
            lru: LruIndex::default(),
            scan,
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
        self.handle_key(request.method, CHECK_PATH, request.body, turn)
    }

    /// Handles `GET`, `HEAD`, and `PUT` for `/sccache/{d0}/{d1}/{d2}/{key}` and
    /// `/sccache/preprocessor/{d0}/{d1}/{d2}/{key}`.
    #[request]
    fn object_request(
        &mut self,
        request: Request<Caller, CacheKey>,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Reply<Response>, Fault> {
        let Ok(path) = request.captures.relative_path(&request.path) else {
            return Ok(Reply::Now(Response::empty(Status::NotFound)));
        };

        self.handle_key(request.method, path, request.body, turn)
    }

    /// A listing of the cache's entries answered: the whole cache's, or one shard's.
    #[answer]
    fn entries_listed(
        &mut self,
        (answered, scanning): (Answered<EntriesListed>, Scanning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let listed = match answered {
            Answered::Yes(listed) => listed,
            Answered::No(_) => EntriesListed::Failed,
        };
        match scanning {
            Scanning::Whole => self.listed_whole(listed, turn),
            Scanning::Shard { prefix } => self.listed_shard(&prefix, listed, turn),
        }
    }

    /// Stat lookup completed for a `GET` or `HEAD` request.
    #[answer]
    fn stated(
        &mut self,
        (answered, Stating { lookup }): (Answered<FileStat>, Stating),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(entry) = self.lookups.remove(&lookup) else {
            return Ok(());
        };
        let len = match answered {
            Answered::Yes(FileStat::Found { bytes, .. }) => bytes,
            Answered::Yes(FileStat::Missing) => {
                self.lru.remove(&entry.path);
                turn.answer(entry.held, &Response::empty(Status::NotFound))?;
                return Ok(());
            }
            Answered::Yes(FileStat::Unavailable) => {
                turn.answer(entry.held, &Response::empty(Status::ServiceUnavailable))?;
                return Ok(());
            }
            Answered::Yes(FileStat::Failed) | Answered::No(_) => {
                turn.answer(entry.held, &Response::empty(Status::InternalServerError))?;
                return Ok(());
            }
        };
        self.lru.touch(&entry.path);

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
            headers: vec![Header::new(const { HeaderName::from_static("content-type") }, "application/octet-stream")],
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

    /// One ranged read of an entry finished for a streaming `GET` download.
    #[answer]
    fn chunk_read(
        &mut self,
        (answered, ReadingChunk { download }): (Answered<RangeRead>, ReadingChunk),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(item) = self.downloads.get_mut(&download) else {
            return Ok(());
        };
        let DownloadPhase::Reading { stream } = item.phase else {
            return Ok(());
        };
        let Answered::Yes(RangeRead::Read { bytes, .. }) = answered else {
            return self.fail_download(download, turn);
        };
        // An entry cut shorter than it was stated, as a removal mid-download leaves it, ends the response short of the
        // length its head promised, so it fails rather than finishing.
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

    /// `Files` answered the opening of an upload's staged write.
    #[answer]
    fn staged_opened(
        &mut self,
        (answered, Opening { upload: id }): (Answered<StagedOpened>, Opening),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let opened = match answered {
            Answered::Yes(opened) => opened,
            Answered::No(_) => StagedOpened::Failed,
        };
        let staged = match opened {
            StagedOpened::Opened { staged } => staged,
            StagedOpened::Unavailable => return self.abort_upload(id, Status::ServiceUnavailable, turn),
            StagedOpened::ReadOnly | StagedOpened::Failed => {
                return self.abort_upload(id, Status::InternalServerError, turn);
            }
        };
        let Some(upload) = self.uploads.get_mut(&id) else {
            // The upload ended while its staged write opened: nothing will write or commit it, so it is let go.
            turn.to(staged).send(&DiscardStaged)?;
            return Ok(());
        };
        upload.writer = Writer::Idle(staged);

        self.pump_upload(id, turn)
    }

    /// A part of an upload's staged write, or its commit, landed or failed.
    #[answer]
    fn landed(
        &mut self,
        (answered, landing): (Answered<FileWritten>, Landing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_written = answered == Answered::Yes(FileWritten::Written);
        match landing {
            Landing::Part { upload: id } => self.part_landed(id, is_written, turn),
            Landing::Commit { upload: id } => self.committed(id, is_written, turn),
        }
    }

    /// Best-effort removal of an evicted entry completed.
    #[answer]
    fn evicted(
        &mut self,
        (answered, Evicting { path }): (Answered<FileRemoved>, Evicting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        // An entry already gone is evicted all the same.
        if let Answered::Yes(FileRemoved::Removed | FileRemoved::Missing) = answered {
            return Ok(());
        }
        turn.log(Level::Warn, format_args!("the evicted build cache entry {path} was not removed: {answered:?}"));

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

impl BuildCache {
    /// A part of the upload `id` landed, or failed: the next is asked, and the body granted credit for one more, or the
    /// upload is aborted.
    fn part_landed(&mut self, id: u64, is_written: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(upload) = self.uploads.get_mut(&id) else {
            return Ok(());
        };
        let Writer::Writing(staged) = upload.writer else {
            return Ok(());
        };
        if !is_written {
            return self.abort_upload(id, Status::InternalServerError, turn);
        }
        upload.writer = Writer::Idle(staged);
        if let UploadStream::Open(number) = upload.stream {
            self.bodies.grant(turn, number, NonZeroU32::MIN)?;
        }

        self.pump_upload(id, turn)
    }

    /// The commit of the upload `id` landed, or failed: a landed entry is tracked, the oldest past the limit evicted.
    fn committed(&mut self, id: u64, is_written: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(upload) = self.uploads.remove(&id) else {
            return Ok(());
        };
        if !is_written {
            turn.answer(upload.held, &Response::empty(Status::InternalServerError))?;
            return Ok(());
        }
        let evicted = self.lru.put(upload.path, upload.received, self.settings.most_bytes);
        Self::evict(evicted, turn)?;
        turn.answer(upload.held, &Response::empty(Status::Created))?;

        Ok(())
    }
}
