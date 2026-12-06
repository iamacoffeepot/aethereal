# ADR-0069: Mobius LLM Sessions and Program Tools (`aethereal-mobius-llm`)

- **Status:** Proposed
- **Date:** 2026-12-05

## Context

Mobius now has a complete, self-describing execution stack built bottom-up in pure Rust:

- `aethereal-data` (ADR-0003, ADR-0006, ADR-0038, ADR-0062) provides `#![no_std]` schemas (`Shape`, `SchemaNodes`), inline strings (`Str`, `BoundedStr<N>`), schema-driven JSON conversion (`json_schema`, `from_json`, `to_json`), first-class content-link metadata (`Shape::Link` / `SchemaNode::Link`), and plain-byte validation (`validate_bytes`, `validate_links`).
- `aethereal-mobius-journal` (ADR-0063) provides the append-only ledger of typed events and content-addressed BLAKE3 artifacts, including validated erased artifact staging (`Batch::stage_erased`, mechanically checking citations against `SchemaNodes::validate_links`) and persisted artifact citations (`ReadArtifactCitations`).
- `aethereal-mobius-program` (ADR-0064) runs stateless `#![no_std]` WebAssembly `Program`s (`Pure` and `Sampled`) whose `.wasm` bundles carry a self-describing `ProgramManifest { name, mode, doc, input: KindSchema, result: KindSchema }`, plus heterogeneous `ReadBatch` reads (`ReadSlot<K>`, `ErasedReadSlot`).
- `aethereal-mobius-reactor` (ADR-0065) provides deterministic `View`s and `Reactor`s with `ReactorEnv::{stage_erased, request_erased, read_erased, read_batch}` for orchestrating programs whose Rust input/result types the reactor was not compiled with.
- `aethereal-mobius-effects` (ADR-0066, ADR-0067) provides `#![no_std]` outbound HTTPS contracts (`HttpsRequest`, `HttpsAuth`) with host-injected secret credentials for `Sampled` programs.
- `aethereal-mobius-tree` (ADR-0068) provides pure content-addressed directory trees (`Ref<Tree>`) and commits (`Ref<Commit>`).

The missing piece is **how an LLM runs inside Mobius and invokes arbitrary `Program`s as tools** without breaking the isolation and type-safety boundaries of the lower crates:

1. **Zero coupling in `Program`s:** A `Program` (such as a `Tree` reader/editor, a compiler check, or a Git fetch) is a stateless typed computation (`Input -> Result`). It must never know whether it is called by a CLI, a typed `Reactor`, a test, or an LLM. Programs must not depend on an LLM crate or downgrade typed inputs like `Ref<Tree>` into JSON strings or `ErasedRef`.
2. **Hot-pluggable tools without recompiling the loop:** A generic LLM session loop must be able to expose any `.wasm` `Program` bundle as a tool purely from its embedded `ProgramManifest` and a per-session binding recipe, without linking against every tool crate in the workspace.
3. **Quarantined type erasure:** Domain `Program`s and domain `Reactor`s stay strictly typed with `Ref<K>`. `ErasedRef` is confined to generic infrastructure seams (`Journal`, `Driver`, and the generic LLM session orchestrator), and every erased boundary is checked against `Shape::Link` / `KindSchema` metadata.
4. **Provider independence with production controls:** Anthropic, OpenAI (Chat Completions and Responses), Gemini, OpenAI-compatible self-hosted/proxy endpoints, and deterministic test mocks should all plug into the same session loop as ordinary `ProgramRef`s speaking one uniform turn contract (`LlmTurnInput -> LlmTurnResult`) — covering reasoning/thinking controls, explicit prompt cache retention policies, prefix-stability guarantees, normalized cache hit rate accounting, `ToolChoice`, structured outputs, multimodal `Ref<Blob>` attachments, and typed retryable vs fatal provider outcomes — with zero external host binary dependencies.
5. **Safe parallelism, durable persistence, and composable clusters:** Read-only tool calls in a single LLM turn should fan out concurrently in one `Batch`, write calls on shared state must serialize deterministically, full session state must persist durably in `Journal`, and custom outer loops or multi-agent clusters must compose directly over `Journal` events.

## Decision

### 1. Crate layout: `aethereal-mobius-llm`

Introduce **`crates/aethereal-mobius-llm`**, `#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`, following the `aethereal-mobius-{library}` naming convention and `mobius.llm.*` wire namespace:

- **Core (default, `#![no_std]` + `alloc`, zero actor/HTTP runtime dependencies):** depends only on `aethereal-data` (`feature = "json"`), `aethereal-mobius-journal` (`default-features = false`), `aethereal-mobius-program` (`default-features = false`), `aethereal-mobius-effects` (`default-features = false`, pure `#![no_std]` contracts for `HttpsAuth`), and, from Phase 3 when `SessionReactor` enters, `aethereal-mobius-reactor` (`default-features = false`). Contains:
  - Vocabulary, provider contract (`LlmTurnInput` / `LlmTurnResult`), `ThinkingConfig`, `CachePolicy`, `ToolChoice`, `SamplingConfig`, `MediaRef`, normalized `TokenUsage`, `ToolOffer` / `SlotDecl` / `OutputBinding`, and session journal events.
  - The `ToolOffer` ↔ `ProgramManifest` validator, JSON Schema generator, tool input encoder, and tool result decoder.
  - The pure dataflow wave scheduler for tool calls.
  - The generic `SessionView`, cache-metrics fold, and `SessionReactor`.
- **Provider programs (opt-in feature modules or dedicated guest bundles):** concrete `Sampled` `Program` implementations translating `LlmTurnInput` / `LlmTurnResult` to vendor HTTPS APIs over `aethereal-mobius-effects::https` (starting with Anthropic Messages API in Phase 4). Core has zero dependency on any specific vendor.

All text in `Plain` kinds uses `Str` and `BoundedStr<N>` (ADR-0062).

### 2. Typed-first boundary rule

- Domain `Program`s (`ReadFile`, `EditFile`, `RunCheck`, etc.) and domain `Reactor`s declare concrete typed `Ref<K>` fields and never use `ErasedRef` to make themselves tool-compatible.
- `ErasedRef` in `aethereal-mobius-llm` is strictly confined to the generic session orchestrator (`SlotDecl`, `SessionView` slot table, and `SessionReactor` staging/reading unknown tool bundles).

### 3. Vocabulary and uniform LLM provider contract (`mobius.llm.*`)

Validated bounded identifiers:

- `SessionId(BoundedStr<64>)` — non-empty session identifier.
- `ToolName(BoundedStr<64>)` — LLM-facing tool identifier (`[A-Za-z_][A-Za-z0-9_-]{0,63}`, matching provider tool-name grammars).
- `SlotName(BoundedStr<64>)` — non-empty named state slot identifier (e.g. `"workspace"`).
- `FieldName(BoundedStr<128>)` — non-empty struct field name matching `FieldNode::name`.

Uniform provider contract — every LLM provider (Anthropic, OpenAI, Gemini, OpenAI-compatible proxies, deterministic mocks) is a `Program` with `Input = LlmTurnInput` and `Result = LlmTurnResult`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.role")]
pub enum Role {
    User,
    Assistant,
}

/// Supported multimodal MIME types for binary `Blob` attachments.
///
/// New variants may be appended later; historical records remain readable under
/// their stored `KindSchema` / `KindId` (ADR-0006, ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.media_type")]
pub enum MediaType {
    ImagePng,
    ImageJpeg,
    ImageWebp,
    ImageGif,
    ApplicationPdf,
    AudioWav,
    AudioMp3,
    AudioOgg,
    VideoMp4,
    VideoWebm,
}

/// Content-addressed binary media attachment (images, audio, PDFs, video) stored once
/// as a `Blob` in `Journal` rather than base64-encoded into transcript strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.media_ref")]
pub struct MediaRef {
    pub media_type: MediaType,
    pub data: Ref<Blob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.content_block")]
pub enum ContentBlock {
    Text(Str),
    /// Binary media attachment (fetched and base64-encoded at the provider HTTPS edge).
    Media(MediaRef),
    /// Readable reasoning / thinking block with optional provider signature
    /// echoed back verbatim on subsequent turns of a tool loop.
    Thinking {
        text: Str,
        signature: Option<Str>,
        tag: Str,
    },
    ToolUse {
        id: Str,
        name: ToolName,
        input: Json,
    },
    ToolResult {
        tool_use_id: Str,
        content: Str,
        attachments: Vec<MediaRef>,
        is_error: bool,
    },
    /// Provider-opaque block (e.g., redacted thinking, OpenAI encrypted reasoning,
    /// or future vendor blocks) preserved untouched and echoed back to the provider.
    Opaque {
        tag: Str,
        data: Json,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.message")]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.tool_declaration")]
pub struct ToolDeclaration {
    pub name: ToolName,
    pub description: Str,
    pub input_schema: Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.tool_choice")]
pub enum ToolChoice {
    /// Model decides whether to call tools or answer directly.
    Auto,
    /// Model must call at least one declared tool.
    Any,
    /// Model must not call tools on this turn (e.g., final summary turn).
    None,
    /// Model must call the named tool.
    Required(ToolName),
}

/// Provider-neutral ordered reasoning effort scale.
///
/// Providers map tiers they do not distinguish to their nearest native level
/// (for example, Anthropic maps `Minimal -> low` and `Max -> max`; OpenAI maps
/// `Max -> xhigh`; Gemini maps `Max -> high`). Appending new tiers later
/// produces a new `KindId` without invalidating historical records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "mobius.llm.reasoning_effort")]
pub enum ReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.thinking_config")]
pub enum ThinkingConfig {
    Off,
    /// Adaptive reasoning at a requested effort level.
    Effort(ReasoningEffort),
    /// Explicit thinking token budget.
    Budget { budget_tokens: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.cache_policy")]
pub enum CachePolicy {
    /// Do not request explicit prompt caching.
    Off,
    /// Use the provider's default sliding prefix cache (e.g., Anthropic 5-minute
    /// ephemeral breakpoints, OpenAI/Gemini automatic prefix caching).
    ProviderDefault,
    /// Request prefix retention of at least `ttl_seconds` seconds (e.g., `300` or
    /// `3600`); each provider maps to its nearest supported retention tier.
    Retain { ttl_seconds: u32 },
}

/// Deterministic integer-scaled sampling parameters (`700` = `0.7`, `1000` = `1.0`),
/// avoiding floating-point `NaN`/`-0.0` issues in `Eq` and content-addressed digests.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.sampling_config")]
pub struct SamplingConfig {
    pub temperature_millis: Option<u32>,
    pub top_p_millis: Option<u32>,
    pub stop_sequences: Vec<Str>,
}

/// Optional TLS endpoint override matching `aethereal-mobius-effects::https::HttpsRequest`,
/// allowing one compiled provider bundle to target loopback TLS tests, proxies, or
/// OpenAI-compatible self-hosted servers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.provider_endpoint")]
pub struct ProviderEndpoint {
    pub host: Str,
    pub port: u16,
    pub path: Option<Str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.stop_reason")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal,
}

/// Normalized per-turn token accounting across providers.
///
/// Total prompt tokens is always `uncached_input_tokens + cache_read_input_tokens
/// + cache_creation_input_tokens`, regardless of whether a vendor API reports
/// uncached or total input tokens on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "mobius.llm.token_usage")]
pub struct TokenUsage {
    pub uncached_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.turn_input")]
pub struct LlmTurnInput {
    pub model: Str,
    pub system: Str,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDeclaration>,
    pub tool_choice: ToolChoice,
    /// Optional JSON Schema constraining the assistant's final structured output.
    pub output_schema: Option<Json>,
    pub max_tokens: u32,
    pub thinking: ThinkingConfig,
    pub cache_policy: CachePolicy,
    pub sampling: SamplingConfig,
    pub endpoint: Option<ProviderEndpoint>,
    /// Typed outbound HTTPS auth descriptor from `aethereal-mobius-effects::https`
    /// naming a host-managed secret (never raw key material).
    pub auth: Option<HttpsAuth>,
    /// Optional vendor-specific escape hatch (e.g., OpenAI `prompt_cache_key`,
    /// Anthropic beta flags, Gemini safety settings).
    pub provider_options: Option<Json>,
}

/// Typed provider turn outcomes — separating recoverable API conditions from
/// `FaultError` (reserved for program bugs, malformed wire responses, or crashes).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.turn_result")]
pub enum LlmTurnResult {
    Completed {
        assistant_message: Message,
        stop_reason: StopReason,
        usage: Option<TokenUsage>,
    },
    /// Transient provider error (HTTP 429 rate limit, 529 overloaded, 5xx, transport timeout).
    /// Retriable without faulting the session.
    RateLimited {
        retry_after_millis: Option<u64>,
        detail: Str,
    },
    /// Prompt exceeded the model's context window — signals compaction rather than a crash.
    ContextLengthExceeded {
        detail: Str,
    },
    /// Permanent provider rejection (e.g., invalid credentials, unknown model, policy block).
    Rejected {
        status_code: u16,
        detail: Str,
    },
}
```

- **Why `auth: Option<HttpsAuth>`:** Reuses `aethereal-mobius-effects::https::HttpsAuth` (`#![no_std]`, zero host dependencies) directly rather than inventing a raw `Str` secret name, supporting `x-api-key`, `Authorization: Bearer`, and `Basic` auth across Anthropic, OpenAI, Gemini, and proxies. *(Note: `aethereal-secrets::SecretName` currently sits in a crate that unconditionally depends on `aethereal-actor`, which is why `HttpsAuth` holds `secret: Str` today; gating `aethereal-secrets`'s actor module behind a feature later upgrades both `HttpsAuth` and `LlmTurnInput` to validated `SecretName` in one place.)*
- **Why typed `LlmTurnResult` error variants:** In production, `429 Too Many Requests`, Anthropic `529 Overloaded`, transient `5xx` responses, and `context_length_exceeded` are routine domain outcomes, not program crashes (ADR-0064). Modelling `RateLimited { retry_after_millis, detail }` and `ContextLengthExceeded { detail }` as typed `LlmTurnResult` variants prevents transient API hiccups from killing a multi-turn session, enabling clean backoff retries or automatic `SessionCompacted` workflows.
- **Why both `ContentBlock::Thinking` and `ContentBlock::Opaque`:** UI screens and logs can display human-readable reasoning text directly from `Thinking.text` without parsing vendor JSON, while providers receive the exact `signature` back to satisfy Anthropic/Gemini tool-loop validation. `Opaque { tag, data }` handles redacted thinking blocks, OpenAI encrypted reasoning items, and future vendor-specific blocks without breaking `mobius.llm.message`'s `KindId`. Providers ignore `Thinking` signatures or `Opaque` blocks whose `tag` they do not recognize.

### 4. Binding `Program`s as tools without coupling: `SlotDecl` and `ToolOffer`

State threaded across tool calls lives in **named, typed session slots**. Each slot declares its exact target `(KindKey, KindId)` up front, making mismatched slot states unrepresentable:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.slot_decl")]
pub enum SlotDecl {
    /// Slot starts populated with a journal-verified artifact reference.
    Filled(ErasedRef),
    /// Slot starts empty and will be populated by a tool output binding;
    /// its target kind key and layout id are still enforced from session open.
    Empty {
        kind_key: KindKey,
        kind_id: KindId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.output_binding")]
pub enum OutputBinding {
    /// Bind the tool's root `Transition.result` artifact directly into the slot.
    Root(SlotName),
    /// Bind named `Ref<K>` fields of a struct result into slots.
    Fields(BTreeMap<FieldName, SlotName>),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.tool_offer")]
pub struct ToolOffer {
    /// Name presented to the LLM (decoupled from `ProgramName` so the same
    /// program can be offered under distinct names or bound to different slots).
    pub tool_name: ToolName,
    /// Optional description override; defaults to `ProgramManifest::doc`.
    pub description: Option<Str>,
    /// The content-addressed `.wasm` bundle and exported program name.
    pub program: ProgramRef,
    /// Top-level input struct fields hidden from the LLM and filled from slots.
    pub input_bindings: BTreeMap<FieldName, SlotName>,
    /// Optional slot updates extracted from the tool's result.
    pub output_binding: Option<OutputBinding>,
}
```

#### Schema & binding codec rules (using `Shape::Link` from ADR-0003)

1. **Offer validation (`validate_offer(offer, manifest, slots)`):**
   - `manifest.input` and `manifest.result` must each be consistent (`KindSchema::is_consistent`).
   - `manifest.input.schema` must have a `SchemaNode::Struct` root of named fields, or of none (`aethereal_data::is_object`), since a provider's tool takes a JSON object; a struct with zero fields is valid for zero-argument tools, and a positional struct would be written as a JSON array.
   - Every `(field, slot_name)` in `offer.input_bindings` must name a declared slot in `slots` AND a field in `manifest.input.schema` whose node is `SchemaNode::Link { kind: Some(expected_key), .. }` with `expected_key == slot.kind_key()` (or `kind: None` for an `ErasedRef` field), laid out exactly as a `Ref<K>` (its 32-byte `Digest`) or an `ErasedRef` is (`SchemaNodes::same_layout_at`). This proves at session-open time — before a single LLM turn runs — that bound input fields are genuinely artifact references of the right kind, not arbitrary `[u8; 32]` bytes.
   - If `offer.output_binding` is `Some(OutputBinding::Root(slot_name))`, `manifest.result.kind_key == slot.kind_key()` and `manifest.result.kind_id == slot.kind_id()`.
   - If `offer.output_binding` is `Some(OutputBinding::Fields(map))`, `manifest.result.schema` must have a struct root of named fields, every `(field, slot_name)` must name a field whose node is `SchemaNode::Link { kind: Some(expected_key), .. }` matching `slot.kind_key()` (or `kind: None` for an inline `ErasedRef`), laid out as above, and no two bound fields may fill one slot.
2. **LLM tool declaration (`tool_declaration(offer, manifest, budget)` and `tool_declarations(offers, manifests, budget)`):**
   - Generates a deterministic JSON Schema object from `manifest.input.schema`, each field's schema written by `aethereal-data`'s `json_schema_at`, in declared field order, each required but an `Option`, and `additionalProperties: false` — the object `json_schema` writes for the input — omitting every field listed in `offer.input_bindings` from both `properties` and `required`.
   - `tool_declarations` returns the declarations sorted by `ToolName`, refusing two offers of one name.
   - The LLM never sees internal `Ref<Tree>` digests and cannot hallucinate or tamper with bound slot references.
3. **Tool input encoding (`encode_tool_input(offer, manifest, llm_args, slots, budget) -> Result<EncodedToolInput { payload, citations }, ToolEncodeError>`):**
   - Refuses `llm_args` that are not a JSON object, or that hold a member naming no field or a bound field.
   - Walks the fields of `manifest.input.schema` in declared order:
     - For a bound field, looks up the current `ErasedRef` in `slots` (returning a structured error if the slot is currently `Empty`), writes its 32-byte `Digest` (for `Link { kind: Some(_) }`) or 48-byte `ErasedRef` (for `Link { kind: None }`), and appends the `ErasedRef` to `citations`.
     - For an unbound field, decodes the field from its `llm_args` member via `aethereal-data`'s `from_value_at` at the field's schema node; a missing `Option` reads as `None`, as `from_json` reads it, and any other missing field is refused.
   - Refuses arguments whose bytes hold a link that is no bound slot's (an unbound `Ref<K>` written by the model as hex): the model can never cite an artifact itself.
   - Hands `(manifest.input, payload, citations)` straight to `ReactorEnv::stage_erased`, which independently validates `payload` and mechanically cross-checks `citations` against `SchemaNodes::validate_links` (ADR-0063).
4. **Tool result decoding (`decode_tool_result(offer, manifest, result_ref, result_bytes, slots, max_tool_result_bytes, budget) -> Result<DecodedToolResult { content, slot_updates }, ToolDecodeError>`):**
   - Refuses a `result_ref` not of `manifest.result`'s `(KindKey, KindId)`, or whose digest is not the framed address of `result_bytes`.
   - Extracts slot updates:
     - `OutputBinding::Root(slot)`: updates `slot` to `result_ref` directly (preserving its `KindKey`, `KindId`, and `Digest`).
     - `OutputBinding::Fields(map)`: extracts each bound field's bytes via `SchemaNodes` named-field extents — pairing a 32-byte `Digest` with the slot's declared `(KindKey, KindId)` (for `Ref<K>`), or decoding the inline 48-byte `ErasedRef` and verifying its `(KindKey, KindId)` matches the slot — producing `BTreeMap<SlotName, ErasedRef>`.
   - Formats the LLM-facing `ToolResult` content:
     - Bound output fields are **stripped** from the JSON returned to the LLM (symmetric with `input_bindings`, preventing raw 64-character hex digests from polluting conversation context).
     - If the entire root result was bound (`OutputBinding::Root`) or all struct fields were bound, the LLM receives `"ok"`.
     - With no output binding, the LLM receives the result's whole JSON.
     - If the formatted text exceeds `max_tool_result_bytes`, it is deterministically cut to at most `max_tool_result_bytes` bytes on a UTF-8 boundary and a `[truncated: N bytes omitted]` suffix is appended, while the full untruncated `Transition.result` artifact remains intact in `Journal`.

### 5. Pure dataflow concurrency scheduler

Each `ToolOffer` statically declares its slot footprint:
- `reads(offer)`: set of `SlotName`s in `offer.input_bindings.values()`.
- `writes(offer)`: set of `SlotName`s in `offer.output_binding`.

Given the ordered list of `ToolUse` calls emitted in one LLM turn, a pure scheduler (`plan_waves`) partitions them into sequential waves while preserving program order on conflicting slots:

- Calls that only **read** the same slot (e.g., three `read_file` calls and a `list_dir` all reading `"workspace"`) have no conflict and launch **in parallel in the same wave** (multiple `Requested` events emitted in one `ReactorEnv` `Batch`).
- A call that **writes** a slot `S` (e.g., `edit_file` reading and writing `"workspace"`) conflicts with any earlier or later call in the same wave that reads or writes `S`:
  - If an earlier call in the current wave touches `S`, the writer starts the next wave.
  - Any subsequent call touching `S` waits until the wave after the writer so it observes the updated `ErasedRef`.
- Calls touching **disjoint slots** (or no slots) never block each other.
- The plan is dataflow, not a cut of the call list: each call runs in the earliest wave its slots allow (after every earlier writer of a slot it reads, and, if it writes a slot, after every earlier reader or writer of it), so a call never waits on an earlier call on another slot. A call of a tool the session does not offer touches no slot and runs in the first wave, where it is answered as an immediate error.
- `ToolResult` blocks are always assembled back in the LLM's original `ToolUse` order before invoking the next LLM turn, regardless of tool completion order.

### 6. Session persistence, events, `SessionView`, and `SessionReactor`

#### Persistence, crash recovery, forking, and compaction

**The `Journal` is the sole persistent session store.** There is no separate session database or JSONL transcript file:

- Every session declaration, user prompt, LLM turn request/response (including thinking blocks, media `Ref<Blob>` citations, and token/cache metrics), tool wave dispatch, tool result, and slot update is committed to `Journal` (backed by SQLite and immutable BLAKE3 artifact files in `JournalDirectory`).
- **Crash recovery / restart:** replaying `SessionView` from the `Journal` reconstructs the exact transcript, slot `ErasedRef`s, and in-flight wave state deterministically.
- **Branching / forking:** because every message and slot is immutable in the ledger, a caller can fork any historical point of a session into a new `SessionId` without mutating the original transcript.
- **Compaction:** long-running sessions (or a compactor reacting to `LlmTurnResult::ContextLengthExceeded`) can record an explicit `SessionCompacted { session, summary_messages, through_seq }` event that replaces the active prompt prefix sent on subsequent turns while retaining the complete raw history in the `Journal`.
- **Non-goal — token-by-token streaming in `Journal`:** `Journal` durably records completed turns, never hundreds of partial SSE delta events per turn. Live token streaming to a UI, if added later, is an ephemeral host-side display channel outside the `Journal`.

#### Journal events (`mobius.llm.*`)

External control events (submitted by callers):
- `SessionOpened { session: SessionId, provider: ProgramRef, model: Str, system: Str, tools: Vec<ToolOffer>, slots: BTreeMap<SlotName, SlotDecl>, max_tokens: u32, max_turns_per_prompt: u32, max_tool_result_bytes: u32, thinking: ThinkingConfig, cache_policy: CachePolicy, sampling: SamplingConfig, tool_choice: ToolChoice, output_schema: Option<Json>, endpoint: Option<ProviderEndpoint>, auth: Option<HttpsAuth>, provider_options: Option<Json> }`
- `UserPrompted { session: SessionId, content: Str, attachments: Vec<MediaRef> }` — initiates or continues a multi-turn conversation; resets the per-prompt turn counter.
- `SessionCancelled { session: SessionId, reason: Str }` — stops further scheduling for `session`.
- `SessionRetryRequested { session: SessionId }` — resumes a paused session after a `RateLimited` pause or `SessionCompacted` event.

Reactor progress & outcome events (emitted by `SessionReactor` atomically alongside `Requested` events so `SessionView` and external observers never need to inspect erased tool artifacts or `.wasm` manifests):
- `LlmTurnDispatched { session: SessionId, turn_index: u32, input: Ref<LlmTurnInput> }` — emitted in the same `Batch` as the provider `Requested`, binding that `Requested` `Seq` to `(session, turn_index)`.
- `LlmTurnReceived { session: SessionId, turn_index: u32, result: Ref<LlmTurnResult>, assistant_message: Message, stop_reason: StopReason, usage: Option<TokenUsage> }` — records a `LlmTurnResult::Completed` response and normalized token/cache usage in the transcript.
- `SessionPaused { session: SessionId, reason: PauseReason }` — emitted on `LlmTurnResult::RateLimited { retry_after_millis, detail }` or `LlmTurnResult::ContextLengthExceeded { detail }` so an outer retry/compaction `Reactor` can back off or compact and emit `SessionRetryRequested` without killing the session.
- `ToolWaveDispatched { session: SessionId, turn_index: u32, wave_index: u32, calls: Vec<ToolCallDispatch>, immediate_errors: Vec<ContentBlock> }` — emitted in the same `Batch` as the wave's tool `Requested` events, binding each `Requested` `Seq` (in batch order) to its `(tool_use_id, tool_name)` and recording any immediate validation/encoding error `ToolResult` blocks.
- `ToolCallSettled { session: SessionId, tool_use_id: Str, content: Str, attachments: Vec<MediaRef>, is_error: bool, slot_updates: BTreeMap<SlotName, ErasedRef> }` — records the decoded tool result (or recoverable tool `Fault`) and any slot updates.
- `TurnCompleted { session: SessionId, stop_reason: TurnStopReason, assistant_text: Str, slots: BTreeMap<SlotName, ErasedRef> }` — emitted when the LLM finishes (`EndTurn`, `MaxTokens`, `Refusal`) or hits `max_turns_per_prompt`, publishing the final slot snapshot (so downstream workflows can move a `Head<Tree>` or `Head<Commit>` cleanly).
- `SessionFaulted { session: SessionId, detail: Str }` — emitted on unrecoverable session errors (provider `Fault`, `LlmTurnResult::Rejected`, or invalid `ToolOffer` against bundle manifest).

#### State machine (`SessionView` + `SessionReactor`)

`SessionView` is a **100% pure, typed fold** over the `mobius.llm.*` events above and `aethereal_mobius_program::Requested` (it never reads erased artifacts or `.wasm` bundles):

- Tracks per-session configuration, transcript (`Vec<Message>`), cumulative and per-turn `TokenUsage`, current `slots`, active `Requested` `Seq` → `(SessionId, InFlightRole::{ProviderTurn, ToolCall})` map, remaining queued waves, collected `ToolResult` blocks for the active turn, pause/fault state, and turn count.
- `SessionReactor` is the sole component that reads `.wasm` manifests and bridges erased tool payloads. It subscribes to `UserPrompted`, `SessionRetryRequested`, and `aethereal_mobius_program::{Transition, Memoized, Fault}`:
  1. On `UserPrompted` (or `SessionRetryRequested` when paused): queries `SessionView`, reads all tool bundles in **one** `ReadBatch` (`Ref<Blob>`), validates offers against `ProgramManifest`s, generates canonical `ToolName`-sorted `Vec<ToolDeclaration>`, stages `LlmTurnInput` (typed `env.stage`), emits `LlmTurnDispatched` + `env.request_erased(provider, input.erase())` in one `Batch`.
  2. On provider `Transition` / `Memoized`: reads `LlmTurnResult` (typed `env.read`):
     - `RateLimited` / `ContextLengthExceeded`: emits `SessionPaused` (preserving the session for backoff retry or compaction).
     - `Rejected`: emits `SessionFaulted`.
     - `Completed`: emits `LlmTurnReceived`, and:
       - If `ToolUse` blocks exist (and `turns < max_turns_per_prompt`): runs `plan_waves`, fetches tool bundles in one `ReadBatch`, encodes wave 0 inputs with `encode_tool_input`, stages each via `env.stage_erased`, and emits `ToolWaveDispatched` + `env.request_erased` for every valid call in wave 0 in one `Batch`. (If an individual tool call has an unknown `tool_name`, malformed JSON arguments, or an `Empty` bound slot, it is recorded in `immediate_errors` as `ToolResult { is_error: true }` without faulting the session so the LLM can self-correct; if every call errored immediately, the reactor dispatches the next LLM turn right away.)
       - Otherwise emits `TurnCompleted`.
  3. On tool `Transition` / `Memoized` / `Fault`:
     - Ignores events whose request `Seq` is not tracked in `SessionView` (or belongs to a cancelled/faulted session).
     - On `Fault`: emits `ToolCallSettled { is_error: true, content: fault.detail, attachments: empty, slot_updates: empty }` (recoverable — the LLM sees the error and can adjust).
     - On `Transition` / `Memoized`: reads the tool bundle (`Ref<Blob>`) and `result` (`ErasedRef`) in **one** mixed `ReadBatch`, calls `decode_tool_result`, and emits `ToolCallSettled`.
     - If this call settles the last pending call of the current wave: applies the wave's slot updates in the same reaction and either dispatches the next queued wave (`ToolWaveDispatched` + `Requested`s using the updated slots) or, if all waves for this turn are done, appends the ordered `ToolResult` user message, stages the next `LlmTurnInput`, and emits `LlmTurnDispatched` + provider `Requested`.
  4. On provider `Fault`: emits `SessionFaulted`.

### 7. Prompt cache stability guarantees and cache hit rate monitoring

Prompt caching depends on byte-identical prefixes across turns. `aethereal-mobius-llm` protects cache hit rate structurally and makes cache behavior directly observable from the `Journal`:

1. **Prefix stability by construction:**
   - `SessionOpened.system` and `SessionOpened.tools` are immutable for the session.
   - `LlmTurnInput.tools` is always emitted in canonical sorted order by `ToolName`, with JSON Schema properties in the program's declared field order — never `HashMap` iteration order.
   - `SessionView.messages` is strictly append-only (dynamic state such as updated slots and tool outputs only appends at the tail; earlier messages and `system` are never rewritten except on explicit compaction).
2. **Explicit retention policy (`CachePolicy`):**
   - `CachePolicy::Off` disables explicit cache directives.
   - `CachePolicy::ProviderDefault` uses the provider's default sliding prefix cache.
   - `CachePolicy::Retain { ttl_seconds }` requests retention of at least `ttl_seconds` seconds; each provider maps to its nearest supported tier (for example, Anthropic selects `5m` for `<= 300` and `1h` for `> 300` on static tools/system + trailing turn breakpoints; Gemini passes `ttl` seconds directly; OpenAI selects in-memory vs extended retention).
3. **First-class cache hit rate monitoring:**
   - Every `LlmTurnReceived` carries normalized `TokenUsage`, so total prompt tokens is always `uncached_input_tokens + cache_read_input_tokens + cache_creation_input_tokens` (`TokenUsage::total_input_tokens`) and per-turn cache hit ratio is `cache_read_input_tokens / total_input_tokens`, read in integer thousandths by `TokenUsage::cache_hit_ratio_millis`.
   - `SessionView` (and any dedicated monitoring `View` or UI screen) computes cumulative and per-turn cache hit ratios directly from `LlmTurnReceived`.
   - A monitoring `Reactor` can subscribe to `LlmTurnReceived` and alert immediately whenever an active session's turn `k >= 2` drops unexpectedly to `cache_read_input_tokens == 0` (catching accidental prefix invalidation or TTL expiry).

### 8. Authoring custom loops and agent clusters

`aethereal-mobius-llm` does not introduce a separate agent-graph DSL. Custom loops and multi-agent clusters compose directly out of `Journal` events, `View`s, and typed `Reactor`s:

- **Single-agent tool loop (pure data):** append `SessionOpened` + `UserPrompted`; `SessionReactor` drives the inner LLM ↔ tool loop until `TurnCompleted`.
- **Custom outer loops (typed `Reactor`):** deterministic workflows (e.g., *Code → Run Tests → Retry on failure → Review → Commit*) are written as small typed `Reactor`s reacting to `TurnCompleted` and `SessionPaused`. They pull typed slot refs (`slot.typed::<Tree>()`), request typed `Program`s (builds, linters, test suites), handle backoff retries (`SessionRetryRequested`) or compaction (`SessionCompacted`), send follow-up `UserPrompted` events to continue the same session with diagnostics, or emit `HeadMoved` when gates pass.
- **Fan-out / fan-in clusters:** an orchestrator `Reactor` emits `N` `SessionOpened` + `UserPrompted` events in one `Batch`. Because `SessionView` keys state by `SessionId` and every session works on an immutable content-addressed `Ref<Tree>` slot, `N` agents run concurrently with zero filesystem or worktree lock collisions. When all `N` emit `TurnCompleted`, the orchestrator merges or synthesizes their outputs.
- **Peer message-board swarms:** a `BoardReactor` routes `TurnCompleted` (or post-message tool outcomes) into `UserPrompted` wakeups on mentioned peer `SessionId`s, with every turn and wakeup durable in `Journal`.
- **Future LLM-spawned subagents:** a subagent tool follows the exact same `Slot` and `plan_waves` contract as `ToolOffer` — executing a child `SessionOpened` + `UserPrompted` → `TurnCompleted` instead of `Requested` → `Transition` — so read-only subagents fan out in parallel while write-slot subagents serialize cleanly without changing `Program`s.

### 9. Concrete LLM provider `Program`s (Phase 4)

Live LLM providers are ordinary `Sampled` `Program`s taking `LlmTurnInput` and returning `LlmTurnResult`:

- The first concrete provider targets the **Anthropic Messages API** using `aethereal-mobius-effects::https` (`https_fetch`) and `HttpsAuth` (ADR-0066, ADR-0067) so API keys never enter `LlmTurnInput`, the `Journal`, or `.wasm` memory.
- Maps `Message` / `ContentBlock` ↔ Anthropic JSON (`text`, base64-encoded `MediaRef` `Blob`s, `thinking` with `signature`, `redacted_thinking` via `Opaque`, `tool_use`, `tool_result`), `ToolDeclaration` / `ToolChoice` ↔ Anthropic `tools` / `tool_choice`, `ThinkingConfig` ↔ Anthropic `thinking` / effort, `CachePolicy` ↔ Anthropic `cache_control` breakpoints (`5m` / `1h`), and normalizes response usage into `TokenUsage`.
- Maps HTTP `429` / `529` / `5xx` + `Retry-After` to `LlmTurnResult::RateLimited`, context-window `400` errors to `LlmTurnResult::ContextLengthExceeded`, permanent `4xx` errors to `LlmTurnResult::Rejected`, and reserves `FaultError` for malformed responses or internal failures.
- Uses `LlmTurnInput.endpoint` and `LlmTurnInput.auth` so the exact same compiled `.wasm` bundle works against production `api.anthropic.com`, corporate proxies, and our in-process loopback TLS 1.3 test server with zero external network calls or external binaries.

## Consequences

- **`Program`s remain 100% tool-agnostic and typed:** `aethereal-mobius-program`, `aethereal-mobius-tree`, and future workspace/build programs take and return typed `Ref<K>` values with zero knowledge of LLMs or JSON tool schemas.
- **Zero changes to `Driver`, `Reactors`, or the WASM host wire protocol:** all dynamic tool orchestration runs on top of the already-merged `Shape::Link`, `Batch::stage_erased`, `ReadBatch::add_erased`, and `ReactorEnv::{stage_erased, request_erased, read_erased}` primitives.
- **Strong static + append-time verification across the erased boundary:** `validate_offer` checks `Shape::Link` `KindKey`s before turn 1; `Batch::stage_erased` mechanically checks citations against `SchemaNodes::validate_links`; `Journal::Append` checks every cited artifact exists with matching `KindId`.
- **Single-writer slot semantics:** within a wave, at most one call may write a given slot `S`, avoiding merge ambiguity on opaque artifact kinds; concurrent readers still parallelize freely.
- **Resilient production operation:** transient rate limits (`RateLimited`) and context overflows (`ContextLengthExceeded`) pause cleanly for retry or compaction instead of crashing sessions; `max_tool_result_bytes` guards context windows; `CachePolicy` + prefix determinism preserve prompt cache hit rates.
- **Provider agility:** swapping models, endpoints, credentials, or providers (including deterministic `Pure` mock providers in tests) only changes `SessionOpened`.
- **Tradeoff — struct-root inputs:** tools offered to an LLM must have a `SchemaNode::Struct` root input (most `Program`s already take an `*Input` struct; a single-primitive input would need a one-field wrapper struct if offered as a tool).

## Implementation Plan

Foundational prerequisites already merged on `main`:
- Erased artifact staging and reading seam (`#912`): `SchemaNodes::validate_bytes`, `Batch::stage_erased`, `ReadBatch` erased slots, `ReactorEnv::{stage_erased, read_erased, read_all_erased}`.
- First-class content-link schema metadata and mechanical citation checking (`#917`): `Shape::Link`, `SchemaNode::Link`, `SchemaNodes::validate_links`, `Ref<K>` / `ErasedRef` link shapes, `Batch::stage_erased` citation verification.
- Persisted artifact citations (`#918`): `Vault::read_artifact_citations` and `Journal::ReadArtifactCitations` for graph introspection and future GC.

Remaining piecewise PRs:

1. **Phase 2 — `aethereal-mobius-llm` core (`#![no_std]` + `alloc`), with the shared helpers it needs in `aethereal-data` (`from_value_at` and `json_schema_at`, walking a nested schema node as `to_json_at` does, and `SchemaNodes::same_layout_at`, matching a nested node's layout against another schema):**
   - `mobius.llm.*` vocabulary, `LlmTurnInput` / `LlmTurnResult` (including `RateLimited`, `ContextLengthExceeded`, `Rejected`), `ThinkingConfig`, `CachePolicy`, `ToolChoice`, `SamplingConfig`, `MediaRef`, `ProviderEndpoint`, normalized `TokenUsage`, `SlotDecl`, `OutputBinding`, `ToolOffer`, session events.
   - `ToolOffer` ↔ `ProgramManifest` validator, canonical JSON Schema generator (stripping bound input fields), `encode_tool_input`, and `decode_tool_result` (extracting slot updates, stripping bound output fields, enforcing `max_tool_result_bytes`).
   - Pure `plan_waves` dataflow concurrency scheduler + exhaustive unit tests.
2. **Phase 3 — `SessionView` and `SessionReactor`:**
   - Pure `SessionView` fold (including cumulative/per-turn cache hit ratio tracking and pause/retry state) and `SessionReactor` over `ReactorEnv` + `ReadBatch`.
   - End-to-end tests over `Journal` + `Driver` + `Reactors` with a deterministic `Pure` mock LLM `Program` driving real `Pure` `aethereal-mobius-tree` tools (parallel read fan-out, write-slot wave barrier, multi-turn `UserPrompted`, recoverable tool `Fault` / bad-arg feedback, `RateLimited` pause + `SessionRetryRequested`, `max_turns_per_prompt`, cancellation, prefix stability across turns, and replay).
3. **Phase 4 — Anthropic Messages API provider `Program`:**
   - `Sampled` `Program` implementing `LlmTurnInput -> LlmTurnResult` over `aethereal-mobius-effects::https` + `HttpsAuth`, including `ThinkingConfig`, `ContentBlock::Thinking` / `Media` / `Opaque` round-tripping, `ToolChoice`, `CachePolicy` `cache_control` breakpoint placement (`5m` / `1h`), `429`/`529`/context-overflow outcome mapping, normalized `TokenUsage` parsing, and loopback TLS 1.3 integration tests.
