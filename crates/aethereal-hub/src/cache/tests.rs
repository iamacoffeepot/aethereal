//! End-to-end streaming HTTP tests for [`BuildCache`] over real loopback TCP, its entries kept through `Files` in
//! `Cache`: `GET`, `HEAD`, and `PUT` on `.sccache_check`, sharded `{d0}/{d1}/{d2}/{key}`, and
//! `preprocessor/{d0}/{d1}/{d2}/{key}`, multi-chunk streaming, keys in either case, LRU eviction over `most_bytes`,
//! oversized `413` rejection, the startup listing across restarts and shard by shard, and the cache disabled.
//!
//! Each client is a non-blocking socket the test's own thread pumps between the hub's steps, so no thread is spawned.
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use super::{BuildCache, BuildCacheSettings, CacheKey};
use aethereal_actor::{Answer, Answered, Fault, Receives, Turn, WallTime, path};
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_data::{Bound, FilePath};
use aethereal_files::{EntriesListed, FileRemoved, Files, ListEntries, Namespace, RemoveFile};
use aethereal_http::stack::{Binding, LayerForm, Listened, Serving, StackSettings};
use aethereal_http::{Method, Route, Router, Routes, Unroutable};
use aethereal_mcp::MarkOwner;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Program, Unbuilt};
use aethereal_tcp::{Interface, Listening, Tcp};
use aethereal_tools::Caller;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use std::{env, process, str};

/// Routes for [`TestCacheStack`], mirroring [`ContainerRoutes`](crate::stacks) for `/sccache`.
struct CacheRoutes;

impl LayerForm for CacheRoutes {
    type Form = Router<Self>;
}

impl Routes for CacheRoutes {
    type Attached = Caller;
    type Handlers = (Route<BuildCache, ()>, Route<BuildCache, CacheKey>);

    fn routes(router: Router<Self>) -> Result<Router<Self>, Unroutable> {
        router
            .route(Method::Get, "/sccache/.sccache_check", |()| path::<BuildCache>(()))?
            .route(Method::Head, "/sccache/.sccache_check", |()| path::<BuildCache>(()))?
            .route(Method::Put, "/sccache/.sccache_check", |()| path::<BuildCache>(()))?
            .route(Method::Get, "/sccache/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Head, "/sccache/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Put, "/sccache/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Get, "/sccache/preprocessor/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Head, "/sccache/preprocessor/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Put, "/sccache/preprocessor/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))
    }
}

type TestLayers = (MarkOwner, CacheRoutes);

/// Test HTTP stack serving [`BuildCache`] on `127.0.0.1:0`.
#[derive(Bound)]
#[kind(name = "aether.hub.test.cache_stack")]
struct TestCacheStack {
    serving: Serving<Self, TestLayers>,
}

aethereal_http::stack!(TestCacheStack, TestLayers, [], depends(BuildCache));

impl<H: Host> Bootstrap<H> for TestCacheStack {
    const SECTION: &'static str = "test_cache_stack";
    type Settings = StackSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: StackSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        settings.fit(cx)?;
        cx.begin(&(), settings)?;

        Ok(())
    }
}

impl Receives<Answer<Listening, Binding>> for TestCacheStack {
    fn handle(&mut self, listening: (Answered<Listening>, Binding), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let listened = self.serving.listened(listening, turn)?;
        assert!(matches!(listened, Listened::Bound { .. }), "test cache stack binds loopback: {listened:?}");

        Ok(())
    }
}

/// The directories `Files` keeps for a test named `test`, removed when dropped: the cache's entries are in its cache.
struct Dirs(PathBuf);

impl Dirs {
    fn new(test: &str) -> Self {
        let dir = env::temp_dir().join(format!("aethereal-hub-cache-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&dir);

        Self(dir)
    }

    /// `Files`' settings, its cache beneath this directory.
    fn roots(&self) -> FileRoots {
        let beneath = |name: &str| self.0.join(name).display().to_string();

        FileRoots {
            assets: beneath("assets"),
            save: beneath("save"),
            code: beneath("code"),
            cache: beneath("cache"),
            readers: 2,
        }
    }

    /// Where the cache's entry at `path` is on the disk.
    fn entry(&self, path: &str) -> PathBuf {
        self.0.join("cache").join(path)
    }

    /// Whether the cache's entry at `path` is on the disk.
    fn holds(&self, path: &str) -> bool {
        self.entry(path).is_file()
    }

    /// Writes `bytes` as the cache's entry at `path`, last written at `at`, as a hub before this one left it.
    fn put(&self, path: &str, bytes: &[u8], at: WallTime) {
        let file = self.entry(path);
        let made = file.parent().map(fs::create_dir_all).transpose().and_then(|_| fs::write(&file, bytes));
        assert!(made.is_ok(), "the test's entry `{path}` is written");
        self.stamp(path, at);
    }

    /// Stamps the cache's entry at `path` as last written at `at`, so a test states the time it reasons about.
    fn stamp(&self, path: &str, at: WallTime) {
        let moment = SystemTime::UNIX_EPOCH + Duration::from_millis(at.millis());
        let stamped = File::options().write(true).open(self.entry(path)).and_then(|file| file.set_modified(moment));
        assert!(stamped.is_ok(), "the test's entry `{path}` is stamped");
    }

    /// The names in the directory of the cache at `directory`, sorted: a staged write's sibling among them.
    fn names_in(&self, directory: &str) -> Vec<String> {
        let read = fs::read_dir(self.entry(directory)).map(|entries| {
            entries.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
        });
        let mut names: Vec<String> = read.unwrap_or_default();
        names.sort();

        names
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An engine whose budgets fit the test's 300 KiB entries in one piece of mail.
fn roomy() -> EngineSettings {
    EngineSettings { read_limit: 1 << 20, mail_bytes: 1 << 22, blob_bytes: 32 << 20, ..Default::default() }
}

/// The cache's settings: `most_bytes` in all, at most 400 KiB an entry, streamed 64 KiB at a time.
const fn limited(most_bytes: u64) -> BuildCacheSettings {
    BuildCacheSettings { most_bytes, most_entry_bytes: 400 * 1024, chunk_bytes: 64 * 1024 }
}

/// The roots of [`served`], the last listed first.
type Served = (TestCacheStack, (BuildCache, (Files, (Tcp, ()))));

/// The hub's cache over `dirs` as the hub lists it, `Files` before it, served on a loopback port of its own.
fn served(dirs: &Dirs, cache: BuildCacheSettings) -> Program<Headless, Served> {
    let stack = StackSettings {
        port: 0,
        interface: Interface::Loopback,
        chunk_bytes: 64 * 1024,
        window: 4,
        ..StackSettings::default()
    };

    Headless::program()
        .with_engine(roomy())
        .root::<Tcp>()
        .root_with::<Files>(dirs.roots())
        .root_with::<BuildCache>(cache)
        .root_with::<TestCacheStack>(stack)
}

/// The loopback port `harness`'s test stack is bound to, once it is.
fn port_of(harness: &mut Harness<Headless>) -> u16 {
    let stack = harness.root::<TestCacheStack>();
    let Ok(port) = harness.wait_until(|harness| Ok(harness.state(stack)?.serving.port())) else {
        panic!("the test cache stack binds a loopback port");
    };

    port
}

/// One HTTP/1.1 request with `Connection: close` and the response it brings, over a loopback socket that never blocks,
/// so the test's thread writes and reads it between the hub's steps.
struct Exchange {
    stream: TcpStream,
    request: Vec<u8>,
    sent: usize,
    response: Vec<u8>,
    ended: bool,
}

/// What a request's body is sent as.
enum Body<'a> {
    /// Whole, with its `Content-Length`.
    Sized(&'a [u8]),
    /// In chunks, its length known only once the last has come.
    Chunked(&'a [&'a [u8]]),
}

/// What a response said: its status, its `Content-Length` when it sent one, and its body.
#[derive(Debug, PartialEq, Eq)]
struct Reply {
    status: u16,
    length: Option<usize>,
    body: Vec<u8>,
}

impl Exchange {
    /// Connects to `port` to ask `method` of `target` with `body`.
    fn new(port: u16, method: &str, target: &str, body: &Body<'_>) -> Self {
        let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) else {
            panic!("the test connects to the test cache stack");
        };
        assert!(stream.set_nonblocking(true).is_ok(), "the test's socket never blocks");
        let head = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
        let mut request = head.into_bytes();
        match body {
            Body::Sized(bytes) => {
                request.extend_from_slice(format!("Content-Length: {}\r\n\r\n", bytes.len()).as_bytes());
                request.extend_from_slice(bytes);
            }
            Body::Chunked(chunks) => {
                request.extend_from_slice(b"Transfer-Encoding: chunked\r\n\r\n");
                for chunk in *chunks {
                    request.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
                    request.extend_from_slice(chunk);
                    request.extend_from_slice(b"\r\n");
                }
                request.extend_from_slice(b"0\r\n\r\n");
            }
        }

        Self { stream, request, sent: 0, response: Vec::new(), ended: false }
    }

    /// Writes what of the request the socket takes and reads what of the response has come, answering whether the
    /// server has closed the connection, the whole response read.
    fn pump(&mut self) -> bool {
        if self.sent < self.request.len() {
            match self.stream.write(&self.request[self.sent..]) {
                Ok(written) => self.sent += written,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                // The server answered and closed before taking the whole body, as it does refusing one too large.
                Err(_) => self.sent = self.request.len(),
            }
        }
        let mut buffer = [0_u8; 16 * 1024];
        while !self.ended {
            match self.stream.read(&mut buffer) {
                Ok(0) => self.ended = true,
                Ok(read) => self.response.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => self.ended = true,
            }
        }

        self.ended
    }

    /// What the response said.
    fn reply(&self) -> Reply {
        let Some(split) = self.response.windows(4).position(|window| window == b"\r\n\r\n") else {
            panic!("the response has a head: {:?}", String::from_utf8_lossy(&self.response));
        };
        let Ok(head) = str::from_utf8(&self.response[..split]) else {
            panic!("the response's head is text");
        };
        let mut lines = head.split("\r\n");
        let status = lines.next().and_then(|line| line.split_whitespace().nth(1)).and_then(|code| code.parse().ok());
        let Some(status) = status else {
            panic!("the response has a status: {head}");
        };
        let length = lines.find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().ok()).flatten()
        });

        Reply { status, length, body: self.response[split + 4..].to_vec() }
    }
}

/// Pumps each of `exchanges` between `harness`'s steps until every one has ended, and answers what each said.
fn exchange(harness: &mut Harness<Headless>, exchanges: &mut [Exchange]) -> Vec<Reply> {
    waiting::until(BUDGET, || {
        harness.step();
        // Each is pumped every step, so none waits on another to end first.
        let ended: Vec<bool> = exchanges.iter_mut().map(Exchange::pump).collect();
        ended.iter().all(|ended| *ended)
    });
    let ended: Vec<bool> = exchanges.iter().map(|exchange| exchange.ended).collect();
    assert!(ended.iter().all(|ended| *ended), "every exchange ends: {ended:?}");

    exchanges.iter().map(Exchange::reply).collect()
}

/// Asks `method` of `target` with `body` of the cache `harness` serves on `port`, and answers what it said.
fn ask(harness: &mut Harness<Headless>, port: u16, method: &str, target: &str, body: &[u8]) -> Reply {
    let mut exchanges = [Exchange::new(port, method, target, &Body::Sized(body))];
    let Some(reply) = exchange(harness, &mut exchanges).pop() else {
        panic!("one exchange answers one reply");
    };

    reply
}

/// What a response that carries no body of its own says.
const fn bare(status: u16) -> Reply {
    Reply { status, length: Some(0), body: Vec::new() }
}

/// What a `200` with `body` says.
fn whole(body: &[u8]) -> Reply {
    Reply { status: 200, length: Some(body.len()), body: body.to_vec() }
}

/// `count` bytes counting through 0 to 250 from `seed`, so a chunk streamed from the wrong offset reads other bytes.
fn counting(count: usize, seed: usize) -> Vec<u8> {
    (0..count).map(|index| u8::try_from((index * seed) % 251).unwrap_or(0)).collect()
}

/// Steps `harness` until the cache's entry at `path` is gone from the disk, its eviction landed.
fn until_gone(harness: &mut Harness<Headless>, dirs: &Dirs, path: &str) {
    let gone = harness.wait_until(|_| Ok((!dirs.holds(path)).then_some(())));
    assert!(gone.is_ok(), "the evicted entry `{path}` is removed");
}

#[test]
fn entries_stream_whole_through_files_in_either_case_and_the_least_recently_used_is_evicted() -> Result<(), Unheard> {
    // Catches broken streaming PUT/GET chunking through `Files`' staged writes and ranged reads, a wrong
    // `.sccache_check` or `preprocessor/` routing, an upper-case key that no `FilePath` takes, missing LRU eviction
    // over `most_bytes`, path traversal bypassing `CacheKey`, an entry kept outside `Files`' cache directory, and
    // concurrent requests answered to each other.
    let dirs = Dirs::new("streaming");
    let mut harness = Harness::of(served(&dirs, limited(512 * 1024)))?;
    let port = port_of(&mut harness);

    assert_eq!(ask(&mut harness, port, "GET", "/sccache/.sccache_check", b""), bare(404));
    assert_eq!(ask(&mut harness, port, "PUT", "/sccache/.sccache_check", b"sccache-check"), bare(201));
    assert_eq!(ask(&mut harness, port, "GET", "/sccache/.sccache_check", b""), whole(b"sccache-check"));
    assert!(dirs.holds("sccache_check"), "the sentinel is kept where a listing shows it");

    let first = counting(300 * 1024, 1);
    assert_eq!(ask(&mut harness, port, "PUT", "/sccache/A/B/C/ABC001", &first), bare(201));
    assert!(dirs.holds("a/b/c/abc001"), "an upper-case key is kept at its lower-case path");
    let head = ask(&mut harness, port, "HEAD", "/sccache/a/b/c/abc001", b"");
    assert_eq!(head, Reply { status: 200, length: Some(first.len()), body: Vec::new() });
    assert_eq!(ask(&mut harness, port, "GET", "/sccache/a/b/c/abc001", b""), whole(&first));

    assert_eq!(ask(&mut harness, port, "PUT", "/sccache/preprocessor/1/2/3/deadbeef", b"preproc"), bare(201));
    assert_eq!(ask(&mut harness, port, "GET", "/sccache/preprocessor/1/2/3/DEADBEEF", b""), whole(b"preproc"));

    // A second 300 KiB entry is past 512 KiB in all: the oldest, `abc001`, is evicted, and the sentinel kept.
    let second = counting(300 * 1024, 7);
    assert_eq!(ask(&mut harness, port, "PUT", "/sccache/d/e/f/def002", &second), bare(201));
    until_gone(&mut harness, &dirs, "a/b/c/abc001");
    assert_eq!(ask(&mut harness, port, "GET", "/sccache/a/b/c/abc001", b""), bare(404));

    assert_eq!(ask(&mut harness, port, "GET", "/sccache/g/h/i/nothex", b"").status, 404);
    assert_eq!(ask(&mut harness, port, "GET", "/sccache/a/b/c/../secret", b"").status, 404);

    let mut together = [
        Exchange::new(port, "GET", "/sccache/d/e/f/def002", &Body::Sized(b"")),
        Exchange::new(port, "GET", "/sccache/.sccache_check", &Body::Sized(b"")),
    ];
    assert_eq!(exchange(&mut harness, &mut together), vec![whole(&second), whole(b"sccache-check")]);

    Ok(())
}

#[test]
fn an_upload_past_the_most_bytes_of_an_entry_is_refused_and_nothing_it_wrote_lands() -> Result<(), Unheard> {
    // Catches an upload too large refused only by its `Content-Length`, so a chunked one is kept whole; and one
    // refused with its staged write left open, or committed, so part of it lands as an entry a later `GET` serves, or
    // its sibling is left on the disk.
    let dirs = Dirs::new("oversize");
    let mut harness = Harness::of(served(&dirs, limited(1 << 20)))?;
    let port = port_of(&mut harness);
    let sized = vec![0x5a_u8; 401 * 1024];
    let chunk = vec![0x5a_u8; 64 * 1024];
    let chunks: Vec<&[u8]> = vec![&chunk; 7];

    assert_eq!(ask(&mut harness, port, "PUT", "/sccache/0/0/0/000001", &sized).status, 413);
    let mut chunked = [Exchange::new(port, "PUT", "/sccache/0/0/0/000002", &Body::Chunked(&chunks))];
    let refused = exchange(&mut harness, &mut chunked);

    assert_eq!(refused.iter().map(|reply| reply.status).collect::<Vec<_>>(), vec![413]);

    // The upload may be refused while its staged write still opens, its sibling not on the disk yet, so an empty
    // directory does not say it is done. `Files` runs one change of a file at a time, a staged write counting as one
    // until it ends: a removal of the entry is answered once the staged write has, and finds nothing landed.
    let files = harness.root::<Files>();
    let entry = FilePath::new("0/0/0/000002");
    let removal = harness.ask(files, &RemoveFile { namespace: Namespace::Cache, path: entry })?;
    assert_eq!(harness.answer(removal)?, Answered::Yes(FileRemoved::Missing), "the refused upload lands no entry");
    assert_eq!(dirs.names_in("0/0/0"), Vec::<String>::new(), "nothing of the refused upload is left");
    assert_eq!(ask(&mut harness, port, "GET", "/sccache/0/0/0/000002", b""), bare(404));

    Ok(())
}

#[test]
fn a_restarted_cache_lists_what_it_kept_and_evicts_the_oldest_written_first() -> Result<(), Unheard> {
    // Catches a cache that starts empty and forgets what an earlier hub kept, so it grows past its limit for good; a
    // listing seeded in path order rather than oldest written first, so a fresh entry is evicted before a stale one;
    // and entries seeded behind ones stored since, so the next eviction takes the newest.
    let dirs = Dirs::new("restart");
    let entry = vec![0x11_u8; 100];
    let mut first = Harness::of(served(&dirs, limited(1 << 20)))?;
    let port = port_of(&mut first);
    for key in ["/sccache/1/1/1/aa", "/sccache/2/2/2/bb", "/sccache/3/3/3/cc"] {
        assert_eq!(ask(&mut first, port, "PUT", key, &entry), bare(201));
    }
    drop(first);
    dirs.stamp("1/1/1/aa", WallTime::from_millis(1_700_000_000_000));
    dirs.stamp("3/3/3/cc", WallTime::from_millis(1_700_000_001_000));
    dirs.stamp("2/2/2/bb", WallTime::from_millis(1_700_000_002_000));

    let mut second = Harness::of(served(&dirs, limited(250)))?;
    let port = port_of(&mut second);
    until_gone(&mut second, &dirs, "1/1/1/aa");
    assert_eq!(ask(&mut second, port, "PUT", "/sccache/4/4/4/dd", &entry), bare(201));
    until_gone(&mut second, &dirs, "3/3/3/cc");

    assert_eq!(ask(&mut second, port, "GET", "/sccache/2/2/2/bb", b""), whole(&entry));
    assert_eq!(ask(&mut second, port, "GET", "/sccache/4/4/4/dd", b""), whole(&entry));
    assert_eq!(ask(&mut second, port, "GET", "/sccache/1/1/1/aa", b""), bare(404));

    Ok(())
}

#[test]
fn a_cache_too_large_to_list_in_one_piece_of_mail_is_listed_shard_by_shard() -> Result<(), Unheard> {
    // Catches a cache whose whole listing is past the engine's `read_limit` started empty, so it never evicts what
    // it holds and grows without bound; and a listing by shard that misses one, the preprocessor's among them.
    let dirs = Dirs::new("sharded");
    let shards = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "a", "b", "c", "d", "e", "f", "preprocessor/0"];
    let key = "e".repeat(120);
    let oldest = format!("7/0/0/{key}");
    for (index, shard) in shards.iter().enumerate() {
        for slot in 0..3_u64 {
            let at = WallTime::from_millis(1_700_000_100_000 + slot * 100 + u64::try_from(index).unwrap_or(0));
            dirs.put(&format!("{shard}/{slot}/0/{key}"), &[0x22; 10], at);
        }
    }
    dirs.stamp(&oldest, WallTime::from_millis(1_700_000_000_000));
    let engine = EngineSettings { read_limit: 2048, ..roomy() };
    let program =
        Headless::program().with_engine(engine).root_with::<Files>(dirs.roots()).root_with::<BuildCache>(limited(500));
    let mut harness = Harness::of(program)?;
    let files = harness.root::<Files>();
    let whole_listing = harness.ask(files, &ListEntries { namespace: Namespace::Cache, prefix: None })?;
    assert_eq!(harness.answer(whole_listing)?, Answered::Yes(EntriesListed::Failed), "the whole cache is too large");

    until_gone(&mut harness, &dirs, &oldest);

    let cache = harness.root::<BuildCache>();
    let tracked = harness.state(cache).map(|cache| cache.lru.total_bytes()).ok();
    assert_eq!(tracked, Some(500), "every shard's entries are tracked, but the one evicted");
    let key = key.as_str();
    let kept = shards.iter().flat_map(|shard| (0..3).map(move |slot| format!("{shard}/{slot}/0/{key}")));
    let missing: Vec<String> = kept.filter(|path| *path != oldest && !dirs.holds(path)).collect();
    assert!(missing.is_empty(), "only the oldest entry is evicted, but {missing:?} are gone too");

    Ok(())
}

#[test]
fn a_cache_of_no_bytes_refuses_every_request_and_keeps_nothing() -> Result<(), Unheard> {
    // Catches `most_bytes = 0` taken as a cache that evicts each entry as it lands, so every build still uploads and
    // writes through `Files`, rather than as the cache disabled.
    let dirs = Dirs::new("disabled");
    let mut harness = Harness::of(served(&dirs, limited(0)))?;
    let port = port_of(&mut harness);

    assert_eq!(ask(&mut harness, port, "PUT", "/sccache/a/b/c/abc001", b"entry").status, 503);
    assert_eq!(ask(&mut harness, port, "GET", "/sccache/a/b/c/abc001", b"").status, 503);
    assert_eq!(ask(&mut harness, port, "HEAD", "/sccache/.sccache_check", b"").status, 503);

    assert!(!dirs.entry("").exists(), "nothing is written to the cache's directory");

    Ok(())
}
