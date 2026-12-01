//! End-to-end streaming HTTP tests for [`BuildCache`] over real loopback TCP: verifies `GET`, `HEAD`, and `PUT` on
//! `.sccache_check`, sharded `{d0}/{d1}/{d2}/{key}`, and `preprocessor/{d0}/{d1}/{d2}/{key}`, multi-chunk streaming,
//! LRU eviction over `most_bytes`, oversized `413` rejection, malformed-path `404` rejection, and concurrent client
//! requests.

use super::{BuildCache, BuildCacheSettings, CacheKey};
use aethereal_actor::{Answer, Answered, Fault, Receives, Turn, path};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::Bound;
use aethereal_http::stack::{Binding, LayerForm, Listened, Serving, StackSettings};
use aethereal_http::{Method, Route, Router, Routes, Unroutable};
use aethereal_mcp::MarkOwner;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tcp::{Interface, Listening, Tcp};
use aethereal_tools::Caller;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::{env, fs, process, str, thread};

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

crate::stacks::stack!(TestCacheStack, TestLayers, [], depends(BuildCache));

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

/// Temporary cache directory cleaned up on drop.
struct TempCacheDir(PathBuf);

impl TempCacheDir {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("aethereal-hub-cache-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp cache dir created");

        Self(dir)
    }
}

impl Drop for TempCacheDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Performs one HTTP/1.1 request with `Connection: close` over loopback TCP and returns
/// `(status_code, content_length, body)`.
fn http_roundtrip(port: u16, method: &str, path: &str, body: &[u8]) -> (u16, Option<usize>, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to test cache stack");
    let header = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).expect("write request head");
    if !body.is_empty() {
        stream.write_all(body).expect("write request body");
    }
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response");

    let split = raw.windows(4).position(|window| window == b"\r\n\r\n").expect("HTTP head terminator");
    let head = str::from_utf8(&raw[..split]).expect("UTF-8 response head");
    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line.split_whitespace().nth(1).expect("status code").parse().expect("numeric status");
    let content_length = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().ok()).flatten()
    });
    let payload = raw[split + 4..].to_vec();

    (status, content_length, payload)
}

#[test]
#[allow(clippy::disallowed_methods, reason = "blocking TCP client threads talk to the loopback test harness")]
fn put_get_head_streaming_lru_eviction_and_concurrent_requests() -> Result<(), Unheard> {
    // Catches broken streaming PUT/GET chunking, wrong `.sccache_check` or `preprocessor/` routing, missing LRU
    // eviction over `most_bytes`, path traversal bypassing `CacheKey`, oversized PUT not returning 413, or races under
    // concurrent HTTP requests.
    let dir = TempCacheDir::new("streaming");
    let cache = BuildCacheSettings {
        dir: dir.0.to_string_lossy().into_owned(),
        most_bytes: 512 * 1024,
        most_entry_bytes: 400 * 1024,
        chunk_bytes: 64 * 1024,
    };
    let stack = StackSettings {
        port: 0,
        interface: Interface::Loopback,
        chunk_bytes: 64 * 1024,
        window: 4,
        ..StackSettings::default()
    };
    let engine =
        EngineSettings { read_limit: 1 << 20, mail_bytes: 1 << 22, blob_bytes: 32 << 20, ..Default::default() };
    let program = Headless::program()
        .with_engine(engine)
        .root::<Tcp>()
        .root_with::<BuildCache>(cache)
        .root_with::<TestCacheStack>(stack);
    let mut harness = Harness::of(program)?;

    let stack_actor = harness.root::<TestCacheStack>();
    let mut bound_port = None;
    waiting::until(BUDGET, || {
        harness.step();
        bound_port = harness.state(stack_actor).ok().and_then(|stack| stack.serving.port());
        bound_port.is_some()
    });
    let port = bound_port.expect("test cache stack binds a loopback port");

    let client = thread::spawn(move || {
        // 1. Sentinel check miss -> PUT -> GET hit.
        let (status, _, _) = http_roundtrip(port, "GET", "/sccache/.sccache_check", &[]);
        assert_eq!(status, 404);
        let (status, _, _) = http_roundtrip(port, "PUT", "/sccache/.sccache_check", b"sccache-check");
        assert_eq!(status, 201);
        let (status, _, body) = http_roundtrip(port, "GET", "/sccache/.sccache_check", &[]);
        assert_eq!(status, 200);
        assert_eq!(body, b"sccache-check");

        // 2. Multi-chunk streaming PUT (300 KiB > 64 KiB chunk) -> HEAD -> GET exact match.
        let payload_a: Vec<u8> = (0..300 * 1024).map(|i| u8::try_from(i % 251).expect("mod 251")).collect();
        let (status, _, _) = http_roundtrip(port, "PUT", "/sccache/a/b/c/abc001", &payload_a);
        assert_eq!(status, 201);
        let (status, content_len, head_body) = http_roundtrip(port, "HEAD", "/sccache/a/b/c/abc001", &[]);
        assert_eq!(status, 200);
        assert_eq!(content_len, Some(payload_a.len()));
        assert!(head_body.is_empty());
        let (status, _, got_a) = http_roundtrip(port, "GET", "/sccache/a/b/c/abc001", &[]);
        assert_eq!(status, 200);
        assert_eq!(got_a, payload_a);

        // 3. Preprocessor cache namespace.
        let (status, _, _) = http_roundtrip(port, "PUT", "/sccache/preprocessor/1/2/3/deadbeef", b"preproc");
        assert_eq!(status, 201);
        let (status, _, preproc) = http_roundtrip(port, "GET", "/sccache/preprocessor/1/2/3/deadbeef", &[]);
        assert_eq!(status, 200);
        assert_eq!(preproc, b"preproc");

        // 4. Second 300 KiB PUT exceeds 512 KiB limit -> evicts oldest (`abc001`), preserves `.sccache_check`.
        let payload_b: Vec<u8> = (0..300 * 1024).map(|i| u8::try_from((i * 7) % 251).expect("mod 251")).collect();
        let (status, _, _) = http_roundtrip(port, "PUT", "/sccache/d/e/f/def002", &payload_b);
        assert_eq!(status, 201);

        // 5. Invalid / non-hex keys rejected by router with 404; oversized entry rejected with 413.
        let (status, _, _) = http_roundtrip(port, "GET", "/sccache/g/h/i/nothex", &[]);
        assert_eq!(status, 404);
        let (status, _, _) = http_roundtrip(port, "GET", "/sccache/a/b/c/../secret", &[]);
        assert_eq!(status, 404);
        let too_big = vec![0x5a_u8; 401 * 1024];
        let (status, _, _) = http_roundtrip(port, "PUT", "/sccache/0/0/0/000001", &too_big);
        assert_eq!(status, 413);

        // 6. Concurrent GETs from two parallel threads.
        let p1 = payload_b;
        let t1 = thread::spawn(move || {
            let (status, _, body) = http_roundtrip(port, "GET", "/sccache/d/e/f/def002", &[]);
            assert_eq!(status, 200);
            assert_eq!(body, p1);
        });
        let t2 = thread::spawn(move || {
            let (status, _, body) = http_roundtrip(port, "GET", "/sccache/.sccache_check", &[]);
            assert_eq!(status, 200);
            assert_eq!(body, b"sccache-check");
        });
        t1.join().expect("reader 1 completes");
        t2.join().expect("reader 2 completes");

        // 7. Evicted key is gone (404).
        let (status, _, _) = http_roundtrip(port, "GET", "/sccache/a/b/c/abc001", &[]);
        assert_eq!(status, 404);
    });

    waiting::until(BUDGET, || {
        harness.step();
        client.is_finished()
    });
    client.join().expect("client assertions pass");

    Ok(())
}
