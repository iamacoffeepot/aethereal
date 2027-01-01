# ADR-0066: Outbound TLS and HTTPS

- **Status:** Proposed
- **Date:** 2026-12-04

## Context

`aethereal-tcp` (ADR-0033) and `aethereal-http` (ADR-0035) provide raw TCP/Unix sockets and an HTTP/1.1 client (`Http` / `Client`) with keep-alive, chunked transfer decoding, and credit-paced response streaming (`Receiving`). Both ADRs deliberately deferred TLS: a local hub serving MCP on loopback did not need encryption.

Reaching external services — LLM APIs (such as Anthropic's Messages API with SSE streaming), GitHub, webhooks, and remote registries — requires outbound **TLS 1.3 / HTTPS** with:

- **Post-quantum readiness:** Hybrid post-quantum key exchange (**`X25519MLKEM768`**, NIST FIPS 203 ML-KEM-768 + X25519) negotiated and preferred by default in TLS 1.3, with automatic fallback for classical peers.
- **Correct platform trust verification:** Respecting OS trust/distrust policies, enterprise CAs, and revocation rather than shipping stale hardcoded root bundles — while still allowing injected extra roots for self-signed loopback tests and private hubs.
- **No step-barrier stalls (ADR-0011):** Certificate chain verification on macOS (`Security.framework`) can perform blocking OS/OCSP work, and asymmetric handshakes take ~0.5–2 ms; handshakes must never run on the engine's step thread.
- **Minimal workspace build cost and browser cleanliness (ADR-0001, ADR-0034):** Native C/assembly crypto libraries (`aws-lc-sys`) do not build on `wasm32-unknown-unknown` and should not be compiled by `aethereal-http`, `aethereal-tcp`, `aethereal-chassis-browser`, or guest bundles.

Inbound HTTPS server termination (`Stack` listening over TLS) is explicitly **out of scope** for this ADR: inbound public traffic is expected to terminate at a reverse proxy (such as nginx) in front of the hub's HTTP stack. The transport layering below leaves room to add inbound TLS later on the same crate without redesign.

What is already decided and leaned on here:

- **TCP byte streams** (ADR-0033: `Tcp`, `Connect`, `Dialed`, `Framing`, `Reading` stream of `Frame`, `Writing` protocol with `Write`/`Finish`/`Shut`, `HungUp`, `HostName`).
- **HTTP client** (ADR-0035: `Http`, `Client`, `Peer`, `Connect`, `Fetch`, `Receiving`, `Host` framing, `Streams::part_held` / `grant` credit backpressure).
- **Resources, jobs, host services, and wire strings** (ADR-0010, ADR-0016, ADR-0017, ADR-0018, ADR-0022, ADR-0028, ADR-0029, ADR-0034, ADR-0042, ADR-0062: `Resource`, `Handle<R>`, `Given<R>`, `ProtocolRef`, `Runner::Compute`, `Sleep`, `Services`, `Bytes`, `Utf8`, `FixedStr`).

## Decision

**Add a zero-crypto capability crate, `aethereal-tls`, layered directly above `aethereal-tcp`. Its `Tls` root spawns a `TlsDialed` child actor per outbound connection that runs the TLS handshake off-step on `Runner::Compute` over a host-provided `TlsConnector` service (ADR-0034) and, once open, exposes the exact same `Reading` and `Writing` protocols as `aethereal_tcp::Dialed` using an actor-owned `Handle<TlsSession>` resource. Generalize `aethereal-http`'s `Client` to speak `Reading` + `Writing` via `ProtocolRef` and add `Peer::Tls { host, port }`. Implement `TlsConnector` and `Bootstrap<Headless> for Tls` in `aethereal-chassis-headless` using `rustls` + `aws-lc-rs` (non-FIPS, `X25519MLKEM768` preferred by default) + `rustls-platform-verifier`.**

```text
Caller
  │  Http::Connect { peer: Peer::Tls { host, port } }
  ▼
Http (aethereal-http, crypto-free, browser-clean)
  │  asks Tls::Connect { host, port, alpn: ["http/1.1"], framing: Chunks }
  ▼
Tls (aethereal-tls, crypto-free, depends = [Tcp])
  │  1. asks Tcp::Connect { host, port, framing: Chunks }
  │  2. spawns TlsDialed on the Dialed connection (single reader on Dialed)
  │  3. TlsDialed runs TLS handshake off-step on Runner::Compute
  │  4. once handshake succeeds, Tls answers Connected::Open { connection: ActorRef<TlsDialed>, .. }
  ▼
TlsDialed (child of Tls) — serves Reading + handles Writing (exact protocols of tcp::Dialed)
  ▲
  │  plaintext Frame stream (credit-paced) & Write { parts }
Http::Client (holds aethereal_tcp::Transport { reading, writing } — works identically for Tcp, Unix, and Tls)
```

### 1. Crate layout and host-service split (ADR-0034)

- **`crates/aethereal-tls`** (depends only on `aethereal-actor`, `aethereal-data`, `aethereal-tcp` — **zero crypto dependencies**, compiles cleanly to `wasm32-unknown-unknown`):
  - Defines `Tls` root (`path::<Tls>(())`, `depends(Tcp)`), `TlsDialed` child (`#[actor(parent = Tls, key = u64)]`), `TlsSettings`, mail types (`Connect`, `Connected`, `TlsUnreached`, `TlsFailure`, `AlpnProtocol`), and the host service trait `TlsConnector` + `Resource` wrapper `TlsSession(Box<dyn TlsStream>)`.
  - Reads and writes the TCP connection beneath it through `aethereal_tcp::Transport` (below), so `TlsDialed` holds no `ActorRef<Dialed>` of its own and runs over anything that reads and writes as a dialed connection does.
  - Unit and `aethereal-substrate` harness tests run in milliseconds using an in-memory mock `TlsConnector`. A `scripted` feature, enabled only by tests (this crate's and `aethereal-http`'s), holds that connector, a `Wire` actor that serves `Reading` and `Writing` in memory, and the carrier a test's root dials through (`TlsConfig::carried`, answered with `Carried { transport, peer }`). A program's `TlsConfig` (`TlsConfig::new(settings)`) has no such seam: its connections are always carried by `Tcp`.
- **`crates/aethereal-http`** (still crypto-free, `impl<H: Host> Bootstrap<H> for Http` unchanged):
  - Depends on `aethereal-tls` for mail/actor types only.
  - Generalizes `ClientConfig` from `ActorRef<Dialed>` to `aethereal_tcp::Transport { reading: ProtocolRef<Streamed<Reading>>, writing: ProtocolRef<Writing> }`, which `aethereal-tcp` defines (`Transport::of_dialed`, `Transport::of_accepted`, `Transport::new`) and `TlsDialed` shares (`TlsDialed::transport`), so `Client` speaks identically to `tcp::Dialed` and `tls::TlsDialed`.
  - Adds `Peer::Tls { host: HostName, port: u16 }` and `Unreached::Tls(TlsFailure)`.
  - If `Tls` is not running in a program (e.g., browser hosts or plain-HTTP hosts), `Http::Connect` with `Peer::Tls` cleanly answers `Connected::Unavailable`.
  - Formats the HTTP `Host` header per RFC 9110 §7.2, omitting the default port `:443` for `Peer::Tls` (so `Peer::Tls { host: "api.anthropic.com", port: 443 }` sends `Host: api.anthropic.com`).
- **`crates/aethereal-chassis-headless`** (`cfg(not(target_arch = "wasm32"))`):
  - Implements `RustlsConnector` (`impl TlsConnector`) and `Bootstrap<Headless> for Tls` using `rustls` + `aws-lc-rs` + `rustls-platform-verifier`.
  - `aethereal-chassis-browser`, all `wasm32` guests, `aethereal-http`, `aethereal-tcp`, `aethereal-bloomery-journal`, `aethereal-bloomery-program`, and `aethereal-bloomery-reactor` never compile `aws-lc-sys`.

### 2. Actor topology, handshake lifecycle, and zero stream-transfer hacks

```rust
pub struct AlpnProtocol(FixedStr<64>); // validated non-empty ASCII token/protocol bytes

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.connect")]
pub struct Connect {
    pub host: HostName,
    pub port: u16,
    pub alpn: Vec<AlpnProtocol>,
    pub framing: Framing,
}

#[derive(Debug, Bound)]
#[kind(name = "aether.tls.connected")]
pub enum Connected {
    Open {
        connection: ActorRef<TlsDialed>,
        peer: SocketAddress,
        alpn: Option<AlpnProtocol>,
    },
    Unreached(TlsUnreached),
    Full,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.unreached")]
pub enum TlsUnreached {
    Unresolved,
    Refused,
    TcpFull,
    TcpUnavailable,
    Handshake(TlsFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.failure")]
pub enum TlsFailure {
    InvalidName,
    CertificateRejected,
    ProtocolError,
    UnexpectedEof,
    TimedOut,
    TooLarge,
    Unavailable,
}
```

**Single-reader handshake design:** Because `aethereal_tcp::Dialed` allows only one `Reading` stream and shuts itself if its reader ends (ADR-0033), **`TlsDialed` itself owns the `Dialed` connection from the moment TCP connects**:

1. Caller asks `Tls` (`path::<Tls>(())`) to `Connect`; `Tls` holds the request (`turn.hold`), checks `most_connections`, and asks `Tcp::Connect { host, port, framing: Framing::Chunks { most_bytes: settings.chunk_bytes } }`.
2. When `Tcp` answers `Open { connection: ActorRef<Dialed>, peer }`, `Tls` spawns `TlsDialed` with `(Transport::of_dialed(connection), host, alpn, framing, handshake_limits)`. `TlsDialed` is the sole actor that opens `Reading` on `Dialed`.
3. `TlsDialed` begins in `Phase::Handshaking`:
   - Runs a `TlsOpen` job on `Runner::Compute` (calling `TlsConnector::connect`, returning `Given<TlsSession>` + initial `ClientHello` ciphertext `Bytes`), writes `ClientHello` to `Dialed`, and starts a `Sleep` deadline (`handshake_within_millis`).
   - As each ciphertext `Frame` arrives from `Dialed`, `TlsDialed` hands its `Handle<TlsSession>` and ciphertext `Bytes` into a `TlsHandshakeStep` job on `Runner::Compute` (enforcing `most_handshake_bytes`), flushing any outbound handshake ciphertext to `Dialed`.
   - Once the handshake completes, `TlsDialed` flushes final handshake ciphertext (e.g., client `Finished`), buffers any early TLS 1.3 plaintext that arrived alongside `Finished`, moves to `Phase::Open`, and notifies `Tls` (`HandshakeReady { key, alpn }`).
   - If the handshake fails, times out, or hits EOF, `TlsDialed` best-effort flushes any TLS alert bytes, sends `Shut` to `Dialed`, notifies `Tls` (`HandshakeFailed { key, reason }`), and closes itself.
4. Only on `HandshakeReady` does `Tls` answer the caller's held `Connect` with `Connected::Open { connection: ActorRef<TlsDialed>, peer, alpn }`. From the caller's perspective, a `TlsDialed` is already authenticated and open from its first turn (mirroring `tcp::Dialed`).
5. `Tls` watches each caller (`turn.watch`) and sends `Shut` to any `TlsDialed` opened for a caller that ends (including one still handshaking).

### 3. Steady-state I/O, backpressure, and TLS shutdown semantics

Once `Phase::Open`, `TlsDialed` owns its `Handle<TlsSession>` `Resource` directly (zero `Mutex`es, zero per-connection threads):

- **In-turn symmetric record crypto:** Symmetric TLS record encrypt/decrypt (`AES-GCM` / `ChaCha20-Poly1305`) takes ~10–50 µs per 16 KiB record with zero syscalls and zero blocking, so `TlsDialed` runs it directly in its turn (`turn.open(&mut session)`), avoiding job-hop latency on streamed responses (such as SSE token chunks). Post-handshake TLS 1.3 messages (e.g., `NewSessionTicket`, `KeyUpdate`) are processed inline and any reply records flushed to `Dialed`.
- **Credit-paced backpressure (ADR-0017):** `TlsDialed` takes ciphertext `Frame`s from `Dialed` with `part_held`, decrypts into its framing buffer while the consumer's `Reading` stream has credit, emits whole `Frame`s (`Chunks` or `LengthPrefixed`), and grants credit back to `Dialed` only when more ciphertext is needed to make progress. A slow HTTP reader stalls `TlsDialed`, which stalls `Dialed`, which closes the TCP window end-to-end.
- **Bounded writes (`Writing` protocol):** On `Write { parts }`, `TlsDialed` answers `Wrote::Full` immediately if the write would take what it holds unsent past `most_unsent_bytes`, unless it holds nothing, when it takes a write of any size, by the rule a TCP connection keeps (ADR-0033): a request larger than the limit is otherwise never sent. It queues what it takes as the caller's own blobs, uncopied (applying the `LengthPrefixed` prefix if configured), and answers each write `Wrote::Sent` once `Dialed` has written all of it.
- **One piece of ciphertext at a time:** `TlsDialed` encrypts at most 256 KiB of what is queued in a turn, forwards it to `Dialed` as one `Write`, and encrypts the next piece only once `Dialed` answers that one `Sent`. So a body of many megabytes is never held a second time as ciphertext, no turn encrypts more than 16 records, and `Dialed`, holding nothing else, never answers `Full`, which no TLS stream could recover from. Replies to post-handshake messages wait in the session and go out ahead of the next piece.
- **Half-close (`Finish`) and truncation protection:**
  - `Finish` queues a TLS `close_notify` alert after all pending plaintext writes, sends it to `Dialed` with the last of them, and sends `Dialed::Finish` (closing the write half while keeping the read half open for the peer's response).
  - A peer that sends a valid TLS `close_notify` ends the consumer's `Reading` stream with `HungUp::Peer`.
  - A peer that closes TCP *without* sending `close_notify` is treated as a truncation error (`UnexpectedEof`) and ends `Reading` with `HungUp::Reset`, never `HungUp::Peer`.

### 4. Host service trait and native crypto stack

```rust
/// Sans-IO TLS client session state owned as an actor `Resource` (ADR-0010).
pub trait TlsStream: Send + 'static {
    fn feed_ciphertext(&mut self, bytes: &[u8]) -> Result<(), TlsFailure>;
    fn drain_ciphertext(&mut self, out: &mut Vec<u8>) -> Result<(), TlsFailure>;
    fn read_plaintext(&mut self, out: &mut Vec<u8>, limit: usize) -> Result<PlaintextRead, TlsFailure>;
    fn write_plaintext(&mut self, bytes: &[u8]) -> Result<usize, TlsFailure>;
    fn send_close_notify(&mut self);
    fn is_handshaking(&self) -> bool;
    fn alpn_protocol(&self) -> Option<&[u8]>;
}

pub struct TlsSession(Box<dyn TlsStream>);
impl Resource for TlsSession {}

/// Host service creating TLS client sessions (ADR-0034).
pub trait TlsConnector: Send + Sync + 'static {
    fn connect(&self, host: &str, alpn: &[&str]) -> Result<TlsSession, TlsFailure>;
}
```

Native implementation in `crates/aethereal-chassis-headless/src/tls/`:

- **Protocol:** `rustls` (TLS 1.3 + TLS 1.2 fallback, pure Rust sans-IO, `Apache-2.0 OR ISC OR MIT`).
- **Crypto provider:** `aws-lc-rs` (non-FIPS default: pre-generated bindings, compiles via `cc` without CMake/Go/bindgen on Linux `x86_64`/`aarch64` and macOS; enables and prefers hybrid post-quantum **`X25519MLKEM768`** by default in TLS 1.3). `aws-lc-sys`'s licence expression no longer names `OpenSSL`, so it needs no exception; the one crate-scoped exception in `deny.toml` is `CDLA-Permissive-2.0` for `webpki-root-certs`, the verifier's bundle of roots, which it depends on only on `wasm32`, where nothing here builds it.
- **Certificate verification:** `rustls-platform-verifier` (`MIT OR Apache-2.0`): uses Apple `Security.framework` on macOS and system CA bundles via `rustls-webpki` on Linux, respecting OS trust/distrust policies and enterprise CAs. Supports optional `extra_root_certs` (PEM/DER) in native `TlsBootSettings` for loopback integration tests and private hubs.
- **Zero mutexes:** `RustlsConnector` builds an immutable `Arc<rustls::ClientConfig>` once at boot (cached across all connections); per-connection `rustls::ClientConnection` state lives solely inside `TlsSession` owned by `TlsDialed`.

### 5. Settings (ADR-0028)

```rust
#[settings]
pub struct TlsSettings {
    pub most_connections: u32,       // default: 128
    pub chunk_bytes: u32,            // default: 16384 (ciphertext chunk size read from Tcp)
    pub window: u32,                 // default: 8 (credit window granted to Tcp::Dialed)
    pub most_unsent_bytes: u32,      // default: 262144 (256 KiB of plaintext held unsent; one write of any size when none is)
    pub most_handshake_bytes: u32,   // default: 65536 (64 KiB cap on peer handshake records)
    pub handshake_within_millis: u32, // default: 10000 (10 s handshake deadline)
}
```

Section name: `tls`.

## Consequences

- **Post-quantum HTTPS out of the box:** Outbound `Peer::Tls` connections negotiate TLS 1.3 with `X25519MLKEM768` preferred by default, ready for 2027 post-quantum requirements.
- **Zero crypto cost outside native chassis:** `aethereal-tls`, `aethereal-http`, `aethereal-tcp`, `aethereal-chassis-browser`, and all `wasm32` guests never depend on or compile `rustls` or `aws-lc-sys`. Cold build cost (~20–40 s) is paid only by native chassis builds once per `Cargo.lock` update.
- **Zero step-thread blocking:** Handshakes (including macOS `Security.framework` verification) run off-step on `Runner::Compute`; steady-state symmetric crypto runs in-turn with zero job-hop overhead for streamed responses like SSE.
- **Full `Http::Client` reuse:** `Fetch`, `Receiving` streaming, chunked decoding, keep-alive, and credit backpressure all work identically over HTTPS via `Peer::Tls`.
- **Scope boundary (explicit):** Inbound TLS server termination (`Stack` over TLS) is deferred; public inbound endpoints sit behind a reverse proxy (e.g., nginx). HTTP/2 (`h2`) is also deferred; HTTP/1.1 is negotiated explicitly via ALPN `["http/1.1"]`.

## Phased delivery

1. **PR 1 — ADR-0066 (`docs/adr/0066-tls-and-https.md`).**
2. **PR 2 — Zero-crypto `aethereal-tls` crate and `Peer::Tls` in `aethereal-http`:**
   - `aethereal-tls`: `Tls` root, `TlsDialed` child (off-step `Runner::Compute` handshake + in-turn symmetric records, credit backpressure, `close_notify`, truncation detection, deadline & size caps), `TlsConnector` / `TlsSession` service & resource seam, and `aethereal-substrate` harness tests with an in-memory mock `TlsConnector`.
   - `aethereal-tcp`: `Transport { reading, writing }`, shared by `TlsDialed` and `Http::Client`.
   - `aethereal-http`: generalize `Client` to `aethereal_tcp::Transport`, add `Peer::Tls { host, port }`, RFC 9110 default-port `Host` formatting, `Unreached::Tls`, and substrate harness tests.
3. **PR 3 — Native `rustls` + `aws-lc-rs` + `rustls-platform-verifier` backend in `aethereal-chassis-headless`:**
   - Crate-scoped `webpki-root-certs` licence exception in `deny.toml`.
   - `RustlsConnector`, `Bootstrap<Headless> for Tls`, optional `extra_root_certs` for tests/private hubs.
   - Loopback TLS 1.3 + HTTPS integration tests in `crates/aethereal-chassis-headless/tests/tls.rs` (verifying `X25519MLKEM768` negotiation, `Fetch`, streamed chunked/SSE `Receiving`, keep-alive, cert/SNI rejection, handshake timeout, `close_notify`, and truncation `UnexpectedEof` -> `HungUp::Reset`).
