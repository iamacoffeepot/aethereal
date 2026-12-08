# ADR-0067: Secrets

- **Status:** Proposed
- **Date:** 2026-12-04

## Context

With `Journal` (ADR-0063), `Driver` / `Sampled` `Programs` (ADR-0064), `Views` / `Reactors` (ADR-0065), and outbound TLS 1.3 / HTTPS (ADR-0066) on `main`, Aethereal is ready to connect capabilities to external services — LLM APIs (Anthropic), Git remotes, container registries, databases, webhook signers, and managed sessions.

All of those require credentials, and Aethereal's architecture creates requirements that naive configuration or actor-readable stores cannot meet:

- **Secrets must never enter `Journal`, `Files`, `Store`, logs, or actor records:** `Journal` is an immutable append-only audit log; `Files` is readable by actors across namespaces; `aethereal-sessions` already requires that credentials never live in `Files`, a setting's value, an argument, a log line, or a record (ADR-0057).
- **WASM `Programs`, `Reactors`, `Views`, and guest actors must never see raw secret bytes:** Synthesized or prompt-injected WASM code must not be able to exfiltrate an API key to an attacker's host, dump it in a `Fault` detail, or stage it into a `Journal` artifact.
- **Secrets are not just an HTTP concern:** Outbound HTTPS (`x-api-key`, `Bearer`, `Basic`), Git (`PAT`s, SSH keys), Docker / Sessions (container env / registry auth), databases, and HMAC webhook signers all need one established, protocol-agnostic vault pattern — while each consuming capability injects secrets on demand at its own boundary without storing them.
- **No step-barrier stalls (ADR-0011) and zero crypto cost outside native chassis (ADR-0034):** Disk I/O, AEAD decryption, and future OS keychain lookups must run off-step on `Runner::Io`, and `aethereal-secrets` itself must stay crypto-free and `wasm32`-clean (reusing `aws-lc-rs` already present in `aethereal-chassis-headless`).

What is already decided and leaned on here:

- **Resources, guards, and off-step jobs** (ADR-0010, ADR-0018, ADR-0058, ADR-0059: `Resource`, `Handle<R>`, `Given<R>`, `Guard` / `Checks`, `Runner::Io`, `Running::service`).
- **Host services and bootstrapping** (ADR-0022, ADR-0028, ADR-0029, ADR-0034: `path::<L>`, `#[settings]`, `Bootstrap<H>`, `Services`).
- **Process trust boundary** (ADR-0057: the hub owns host credentials; spawned engines do not hold them).
- **Wire strings and mail limits** (ADR-0042, ADR-0062: `Str`, `FixedStr`, `BoundedStr`, `Bytes`).
- **Native crypto already present** (ADR-0066: `aws-lc-rs` in `aethereal-chassis-headless`, zero additional C compile cost).

## Decision

**Add a protocol-agnostic, zero-crypto capability crate `aethereal-secrets` exposing a host service `SecretStore` (ADR-0034) and a singleton root actor `Secrets` (`path::<Secrets>(())`). Raw secret bytes are never readable over actor mail (`ReadSecret` does not exist): native boundary capabilities access secrets strictly through a closure-scoped borrow `SecretStore::use_secret(name, scope, f)` that zeroizes decrypted bytes as soon as `f` returns, while mutating handlers on `Secrets` are guarded by `type From = SecretAdmin` (checking an explicit `KindId` allowlist via a new `Sender::is_native_actor(KindId)` guard helper in `aethereal-actor`, empty by default) and accept writes via a non-serializable `Given<SecretInput>` `Resource` (ADR-0010). `aethereal-chassis-headless` implements `SecretStore` and `Bootstrap<Headless> for Secrets` with an envelope-encrypted `FileVault` (`AES-256-GCM` via `aws-lc-rs`, authenticating both policy and value, locked via a companion `.lock` file), an ephemeral in-memory tier, and an optional read-only external overlay (systemd `CREDENTIALS_DIRECTORY` / `0600` file).**

```text
Untrusted / WASM (Programs, Reactors, Views, Guests)
  │  passes opaque SecretName only — NEVER sees secret bytes
  ▼
Trusted Native Capability (e.g. Https injector, Git, Sessions, HMAC signer)
  │  in a Runner::Io job inside the same trusted host process, on demand (never caches secret):
  │  1. job.service::<dyn SecretStore>()?.use_secret(name, scope, |bytes| { ... })
  │     (vault checks SecretPolicy::allows(scope), decrypts, runs closure, zeroizes)
  │  2. injects into outbound wire buffer (e.g. TLS HTTP header) & drops buffer
  │  3. optionally scrubs uncompressed error/response via scrub_secret(name, scope, &mut body)
  ▼
NativeSecretStore (aethereal-chassis-headless, owned by one trusted host process)
  ├── Ephemeral tier   (RAM-only, zeroized on drop, never written to disk)
  ├── FileVault        (0600 atomic file + companion .lock flock, AES-256-GCM + policy-bound AAD)
  └── External overlay (read-only systemd CREDENTIALS_DIRECTORY / 0600 file)

Secrets Root Actor (path::<Secrets>(()))
  ├── ListSecrets / DescribeSecret   [From = Anyone]      -> SecretMeta ONLY (never bytes)
  └── PutSecret(Given<SecretInput>) / UpdateSecretPolicy / DeleteSecret
                                     [From = SecretAdmin] -> Runner::Io -> SecretStore
      (NO ReadSecret handler)
```

### 1. Protocol-agnostic data model (`crates/aethereal-secrets`)

`crates/aethereal-secrets` uses `#![forbid(unsafe_code)]`, builds cleanly for `wasm32-unknown-unknown`, and depends only on `aethereal-actor`, `aethereal-data`, and `zeroize` (`MIT OR Apache-2.0`, already in `Cargo.lock` under an allowed license). It has **zero** HTTP, Git, Docker, or crypto dependencies.

```rust
/// Validated hierarchical secret identifier: 1..=64 bytes, `/`-separated segments each matching `KeyName::spells`
/// (e.g. `"anthropic/api-key"`, `"github/pat"`, `"sessions/claude"`).
pub struct SecretName(FixedStr<64>);

/// Validated non-empty ASCII scope tag: 1..=320 bytes, no whitespace or control characters.
/// Wide enough to hold a scheme prefix plus a full 255-byte `HostName` and `:65535` port
/// (e.g. `"https:api.anthropic.com"`, `"https:internal.example:8443"`, `"git:github.com"`, `"sessions:claude"`).
pub struct SecretScope(BoundedStr<320>);

/// Monotonic revision allocated from a vault-wide counter on every write or policy update
/// (never a raw hash of secret bytes, and never reset on delete).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.secrets.version")]
pub struct SecretVersion(pub u64);

/// Generic access policy attached to a secret: `aethereal-secrets` enforces scope matching without knowing
/// protocol semantics. Empty `allowed_scopes` denies all uses until explicitly scoped.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.policy")]
pub struct SecretPolicy {
    pub allowed_scopes: Vec<SecretScope>,
    pub description: Str,
}

/// Where a secret lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.source")]
pub enum SecretSource {
    /// Persisted in the encrypted local vault.
    Vault,
    /// Held in RAM only; dropped and zeroized when the host exits.
    Ephemeral,
    /// Loaded read-only from an external host source (e.g. systemd credentials).
    External,
}

/// Requested persistence when writing a secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.retention")]
pub enum SecretRetention {
    Persistent,
    Ephemeral,
}

/// Safe metadata returned by `ListSecrets` and `DescribeSecret` — never carries secret bytes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.meta")]
pub struct SecretMeta {
    pub name: SecretName,
    pub version: SecretVersion,
    pub policy: SecretPolicy,
    pub source: SecretSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.error")]
pub enum SecretError {
    NotFound,
    ScopeDenied,
    ReadOnly,
    Locked,
    Invalid,
    Io,
    Unavailable,
}
```

- **Explicit exact scope matching:** `SecretPolicy::allows(&self, scope: &SecretScope)` checks exact membership in `allowed_scopes` (no implicit wildcards). Consuming capabilities construct canonical scopes — for example, outbound HTTPS over `Peer::Tls` uses `https:<host>` for default port 443 and `https:<host>:<port>` for non-443 ports; Git uses `git:<host>`; Sessions uses `sessions:<name>`; HMAC signers use `hmac:<name>`.
- **Global monotonic versions:** `SecretVersion` is allocated from a vault-wide monotonic `next_version: u64` counter that never resets on `delete`. Deleting and re-creating a secret with the same `SecretName` always receives a strictly higher `SecretVersion`, so an AAD is never reused.

### 2. Keeping secret bytes out of actor state, mail, and blobs

Two compile-time seams prevent secret bytes from escaping the vault into actor state or `Journal`:

1. **Closure-scoped reads (`use_secret`) and per-secret scrubbing (`scrub_secret`):**
   ```rust
   /// Host service providing scoped, on-demand secret access and single-secret scrubbing (ADR-0034).
   pub trait SecretStore: Send + Sync + 'static {
       fn list(&self) -> Result<Vec<SecretMeta>, SecretError>;
       fn describe(&self, name: &SecretName) -> Result<Option<SecretMeta>, SecretError>;

       /// Checks `policy.allows(scope)`, decrypts the secret into a temporary zeroizing buffer, invokes `f`
       /// synchronously with the borrowed slice, and immediately zeroizes the buffer on return (or unwind).
       fn use_secret(
           &self,
           name: &SecretName,
           scope: &SecretScope,
           f: &mut dyn FnMut(&[u8]),
       ) -> Result<(), SecretError>;

       /// Decrypts only the named secret (after checking `policy.allows(scope)`), replaces occurrences of its
       /// bytes (for secrets >= 8 bytes, plus base64 and URL-encoded forms) inside `buf` with `[REDACTED]`,
       /// zeroizes the plaintext immediately, and returns the replacement count.
       fn scrub_secret(
           &self,
           name: &SecretName,
           scope: &SecretScope,
           buf: &mut Vec<u8>,
       ) -> Result<usize, SecretError>;

       fn put(
           &self,
           name: SecretName,
           input: SecretInput,
           policy: SecretPolicy,
           retention: SecretRetention,
       ) -> Result<SecretVersion, SecretError>;

       fn update_policy(&self, name: &SecretName, policy: SecretPolicy) -> Result<SecretVersion, SecretError>;
       fn delete(&self, name: &SecretName) -> Result<bool, SecretError>;
   }
   ```
   - `use_secret` lends `&[u8]` strictly inside a synchronous closure and zeroizes on return (or unwind), so no caller can hold an owned secret handle across `.await` points or store it in actor state.
   - `scrub_secret` is **scoped to the single secret that was injected for that call** — avoiding whole-vault decryption per response and avoiding keeping plaintexts resident in RAM.

2. **Non-serializable `Resource` for writes (`SecretInput`):**
   ```rust
   /// Write-only secret bytes transferred into `Secrets::PutSecret` as a `Resource` (ADR-0010).
   /// Implements neither `Plain`, `Encode`, `Decode`, `Clone`, nor `Display`; `Debug` prints only byte length;
   /// underlying bytes are zeroized on drop.
   pub struct SecretInput(Zeroizing<Vec<u8>>);

   impl Resource for SecretInput {}
   ```
   - **How bytes become a `SecretInput`:**
     - **Host provisioning (zero mail exposure):** External overlays (`CREDENTIALS_DIRECTORY` / `0600` files) and local host CLI/boot provisioning construct `SecretInput` directly inside native host code and call `SecretStore::put` without ever crossing actor mail.
     - **Interactive desktop UI writes (e.g., Bloomery settings):** A compiled-in native admin UI actor receives the human-entered bytes from its local UI input boundary, immediately wraps them into `SecretInput` (`turn.keep` / `turn.give`), and zeroes its temporary input buffer. From that point onward, `Given<SecretInput>` travels by opaque seat ticket and never enters `Secrets`'s mail payloads, blob pools, or replay logs.
     - **No LLM-callable MCP `PutSecret` tool:** Secrets must not be set via an MCP tool that an LLM calls with secret arguments, because tool arguments are recorded in session transcripts.

### 3. The `Secrets` root actor (`path::<Secrets>(())`) and `SecretAdmin` guard (ADR-0058)

`aethereal-secrets` cannot import concrete admin actor types from `aethereal-hub` or `aethereal-chassis-bloomery`, so `Secrets` verifies mutating senders against a runtime `Vec<KindId>` allowlist. Because `Sender::sent_as` is private and a guest `.wasm` module supplies its own `KindId` in its `aethereal.declared` section (ADR-0015), checking `KindId` alone would allow a hostile guest to spoof a native admin's `KindId`.

To close both gaps cleanly, **`aethereal-actor` adds `Sender::is_native_actor(&self, actor_type: KindId) -> bool`** (reading `Declared::is_native()`, which checks the unforgeable host-stamped `Takes::Listed` variant — never `Takes::ListedByGuest` — alongside `declared.id() == actor_type`).

```rust
pub struct SecretsConfig {
    /// Native actor type `KindId`s admitted by `SecretAdmin` for mutating handlers (`PutSecret`,
    /// `UpdateSecretPolicy`, `DeleteSecret`). Empty by default: no actor may mutate secrets or widen scopes over
    /// mail unless the host program explicitly lists its compiled-in native admin actor(s) here.
    pub admins: Vec<KindId>,
}

pub struct ListSecrets;
pub struct DescribeSecret { pub name: SecretName }
pub struct PutSecret {
    pub name: SecretName,
    pub input: Given<SecretInput>,
    pub policy: SecretPolicy,
    pub retention: SecretRetention,
}
pub struct UpdateSecretPolicy { pub name: SecretName, pub policy: SecretPolicy }
pub struct DeleteSecret { pub name: SecretName }
```

| Handler | `type From` guard (ADR-0058) | Behaviour |
|---|---|---|
| `ListSecrets` | `Anyone` | Returns `Vec<SecretMeta>` (names, versions, scopes, descriptions — never bytes). |
| `DescribeSecret` | `Anyone` | Returns `Option<SecretMeta>` (never bytes). |
| `PutSecret` | `SecretAdmin` | Checks `secrets.admins.iter().any(\|&id\| sender.is_native_actor(id))`; refused mail is dropped (and `Given<SecretInput>` dropped & zeroized). |
| `UpdateSecretPolicy` | `SecretAdmin` | Same `SecretAdmin` check — no guest or unapproved actor can widen `allowed_scopes`. |
| `DeleteSecret` | `SecretAdmin` | Same `SecretAdmin` check. |

- **No `ReadSecret` handler:** No actor — native or guest — can send mail asking `Secrets` for secret bytes.
- **Off-step `Runner::Io` execution:** Every `Secrets` handler delegates to a `Runner::Io` job calling `job.service::<dyn SecretStore>()`, holding zero secret bytes in `Secrets`'s actor state.
- **In-memory test backend (`memory` feature):** `MemorySecretStore` (behind `#[cfg(feature = "memory")]`, mirroring `aethereal-bloomery-journal/memory`) implements `SecretStore` with zero crypto or disk I/O for millisecond `aethereal-substrate` harness tests.

### 4. Native backend (`crates/aethereal-chassis-headless/src/secrets/`)

Reuses `aws-lc-rs` already compiled by `aethereal-chassis-headless` (ADR-0066) — **zero new crypto dependencies or build cost**:

- **Process ownership & companion lock file:**
  - **One trusted host process owns a given `FileVault` path**, and **`Driver` plus its outbound capability injectors (such as HTTPS) run in that same trusted host process** so their `Runner::Io` jobs reach `job.service::<dyn SecretStore>()` in-process.
  - In hub-and-engines deployments (ADR-0057), the **hub** is that trusted process; spawned engines do not bootstrap `FileVault` or hold host credentials. Standalone desktop/Bloomery owns its own local vault file.
  - On Unix, `FileVault::open` acquires a non-blocking exclusive advisory file lock (`flock`) on a dedicated **companion `.lock` file** (e.g., `<vault>.lock`) that is **never renamed or unlinked** — never on the vault file itself, whose atomic rename would leave an `flock` stranded on the old unlinked inode. Boot fails cleanly if another process already holds the lock.
- **Encrypted `FileVault` (`SecretRetention::Persistent`):**
  - **Envelope encryption:** Generates a random 256-bit Data Encryption Key (DEK) wrapped by the host's 256-bit Master Key (KEK) via `AES-256-GCM`, enabling O(1) KEK rotation without re-encrypting every secret entry.
  - **Per-entry AEAD authenticating both value and policy:** Each entry's secret bytes are encrypted with the DEK using `AES-256-GCM` and a fresh random 96-bit nonce, with Additional Authenticated Data (AAD) bound to **`(format_version, name, version, canonical_policy_bytes)`**.
    - Keeping `SecretMeta` (`name`, `version`, `policy`) readable in the vault file allows `list()` / `describe()` without decrypting values, while binding `canonical_policy_bytes` into the AAD guarantees that an attacker with disk write access (without the KEK) cannot forge a modified `allowed_scopes` without failing AEAD authentication on `use_secret` (and `update_policy` re-encrypts the entry with a fresh nonce and bumped `SecretVersion`).
  - **Atomic `0600` persistence:** Writes to a sibling temporary file (`0600`), calls `fsync`, and atomically renames over the vault path while holding the companion `.lock` file. On Unix, refuses to open a vault file or keyfile that is group- or world-readable (`mode & 0o077 != 0`).
  - **Master KEK sourcing (no env vars, no CLI flags, no config literals):** Loaded at boot from, in order:
    1. systemd `CREDENTIALS_DIRECTORY` (`<dir>/<credential_name>`, `tmpfs` / `0400`), or
    2. a `0400`/`0600`-checked keyfile path named in settings.
    If neither is configured, `NativeSecretStore` still boots and serves `Ephemeral` secrets and read-only `External` overlays cleanly (returning `SecretError::Locked` for `Persistent` writes).
- **Ephemeral in-memory tier (`SecretRetention::Ephemeral`):** Stored only in zeroized host RAM inside `NativeSecretStore` (behind a `RwLock` held only during brief lookup/insert, never across I/O); dropped and zeroized on exit, never written to disk.
- **Optional read-only external overlay (`SecretSource::External`):** Loads static secrets from a configured systemd `CREDENTIALS_DIRECTORY` or `0600` file paired with an explicit scope policy map. Read-only (`put` / `update_policy` / `delete` returns `SecretError::ReadOnly`).
- **`Bootstrap<Headless> for Secrets`:** Section `"secrets"`, reads `SecretsBootSettings`, constructs `NativeSecretStore`, serves `Service::<dyn SecretStore>`, and starts the `Secrets` root.
- **Host provisioning tool (`aethereal-secrets`, run as `cargo xtask secrets`):** A native binary in the headless chassis that opens the vault through the same `NativeSecretStore::open` the host boots with, so the vault's lock refuses it while a host holds the vault. `init-key` makes a master key file (`0600`, 64 lowercase hexadecimal digits; refused over an existing file unless `--force`, which replaces it atomically); `set`, `list`, `describe`, `scope`, `delete`, and `rotate-kek` work on the vault. A secret's bytes are read from standard input alone — typed at a terminal with its echo off (`stty`), or piped — never from an argument, so they reach no shell history or process listing; nothing it prints holds a secret's or key's bytes. `xtask` forwards to it through `cargo run`, so `xtask` itself depends on no chassis crate.

### 5. On-demand injection pattern & `clippy.toml` caller lint

- **Injection middleware pattern (implemented per capability, outside `aethereal-secrets`):**
  - **Outbound HTTPS** (follow-up): a thin injection middleware / `Driver` `EffectHandler` takes `(Peer::Tls, Outgoing, SecretAuth)` — refusing plaintext `Peer::Tcp` — calls `SecretStore::use_secret(name, scope, |bytes| ...)` on `Runner::Io` to format the header for that single request, immediately drops the buffer, and runs uncompressed error/response bodies through `SecretStore::scrub_secret(name, scope, &mut body)` before returning them to WASM / `Journal`.
  - **Git, Docker, Sessions, HMAC signers** (follow-ups): follow the identical `use_secret(name, "<service>:<target>", ...)` on-demand pattern without caching secrets in actor state.
- **`clippy.toml` boundary lint:** Add `aethereal_secrets::SecretStore::use_secret` to `disallowed-methods` in `clippy.toml` (the exact mechanism already used to restrict `std::time` and `std::thread`). Only explicitly reviewed injection sites carry `#[allow(clippy::disallowed_methods, reason = "...")]`.

### 6. Security boundaries and honest limits

What this design **enforces**:
- **No secret reads by WASM or actors:** WASM `Programs`, `Reactors`, `Views`, and guest actors have no access to `SecretStore` and `Secrets` has no `ReadSecret` handler.
- **No policy tampering or guest spoofing over mail:** `PutSecret`, `UpdateSecretPolicy`, and `DeleteSecret` require `SecretAdmin` (`Sender::is_native_actor`, default empty allowlist), so neither guests (even if they forge a native `KindId`) nor unapproved native actors can mutate secrets or widen `allowed_scopes`.
- **Target-scope isolation:** A secret scoped to `https:api.anthropic.com` cannot be injected toward `https:evil.com` or over plaintext `http:`.
- **Authenticated ciphertext and policy on disk (against new edits):** Modifying ciphertext, swapping ciphertext between different secret names, or editing `allowed_scopes` to a newly forged scope in `FileVault` without the KEK fails AEAD authentication on `use_secret`.

Explicit **limits** (not enforced in Phase 1):
- **Caller-level authorization (`who`, not just `where`):** Phase 1 scopes *where* a secret may be sent (`SecretScope`), not *which* caller, reactor, or graph may request injection, and `ListSecrets` (`From = Anyone`) makes secret names and metadata visible to actors on the same engine. Per-graph / per-caller grants and call budgets are deferred.
- **No whole-file or entry-level rollback protection:** Because `next_version` and entries live inside the same vault file, an attacker with disk write access can restore an older snapshot of the entire vault file — or splice an older valid entry (carrying a wider `allowed_scopes` that the owner has since narrowed) back into the current vault file — and it will still pass AEAD authentication. Detecting rollback requires an external monotonic counter (out of scope for Phase 1).
- **Interactive UI ingress:** When a person enters a secret through a local desktop UI, the bytes transit that initial UI input boundary before the native admin actor wraps them in `Given<SecretInput>` (host-side file / systemd provisioning avoids actor mail entirely; LLM-callable MCP tools must not accept secrets).
- **Deliberate copying in trusted native code:** Inside `use_secret(..., |bytes| ...)`, native Rust code could deliberately call `bytes.to_vec()`. Mitigated by `clippy.toml` `disallowed-methods` keeping the set of `#[allow]` call sites tiny and auditable.
- **Scrubbing coverage:** `scrub_secret` covers uncompressed buffers for raw, base64, and URL-encoded forms of secrets >= 8 bytes. It does not decompress gzip/brotli bodies, catch exotic encodings (e.g. hex/reversed strings), or automatically catch secrets split across two chunks of a streamed response unless the caller maintains a small overlap window.
- **Opaque containers given raw env vars:** Once a real key is placed in a container's environment, code inside the container can persist it in its volume. Mitigated later by a phantom-token egress proxy over `aethereal-http` + `aethereal-tls` backed by `SecretStore`.
- **Host OS memory / core dumps:** Mitigated by immediate zeroization, `tmpfs` systemd credentials, and disabling core dumps on the hub service.

## Alternatives considered

- **Environment variables for KEK or secrets:** Rejected — leaks through `/proc/<pid>/environ`, child processes, and crash dumps; `std::env::remove_var` is `unsafe` in Rust 2024 and still leaves `/proc/<pid>/environ` intact on Linux; and neither `aethereal-chassis-headless` nor `aethereal-hub` reads secret values from `std::env::var`.
- **Open `ReadSecret` actor mail:** Rejected — any actor (including guests declaring `depends(Secrets)`) could read raw keys, and raw secret bytes would transit mail buffers and actor state.
- **Vault-wide `SecretStore::scrub(&mut buf)`:** Rejected — checking every response against every active secret would either decrypt the entire vault on every response or force plaintexts to remain resident in RAM, contradicting on-demand decryption. Per-secret `scrub_secret(name, scope, &mut buf)` decrypts only the single secret used on that call.
- **Direct KEK encryption without envelope DEK:** Simpler by ~20 lines, but makes rotating the master key require re-encrypting every entry and bumping every version; envelope encryption keeps master-key rotation O(1).
- **HTTP-specific secret schema (`allowed_hosts`, `header_name` inside `aethereal-secrets`):** Rejected — couples the vault to HTTP and forces parallel schemas for Git, Docker, Sessions, and HMAC signers. Generic `SecretScope` keeps `aethereal-secrets` protocol-agnostic.
- **Custom `xtask` lint for `use_secret`:** Rejected — `clippy.toml` already enforces workspace-wide `disallowed-methods` by resolved path with per-site `#[allow]` and reasons.

## Consequences

- **One reusable, protocol-agnostic vault pattern:** HTTP, Git, Docker, Sessions, and future capabilities all share `SecretStore` without coupling `aethereal-secrets` to any protocol.
- **Unforgeable native-sender guard in `aethereal-actor`:** `Sender::is_native_actor(KindId)` closes the gap for any capability actor that needs a runtime allowlist of native admin types without risking guest `KindId` forgery.
- **Zero crypto build cost:** `aethereal-secrets` stays crypto-free and `wasm32`-clean; `aethereal-chassis-headless` reuses `aws-lc-rs` already added in ADR-0066.
- **Clean path to Bloomery UX:** `ListSecrets` / `DescribeSecret` let Bloomery validate required secrets and display scopes during graph preview without ever seeing key bytes; `SecretRetention::Ephemeral` supports one-run keys that never touch disk; `PutSecret(Given<SecretInput>)` with `SecretAdmin` lets an approved native UI admin actor store keys safely.
- **Deferred (compatible with this exact seam):** macOS Keychain KEK/backend in `aethereal-chassis-desktop`, short-lived attenuated per-graph grants/budgets wrapping `SecretStore`, phantom-token egress proxy for Docker containers, and migrating `aethereal-sessions`'s credential file onto `SecretStore`.

## Phased delivery

1. **PR 1 — ADR-0067 (`docs/adr/0067-secrets.md`).**
2. **PR 2 — Unforgeable native-sender guard in `aethereal-actor` (`Sender::is_native_actor`):**
   - Expose `Declared::is_native(&self) -> bool` (`matches!(self.takes, Takes::Listed)`) and `Sender::is_native_actor(&self, actor_type: KindId) -> bool`, with unit tests verifying compiled-in native senders pass and guest senders (including one declaring a native `KindId`) are rejected.
3. **PR 3 — Zero-crypto `crates/aethereal-secrets` crate:**
   - `SecretName`, `SecretScope(BoundedStr<320>)`, `SecretPolicy`, `SecretVersion`, `SecretSource`, `SecretRetention`, `SecretMeta`, `SecretError`, `SecretInput` (`Resource`, zeroized on drop, redacted `Debug`), `SecretStore` host service trait (`use_secret`, `scrub_secret`, CRUD, metadata), `Secrets` singleton root actor (`SecretAdmin` guard using `Sender::is_native_actor` on mutations, `Anyone` on metadata, no `ReadSecret`), `MemorySecretStore` (`memory` feature), `clippy.toml` `disallowed-methods` entry for `SecretStore::use_secret`, and `aethereal-substrate` harness tests.
4. **PR 4 — Native encrypted `FileVault`, ephemeral & external tiers, and `Bootstrap<Headless> for Secrets`:**
   - Envelope-encrypted `AES-256-GCM` `FileVault` (`aws-lc-rs`) with `(format_version, name, version, canonical_policy_bytes)` AAD, global monotonic `next_version`, companion `.lock` `flock` single-process ownership lock, atomic `0600` persistence, systemd `CREDENTIALS_DIRECTORY` / `0400`-`0600` keyfile KEK loading, ephemeral in-memory tier, optional read-only external overlay, `Bootstrap<Headless> for Secrets`, and disk persistence / rotation / delete-then-reput version monotonicity / policy-tamper / ciphertext-swap / scope-denial / `scrub_secret` tests.
