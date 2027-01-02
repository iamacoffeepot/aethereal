# ADR-0069: Bloomery LLM Sessions and Program Tools (`aethereal-bloomery-llm`)

- **Status:** Proposed
- **Date:** 2026-12-05

## Context

Bloomery now has a complete, self-describing execution stack built bottom-up in pure Rust:

- `aethereal-data` (ADR-0003, ADR-0006, ADR-0038, ADR-0062) provides `#![no_std]` schemas (`Shape`, `SchemaNodes`), inline strings (`Str`, `BoundedStr<N>`), schema-driven JSON conversion (`json_schema`, `from_json`, `to_json`), first-class content-link metadata (`Shape::Link` / `SchemaNode::Link`), and plain-byte validation (`validate_bytes`, `validate_links`).
- `aethereal-bloomery-journal` (ADR-0063) provides the append-only ledger of typed events and content-addressed BLAKE3 artifacts, including validated erased artifact staging (`Batch::stage_erased`, mechanically checking citations against `SchemaNodes::validate_links`) and persisted artifact citations (`ReadArtifactCitations`).
- `aethereal-bloomery-program` (ADR-0064) runs stateless `#![no_std]` WebAssembly `Program`s (`Pure` and `Sampled`) whose `.wasm` bundles carry a self-describing `ProgramManifest { name, mode, doc, input: KindSchema, result: KindSchema }`, plus heterogeneous `ReadBatch` reads (`ReadSlot<K>`, `ErasedReadSlot`).
- `aethereal-bloomery-reactor` (ADR-0065) provides deterministic `View`s and `Reactor`s with `ReactorEnv::{stage_erased, request_erased, read_erased, read_batch}` for orchestrating programs whose Rust input/result types the reactor was not compiled with.
- `aethereal-bloomery-effects` (ADR-0066, ADR-0067) provides `#![no_std]` outbound HTTPS contracts (`HttpsRequest`, `HttpsAuth`) with host-injected secret credentials for `Sampled` programs.
- `aethereal-bloomery-tree` (ADR-0068) provides pure content-addressed directory trees (`Ref<Tree>`) and commits (`Ref<Commit>`).

The missing piece is **how an LLM runs inside Bloomery and invokes arbitrary `Program`s as tools** without breaking the isolation and type-safety boundaries of the lower crates:

1. **Zero coupling in `Program`s:** A `Program` (such as a `Tree` reader/editor, a compiler check, or a Git fetch) is a stateless typed computation (`Input -> Result`). It must never know whether it is called by a CLI, a typed `Reactor`, a test, or an LLM. Programs must not depend on an LLM crate or downgrade typed inputs like `Ref<Tree>` into JSON strings or `ErasedRef`.
2. **Hot-pluggable tools without recompiling the loop:** A generic LLM session loop must be able to expose any `.wasm` `Program` bundle as a tool purely from its embedded `ProgramManifest` and a per-session binding recipe, without linking against every tool crate in the workspace.
3. **Quarantined type erasure:** Domain `Program`s and domain `Reactor`s stay strictly typed with `Ref<K>`. `ErasedRef` is confined to generic infrastructure seams (`Journal`, `Driver`, and the generic LLM session orchestrator), and every erased boundary is checked against `Shape::Link` / `KindSchema` metadata.
4. **Provider independence with production controls:** Anthropic, OpenAI (Chat Completions and Responses), Gemini, OpenAI-compatible self-hosted/proxy endpoints, and deterministic test mocks should all plug into the same session loop as ordinary `ProgramRef`s speaking one uniform turn contract (`LlmTurnInput -> LlmTurnResult`) — covering reasoning/thinking controls, explicit prompt cache retention policies, prefix-stability guarantees, normalized cache hit rate accounting, `ToolChoice`, structured outputs, multimodal `Ref<Blob>` attachments, and typed retryable vs fatal provider outcomes — with zero external host binary dependencies.
5. **Safe parallelism, durable persistence, and composable clusters:** Read-only tool calls in a single LLM turn should fan out concurrently in one `Batch`, write calls on shared state must serialize deterministically, full session state must persist durably in `Journal`, and custom outer loops or multi-agent clusters must compose directly over `Journal` events.

## Decision

### 1. Crate layout: `aethereal-bloomery-llm`

Introduce **`crates/aethereal-bloomery-llm`**, `#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`, following the `aethereal-bloomery-{library}` naming convention and `bloomery.llm.*` wire namespace:

- **Core (default, `#![no_std]` + `alloc`, zero actor/HTTP runtime dependencies):** depends only on `aethereal-data` (`feature = "json"`), `aethereal-bloomery-journal` (`default-features = false`), `aethereal-bloomery-program` (`default-features = false`), `aethereal-bloomery-effects` (`default-features = false`, pure `#![no_std]` contracts for `HttpsAuth`), and, from Phase 3 when `SessionReactor` enters, `aethereal-bloomery-reactor` (`default-features = false`). Contains:
  - Vocabulary, provider contract (`LlmTurnInput` / `LlmTurnResult`), `ThinkingConfig`, `CachePolicy`, `ToolChoice`, `SamplingConfig`, `MediaRef`, normalized `TokenUsage`, `ToolOffer` / `SlotDecl` / `OutputBinding`, and session journal events.
  - The `ToolOffer` ↔ `ProgramManifest` validator, JSON Schema generator, tool input encoder, and tool result decoder.
  - The pure dataflow wave scheduler for tool calls.
  - The generic `SessionView`, cache-metrics fold, and `SessionReactor`.
  - The typed Rust authoring seam `SessionBuilder` / `Slot<K>` / `FieldRef<Owner, T>` / `field!`, compiling to plain `SessionOpened` / `ToolOffer` / `SlotDecl`.
- **Provider programs (the `provider` module):** concrete `Sampled` `Program` implementations translating `LlmTurnInput` / `LlmTurnResult` to vendor HTTPS APIs over `aethereal-bloomery-effects::https` (starting with the Anthropic Messages API in Phase 4, §9). They need nothing the core does not already depend on, the effect's `no_std` contract and `aethereal-data`'s JSON and Base64, so they sit behind no feature; a guest bundle declares the providers it ships. The session loop names no vendor: a session names its provider by `ProgramRef`.

All text in `Plain` kinds uses `Str` and `BoundedStr<N>` (ADR-0062).

### 2. Typed-first boundary rule

- Domain `Program`s (`ReadFile`, `EditFile`, `RunCheck`, etc.) and domain `Reactor`s declare concrete typed `Ref<K>` fields and never use `ErasedRef` to make themselves tool-compatible.
- `ErasedRef` in `aethereal-bloomery-llm` is strictly confined to the generic session orchestrator (`SlotDecl`, `SessionView` slot table, and `SessionReactor` staging/reading unknown tool bundles).

### 3. Vocabulary and uniform LLM provider contract (`bloomery.llm.*`)

Validated bounded identifiers:

- `SessionId(BoundedStr<64>)` — non-empty session identifier.
- `ToolName(BoundedStr<64>)` — LLM-facing tool identifier (`[A-Za-z_][A-Za-z0-9_-]{0,63}`, matching provider tool-name grammars).
- `SlotName(BoundedStr<64>)` — non-empty named state slot identifier (e.g. `"workspace"`).
- `FieldName(BoundedStr<128>)` — non-empty struct field name matching `FieldNode::name`.
- `AgentProfileName(BoundedStr<64>)` — the logical name of an external agent profile the host configures (`[A-Za-z0-9_-]{1,64}`, such as `claude` or `agy`), a kind of its own (`bloomery.llm.agent_profile_name`, keyed by its id). A session names the profile and the host alone resolves it to what it runs, so a session a guest writes chooses among the agents the host allows and never names a path, an option, or a command.

Uniform provider contract — every LLM provider (Anthropic, OpenAI, Gemini, OpenAI-compatible proxies, deterministic mocks) is a `Program` with `Input = LlmTurnInput` and `Result = LlmTurnResult`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.role")]
pub enum Role {
    User,
    Assistant,
}

/// Supported multimodal MIME types for binary `Blob` attachments.
///
/// New variants may be appended later; historical records remain readable under
/// their stored `KindSchema` / `KindId` (ADR-0006, ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.media_type")]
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
#[kind(name = "bloomery.llm.media_ref")]
pub struct MediaRef {
    pub media_type: MediaType,
    pub data: Ref<Blob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.content_block")]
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
#[kind(name = "bloomery.llm.message")]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_declaration")]
pub struct ToolDeclaration {
    pub name: ToolName,
    pub description: Str,
    pub input_schema: Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_choice")]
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
#[kind(name = "bloomery.llm.reasoning_effort")]
pub enum ReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.thinking_config")]
pub enum ThinkingConfig {
    Off,
    /// Adaptive reasoning at a requested effort level.
    Effort(ReasoningEffort),
    /// Explicit thinking token budget.
    Budget { budget_tokens: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.cache_policy")]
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
#[kind(name = "bloomery.llm.sampling_config")]
pub struct SamplingConfig {
    pub temperature_millis: Option<u32>,
    pub top_p_millis: Option<u32>,
    pub stop_sequences: Vec<Str>,
}

/// Optional TLS endpoint override matching `aethereal-bloomery-effects::https::HttpsRequest`,
/// allowing one compiled provider bundle to target loopback TLS tests, proxies, or
/// OpenAI-compatible self-hosted servers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.provider_endpoint")]
pub struct ProviderEndpoint {
    pub host: Str,
    pub port: u16,
    pub path: Option<Str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.stop_reason")]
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
#[kind(name = "bloomery.llm.token_usage")]
pub struct TokenUsage {
    pub uncached_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.turn_input")]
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
    /// Typed outbound HTTPS auth descriptor from `aethereal-bloomery-effects::https`
    /// naming a host-managed secret (never raw key material).
    pub auth: Option<HttpsAuth>,
    /// Optional vendor-specific escape hatch (e.g., OpenAI `prompt_cache_key`,
    /// Anthropic beta flags, Gemini safety settings).
    pub provider_options: Option<Json>,
}

/// Typed provider turn outcomes — separating recoverable API conditions from
/// `FaultError` (reserved for program bugs, malformed wire responses, or crashes).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.turn_result")]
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

- **Why `auth: Option<HttpsAuth>`:** Reuses `aethereal-bloomery-effects::https::HttpsAuth` (`#![no_std]`, zero host dependencies) directly rather than inventing a raw `Str` secret name, supporting `x-api-key`, `Authorization: Bearer`, and `Basic` auth across Anthropic, OpenAI, Gemini, and proxies. *(Note: `aethereal-secrets::SecretName` currently sits in a crate that unconditionally depends on `aethereal-actor`, which is why `HttpsAuth` holds `secret: Str` today; gating `aethereal-secrets`'s actor module behind a feature later upgrades both `HttpsAuth` and `LlmTurnInput` to validated `SecretName` in one place.)*
- **Why typed `LlmTurnResult` error variants:** In production, `429 Too Many Requests`, Anthropic `529 Overloaded`, transient `5xx` responses, and `context_length_exceeded` are routine domain outcomes, not program crashes (ADR-0064). Modelling `RateLimited { retry_after_millis, detail }` and `ContextLengthExceeded { detail }` as typed `LlmTurnResult` variants prevents transient API hiccups from killing a multi-turn session, enabling clean backoff retries or automatic `SessionCompacted` workflows.
- **Why both `ContentBlock::Thinking` and `ContentBlock::Opaque`:** UI screens and logs can display human-readable reasoning text directly from `Thinking.text` without parsing vendor JSON, while providers receive the exact `signature` back to satisfy Anthropic/Gemini tool-loop validation. `Opaque { tag, data }` handles redacted thinking blocks, OpenAI encrypted reasoning items, and future vendor-specific blocks without breaking `bloomery.llm.message`'s `KindId`. Providers ignore `Thinking` signatures or `Opaque` blocks whose `tag` they do not recognize.

### 4. Binding `Program`s as tools without coupling: `SlotDecl` and `ToolOffer`

State threaded across tool calls lives in **named, typed session slots**. Each slot declares its exact target `(KindKey, KindId)` up front, making mismatched slot states unrepresentable:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.slot_decl")]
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
#[kind(name = "bloomery.llm.output_binding")]
pub enum OutputBinding {
    /// Bind the tool's root `Transition.result` artifact directly into the slot.
    Root(SlotName),
    /// Bind named `Ref<K>` fields of a struct result into slots.
    Fields(BTreeMap<FieldName, SlotName>),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_offer")]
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
4. **Tool result decoding (`decode_tool_result(offer, manifest, result_ref, result_bytes, slots, max_tool_result_bytes, budget) -> Result<DecodedToolResult { content, attachments, slot_updates }, ToolDecodeError>`):**
   - Refuses a `result_ref` not of `manifest.result`'s `(KindKey, KindId)`, or whose digest is not the framed address of `result_bytes`.
   - Extracts slot updates:
     - `OutputBinding::Root(slot)`: updates `slot` to `result_ref` directly (preserving its `KindKey`, `KindId`, and `Digest`).
     - `OutputBinding::Fields(map)`: extracts each bound field's bytes via `SchemaNodes` named-field extents — pairing a 32-byte `Digest` with the slot's declared `(KindKey, KindId)` (for `Ref<K>`), or decoding the inline 48-byte `ErasedRef` and verifying its `(KindKey, KindId)` matches the slot — producing `BTreeMap<SlotName, ErasedRef>`.
   - Formats the LLM-facing `ToolResult` content and multimodal attachments:
     - Bound output fields are **stripped** from the JSON returned to the LLM (symmetric with `input_bindings`, preventing raw 64-character hex digests from polluting conversation context).
     - If the entire root result was bound (`OutputBinding::Root`) or all struct fields were bound, the LLM receives `"ok"`.
     - With no output binding and `manifest.result` equal to `MediaResult` (`bloomery.llm.media_result`), `decode_tool_result` decodes `MediaResult { text, attachments }`, surfacing `text` as `content` and preserving `attachments: Vec<MediaRef>` into `ToolCallSettled.attachments` so direct LLM providers emit multimodal blocks and ACP/MCP hosts read the PNG `Blob` and answer with `Called::Image` (via `Output::JsonOrImage`).
     - With no output binding otherwise, the LLM receives the result's whole JSON.
     - If the formatted text exceeds `max_tool_result_bytes`, it is deterministically cut to at most `max_tool_result_bytes` bytes on a UTF-8 boundary and a `[truncated: N bytes omitted]` suffix is appended, while the full untruncated `Transition.result` artifact remains intact in `Journal`.

#### Typed authoring in Rust: `SessionBuilder`, `Slot<K>`, `FieldRef`, and `field!`

`ToolOffer` and `SlotDecl` are plain data, so any caller (a reactor, an operator tool, a model) can write a session, and every session is checked against its bundles' manifests by `validate_offer` before its first turn. Rust code that links the tools' crates can do better: have the compiler prove each binding, with no `unsafe`, no procedural macro, and no `ErasedRef` in its hands.

```rust
let mut session = SessionBuilder::new(id, provider, model, system); // defaults for every other setting
let workspace: Slot<Tree> = session.slot(SlotName::parse("workspace")?, tree)?;
session
    .offer::<EditFile>(ToolName::parse("edit_file")?, tools_bundle)?
    .bind_input(field!(EditFileInput::workspace), &workspace)?
    .bind_output(field!(Edited::workspace), &workspace)?;
let opened: SessionOpened = session.build();

let mut agent = SessionBuilder::acp(id, AgentProfileName::parse("claude")?, system); // an external agent drives it
agent.model(model).mode(mode);
```

`SessionBuilder<D>` is typed by its session's driver, `ProgramDriver` by default: `SessionBuilder::new(id, provider, model, system)` begins a `SessionBuilder<ProgramDriver>`, and `SessionBuilder::acp(id, agent, system)` a `SessionBuilder<AcpDriver>`. Both declare slots (`slot`, `empty_slot`), offer tools through the same `OfferBuilder`, set `max_tool_result_bytes`, and `build` the `SessionOpened`. A provider's settings (`max_tokens`, `max_turns_per_prompt`, `thinking`, `cache_policy`, `sampling`, `tool_choice`, `output_schema`, `endpoint`, `auth`, `provider_options`) are methods of `SessionBuilder<ProgramDriver>` alone, and an agent's (`model`, `mode`, and `resume`, which sets `external_session_id`) of `SessionBuilder<AcpDriver>` alone, so setting one on the other's session does not compile.

- `Slot<K>` is a slot's name and a `PhantomData<fn() -> K>`, made only by `SessionBuilder::slot::<K>(name, Ref<K>)` (a `SlotDecl::Filled`) or `empty_slot::<K>(name)` (a `SlotDecl::Empty { kind_key: K::KEY, kind_id: KindId::of::<K>() }`).
- `FieldRef<Owner, T>` is a field's name and a `PhantomData<fn(&Owner) -> &T>`, made by `FieldRef::from_projector(name, fn(&Owner) -> &T)`. `field!(Owner::field)` writes `from_projector(stringify!(field), |owner: &Owner| &owner.field)`: the projector is never called, but that it compiles proves `Owner` has the field and gives its exact type `T`.
- `OfferBuilder<'_, P: Program>` takes `bind_input<K>(FieldRef<P::Input, Ref<K>>, &Slot<K>)`, `bind_output<K>(FieldRef<P::Result, Ref<K>>, &Slot<K>)`, and `bind_output_root(&Slot<P::Result>)`. A field of another struct than the program's input or result, a field that is not a `Ref<K>`, and a slot of another kind than the field's reference do not compile (the crate's `compile_fail` doctests hold each).
- What the types cannot see is refused as a `BuilderError`: a slot or tool name declared twice, an input field bound twice, a result bound twice (whole and by field, whole twice, a field twice, or two fields to one slot), and a slot the session does not declare of that kind (a `Slot<K>` of another builder).

The builder adds no wire shape: what it builds is the `SessionOpened` any other author writes, checked by `validate_offer` at the first turn as every session is, since the bundles, not the Rust types the builder saw, are what run.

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

#### Journal events (`bloomery.llm.*`)

External control events (submitted by callers):
- `SessionOpened { session: SessionId, driver: SessionDriver, system: Str, tools: Vec<ToolOffer>, slots: BTreeMap<SlotName, SlotDecl>, max_tool_result_bytes: u32 }` — what every session declares whoever answers it, and the `SessionDriver` (`bloomery.llm.session_driver`) that does:
  - `Program(ProgramDriver)` (`bloomery.llm.program_driver`): `{ provider: ProgramRef, model: Str, max_tokens: u32, max_turns_per_prompt: u32, thinking: ThinkingConfig, cache_policy: CachePolicy, sampling: SamplingConfig, tool_choice: ToolChoice, output_schema: Option<Json>, endpoint: Option<ProviderEndpoint>, auth: Option<HttpsAuth>, provider_options: Option<Json> }`, a provider program `SessionReactor` asks turn by turn; `ProgramDriver::turn_input` writes each turn's `LlmTurnInput` from it and the session's system prompt, messages, and tool declarations.
  - `Acp(AcpDriver)` (`bloomery.llm.acp_driver`): `{ agent: AgentProfileName, model: Option<Str>, mode: Option<Str>, external_session_id: Option<Str> }`, an external agent speaking the Agent Client Protocol, which keeps its own loop: the host runs the profile `agent`, asking for `model` and `mode` when given and resuming the agent's own session `external_session_id` when given, and records each prompt's tool calls as `ToolCallSettled` and its end as `TurnCompleted`. The settings of a provider loop (`max_tokens`, `max_turns_per_prompt`, reasoning, caching, sampling, tool choice, credentials) are the agent's own concern and have no place here.
- `UserPrompted { session: SessionId, content: Str, attachments: Vec<MediaRef> }` — initiates or continues a multi-turn conversation; resets the per-prompt turn counter.
- `SessionCancelled { session: SessionId, reason: Str }` — stops further scheduling for `session`.
- `SessionRetryRequested { session: SessionId }` — resumes a paused session after a `RateLimited` pause or `SessionCompacted` event.
- `ProgramBundleUpgraded { from: Ref<Blob>, to: Ref<Blob> }` — rewrites bundled program `.wasm` references across open sessions after a host release upgrade.
- `SessionSlotsAdded { session: SessionId, slots: BTreeMap<SlotName, SlotDecl> }` — adds newly introduced slots to an open session (e.g. when a host or reactor upgrade introduces a slot such as `owned_branch` required by upgraded core tools) without overwriting any slot already declared on the session.
- `SessionToolsUpdated { session: SessionId, tools: Vec<ToolOffer> }` — replaces an open session's offered tool list (e.g. when a host or reactor upgrade adds new core tools or retires obsolete ones) while preserving its system prompt, transcript, slots, and driver.

Reactor progress & outcome events (emitted by `SessionReactor` atomically alongside `Requested` events so `SessionView` and external observers never need to inspect erased tool artifacts or `.wasm` manifests):
- `LlmTurnDispatched { session: SessionId, turn_index: u32, input: Ref<LlmTurnInput> }` — emitted in the same `Batch` as the provider `Requested`, binding that `Requested` `Seq` to `(session, turn_index)`.
- `LlmTurnReceived { session: SessionId, turn_index: u32, result: Ref<LlmTurnResult>, assistant_message: Message, stop_reason: StopReason, usage: Option<TokenUsage> }` — records a `LlmTurnResult::Completed` response and normalized token/cache usage in the transcript.
- `SessionPaused { session: SessionId, reason: PauseReason }` — emitted on `LlmTurnResult::RateLimited { retry_after_millis, detail }` or `LlmTurnResult::ContextLengthExceeded { detail }` so an outer retry/compaction `Reactor` can back off or compact and emit `SessionRetryRequested` without killing the session.
- `ToolWaveDispatched { session: SessionId, turn_index: u32, wave_index: u32, calls: Vec<ToolCallDispatch>, immediate_errors: Vec<ContentBlock> }` — emitted in the same `Batch` as the wave's tool `Requested` events, binding each `Requested` `Seq` (in batch order) to its `(tool_use_id, tool_name)` and recording any immediate validation/encoding error `ToolResult` blocks.
- `ToolCallSettled { session: SessionId, tool_use_id: Str, tool_name: ToolName, content: Str, attachments: Vec<MediaRef>, is_error: bool, slot_updates: BTreeMap<SlotName, ErasedRef> }` — records the decoded tool result (or recoverable tool `Fault`) and any slot updates, naming the tool, so the view, a UI, or an outer reactor knows which tool settled without reading the turn that called it (an external agent's calls have no such turn).
- `TurnCompleted { session: SessionId, stop_reason: TurnStopReason, assistant_text: Str, slots: BTreeMap<SlotName, ErasedRef> }` — emitted when the LLM finishes (`EndTurn`, `MaxTokens`, `Refusal`) or hits `max_turns_per_prompt`, publishing the final slot snapshot (so downstream workflows can move a `Head<Tree>` or `Head<Commit>` cleanly).

Of these, a session an `Acp` driver drives is recorded by its host with `ToolCallSettled`, `TurnCompleted`, and `SessionFaulted` alone; the rest are the provider loop's.
- `SessionFaulted { session: SessionId, detail: Str }` — emitted on unrecoverable session errors (provider `Fault`, `LlmTurnResult::Rejected`, or invalid `ToolOffer` against bundle manifest).

#### State machine (`SessionView` + `SessionReactor`)

`SessionView` (`bloomery.llm.session`) is a **100% pure, typed fold** over the `bloomery.llm.*` events above and `aethereal_bloomery_program::{Requested, Transition, Memoized, Fault}`, its `Subscribes` an `Event<K>` of each (ADR-0065). It never reads an artifact, so never a `.wasm` bundle or a tool's erased bytes:

- It keeps one `SessionState` per session: the configuration from `SessionOpened`, a `SessionStatus` (`Idle`, `Dispatching { turn_index, trigger }`, `WaitingProvider { turn_index }`, `RunningTools { turn_index, wave_index }`, `RunningExternal { trigger }`, `Paused(PauseReason)`, `Cancelled { reason }`, `Faulted { detail }`), the current `slots`, the prompt's messages (each with the entry that added it, so a compaction through an entry replaces exactly what it covers), the turn counts, cumulative and last-turn `TokenUsage`, and, while tools run, the turn's `ToolUse` calls, their `plan_waves` waves, each call of the running wave with its request and how its run ended, and the settled results keyed by the call's place in the turn.
- **Binding requests to sessions.** A batch of the reactor emits the event that dispatches a provider turn or a tool wave before its requests, all caused by the entry it reacts to. The view queues one binding per request under that cause, and binds each `Requested` with the same cause, in batch order, to its `(SessionId, InFlightRole::{ProviderTurn, ToolCall})` (checking it requests the program bound), so sessions dispatching at once never cross. A run's terminal entry is bound to its request by its own cause in turn.
- **Taking prompts.** A `UserPrompted` is taken only by an `Idle` session, and a `SessionRetryRequested` only by a `Paused` one: either moves it to `Dispatching { trigger }`, naming the one reaction, the reaction to that entry, that asks the provider for the turn. A second prompt before that reaction commits finds the session busy and is not taken; a prompt to a busy, paused, or ended session is ignored.
- **A cancel recorded before its session opens.** A session is opened by a reaction to the entry that asked for it, so an ask and a cancel sent at once both stand in the log ahead of the `SessionOpened`. A fold of sessions keeps such a cancel (`EarlyCancels`) until the session opens, and reads the opening's cause: an opening that answers an entry from before the cancel opens a session already `Cancelled`, whose prompt is not taken, and one that answers a later entry asks anew and opens `Idle`.
- **Turn indexes** count answered turns from zero across the session: a retry asks for the same index again.
- **Sessions an external agent drives** fold from the same events, with the same transcript, slots, and counts, so a UI reads either alike and a session can be handed from one driver to another cold, its transcript whole:
  - A `UserPrompted` taken while `Idle` appends the user's message, as for a provider, and moves the session to `RunningExternal { trigger }`; a prompt while it runs is not taken.
  - A `ToolCallSettled` while `RunningExternal` fills the slots it updates and appends the call and its answer as a provider's tool loop does: an assistant message of one `ToolUse { id, name, input: {} }` (the agent keeps the call's arguments; its host records the result alone) and a user message of its `ToolResult`, so every call in the transcript is answered.
  - A `TurnCompleted` while `RunningExternal` appends the agent's last text as an assistant message (none when empty), fills the slots it publishes, counts one turn (with no token usage, which the agent does not report), and returns the session to `Idle`.
  - `SessionCancelled` and `SessionFaulted` end it as they end any session; `SessionCompacted` folds while it is `Idle`. The provider loop's events (`SessionRetryRequested`, `LlmTurnDispatched`, `LlmTurnReceived`, `SessionPaused`, `ToolWaveDispatched`) find it in no phase that takes them, so they change nothing; it makes no request, so no run binds to it.
- `SessionCompacted` is folded only while `Idle` or `Paused`, when no turn is half done.
- It answers `SessionQuery` (`bloomery.llm.session_query`: `BySession(SessionId)`, `ByRequest(Seq)`, `Metrics(SessionId)`) with `SessionAnswer` (`bloomery.llm.session_answer`: the `SessionState`, the request's `InFlight` with its session's state, `SessionMetrics`, or `Unknown`).

`SessionReactor` (`bloomery.llm.session`) is the sole component that reads `.wasm` manifests and bridges erased tool payloads. It drives the sessions a `Program` driver drives, and takes nothing of those an `Acp` driver drives, whose host runs them. Its typed contract (ADR-0065) is:

- `Subscribes = (Event<UserPrompted>, Event<SessionRetryRequested>, Event<Transition>, Event<Memoized>, Event<Fault>)`. A run's end is matched as an event, not as an `Artifact<K>`, because a tool's result kind is chosen by each session's offers and a `Fault` produces no artifact; the reactor tells its own runs from others by asking the view who requested them.
- `Reads = (SessionView,)`.
- `Emits = (Event<LlmTurnDispatched>, Event<LlmTurnReceived>, Event<ToolWaveDispatched>, Event<ToolCallSettled>, Event<TurnCompleted>, Event<SessionPaused>, Event<SessionFaulted>, AnyRequest)`. Its requests are `AnyRequest`, through `request_erased`, because the provider and the tools are programs each session's `SessionOpened` names, never ones the reactor is built with.
- `Config = ()`: everything a session needs it carries in its own events.

Every reaction that needs the tools reads every tool bundle of the session (and any results it decodes) in **one** mixed `ReadBatch`, checks every offer with `validate_offer`, and declares the tools with `tool_declarations`, so every turn's prompt opens with the same text; a bundle that does not read or an offer that does not fit faults the session. The events a reaction emits it applies to the `SessionState` the view answered it, with the same fold, so what it decides next is what the view will hold.

1. On `UserPrompted` / `SessionRetryRequested` whose entry is the session's `Dispatching` trigger: stages `LlmTurnInput` (typed `env.stage`), emits `LlmTurnDispatched` + `env.request_erased(provider, input.erase())` in one `Batch`.
2. On the provider's `Transition` / `Memoized` for the turn awaited: reads `LlmTurnResult` (typed `env.read`):
   - `RateLimited` / `ContextLengthExceeded`: emits `SessionPaused`.
   - `Rejected`: emits `SessionFaulted`.
   - `Completed`: emits `LlmTurnReceived`; with no `ToolUse` blocks emits `TurnCompleted` (`EndTurn`, `MaxTokens`, or `Refusal`); when the prompt has taken `max_turns_per_prompt` turns emits `TurnCompleted { stop_reason: MaxTurns }`; otherwise dispatches wave 0: each call encoded with `encode_tool_input`, staged with `env.stage_erased`, and requested, `ToolWaveDispatched` first, in one `Batch`. A call of an unknown tool, with arguments that do not fit, or of an `Empty` bound slot is an immediate `ToolResult { is_error: true }`; a wave whose every call was refused leaves nothing to wait for, so the next wave, or the next turn, is dispatched in the same batch.
3. On a tool call's `Transition` / `Memoized` / `Fault` (ignored unless it ends a call of the running wave of a session neither cancelled nor faulted): a `Fault` settles as `ToolCallSettled { is_error: true, content: fault.detail }`; a result is decoded with `decode_tool_result` (a result that does not decode settles as a recoverable error), and the reaction emits the call's `ToolCallSettled`.
   - **Closing a wave.** A view answers as of the entry reacted to. When two calls of a wave end before either is settled, the reaction to the second run's end cannot see the first call's `ToolCallSettled`, which is committed after that end. So the wave is closed by the reaction to the run that ends **last**: the only one whose view shows every call of the wave ended. It decodes every result of the wave not yet settled as of its entry, exactly as their own reactions do (decoding is pure, so the settlements are the same), applies their slot updates, and dispatches the next wave with the updated slots, or appends the `ToolResult` blocks in the model's `ToolUse` order as one user message and dispatches the next turn. Every other call's settlement is committed by its own reaction, before the closing one, so the view has folded all of them when it folds the next dispatch.
4. On the provider's `Fault`: emits `SessionFaulted`.

A turn that hits `max_turns_per_prompt` while calling tools leaves those calls unrun. Every provider requires each `ToolUse` to be answered, so the view answers them (`is_error: true`, "not run") at the head of the session's next prompt.

A provider that can refuse for now must be a `Sampled` program, as every live provider is: a `Pure` one's result is reused for the same input, so retrying the same turn would be answered with the same refusal.

### 7. Prompt cache stability guarantees and cache hit rate monitoring

Prompt caching depends on byte-identical prefixes across turns. `aethereal-bloomery-llm` protects cache hit rate structurally and makes cache behavior directly observable from the `Journal`:

1. **Prefix stability by construction:**
   - `SessionOpened.system` is immutable for the session; `SessionOpened.tools` stays fixed across steady-state turns and changes only on explicit `SessionToolsUpdated` upgrades.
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

`aethereal-bloomery-llm` does not introduce a separate agent-graph DSL. Custom loops and multi-agent clusters compose directly out of `Journal` events, `View`s, and typed `Reactor`s:

- **Single-agent tool loop (pure data):** append `SessionOpened` + `UserPrompted`; `SessionReactor` drives the inner LLM ↔ tool loop until `TurnCompleted`.
- **Custom outer loops (typed `Reactor`):** deterministic workflows (e.g., *Code → Run Tests → Retry on failure → Review → Commit*) are written as small typed `Reactor`s reacting to `TurnCompleted` and `SessionPaused`. They pull typed slot refs (`slot.typed::<Tree>()`), request typed `Program`s (builds, linters, test suites), handle backoff retries (`SessionRetryRequested`) or compaction (`SessionCompacted`), send follow-up `UserPrompted` events to continue the same session with diagnostics, or emit `HeadMoved` when gates pass.
- **Fan-out / fan-in clusters:** an orchestrator `Reactor` emits `N` `SessionOpened` + `UserPrompted` events in one `Batch`. Because `SessionView` keys state by `SessionId` and every session works on an immutable content-addressed `Ref<Tree>` slot, `N` agents run concurrently with zero filesystem or worktree lock collisions. When all `N` emit `TurnCompleted`, the orchestrator merges or synthesizes their outputs.
- **Peer message-board swarms:** a `BoardReactor` routes `TurnCompleted` (or post-message tool outcomes) into `UserPrompted` wakeups on mentioned peer `SessionId`s, with every turn and wakeup durable in `Journal`.
- **Future LLM-spawned subagents:** a subagent tool follows the exact same `Slot` and `plan_waves` contract as `ToolOffer` — executing a child `SessionOpened` + `UserPrompted` → `TurnCompleted` instead of `Requested` → `Transition` — so read-only subagents fan out in parallel while write-slot subagents serialize cleanly without changing `Program`s.

### 9. Concrete LLM provider `Program`s (Phase 4)

Live LLM providers are ordinary `Sampled` `Program`s taking `LlmTurnInput` and returning `LlmTurnResult`, in the crate's `provider` module, each behind no feature: a provider is a pure function of the turn and its host's answers, so it adds no dependency the core does not already have.

The first is `provider::anthropic::AnthropicMessages` (`bloomery.llm.provider.anthropic`, `Mode = Sampled<(HttpsRequest,)>`), the **Anthropic Messages API** over `aethereal-bloomery-effects::https` (`https_fetch`) and `HttpsAuth` (ADR-0066, ADR-0067), so API keys never enter `LlmTurnInput`, the `Journal`, or `.wasm` memory. A run is three pure steps around two round trips:

1. **Media.** Every `MediaRef` of the turn (`ContentBlock::Media` and `ToolResult.attachments`) is gathered once by its `Ref<Blob>` and read in **one** `ReadBatch` (none when there are none), each blob written in RFC 4648 Base64 by `aethereal-data::base64`, the codec the HTTP client's `Basic` credentials and MCP's names share. Images (`png`, `jpeg`, `webp`, `gif`) become `image` blocks and PDFs `document` blocks, each with a `base64` source. Audio and video, which the API does not take, refuse the turn before anything is read (below).
2. **Request.** The turn is written as one JSON body, its members in a fixed order (`model`, `max_tokens`, `system`, `tools`, `tool_choice`, `messages`, `thinking`, `output_config`, `temperature`, `top_p`, `stop_sequences`, then the options passed on), so the same turn is the same bytes:
   - `system` is a one-text-block array, and left out when empty; `tools` is written in the input's order (already sorted by `ToolName`), and `tool_choice` (`auto`, `any`, `none`, or `tool` with its name) only beside tools.
   - `ThinkingConfig::Budget` is `thinking: {type: "enabled", budget_tokens}`; `ThinkingConfig::Effort` is `thinking: {type: "adaptive"}` with `output_config.effort` (`Minimal` and `Low` are `low`, then `medium`, `high`, `max`). An `output_schema` is `output_config.format: {type: "json_schema", schema}`, in the same `output_config` as the effort. `temperature` and `top_p` are sent only when thinking is `Off`, as the API refuses them beside reasoning, written from their thousandths with integer arithmetic (`700` is `0.7`, `25` is `0.025`).
   - `CachePolicy` places up to three `cache_control` breakpoints: the system block, the last tool, and the last block of the last user message that can hold one (text, media, or a tool's result). `ProviderDefault` is `{type: "ephemeral"}`; `Retain` is `ttl: "5m"` up to 300 seconds and `"1h"` beyond; `Off` places none.
   - A `Thinking` block is sent only when its `tag` is `ANTHROPIC_TAG` (`"anthropic"`) and it has a signature; an `Opaque` block only when its `tag` is `ANTHROPIC_TAG`, as its stored JSON. A message none of whose blocks is sent is left out, as the API refuses empty content. A `ToolResult` without attachments is its text; with them, an array of its text (when not empty) and its media blocks.
   - `provider_options`, when given, must be a JSON object: `anthropic_version` (a string) replaces the `anthropic-version` header (`2023-06-01` by default), `anthropic_beta` (a string, or an array joined by commas) sets `anthropic-beta`, and every other member is written into the body as it is. A member naming a field the turn writes (`model`, `messages`, `thinking`, sampling, and `stream`, since the program reads one response whole, among them) is refused rather than let rewrite the turn.
   - The request is a `POST` to `LlmTurnInput.endpoint` (`api.anthropic.com:443` and `/v1/messages` by default; a path override is optional), sent with `LlmTurnInput.auth`, so the same compiled bundle reaches production, a proxy, or the in-process loopback TLS test server with zero external network calls.
3. **Response.** What the host answered is classed as the session takes it:
   - `200` is read into `Completed`: `text`, `thinking` (with its `signature`, tagged `ANTHROPIC_TAG`), and `tool_use` blocks into their own `ContentBlock`s, and any other block (`redacted_thinking`, a server tool's blocks, a block the API adds later) kept whole as `Opaque { tag: ANTHROPIC_TAG }` to be echoed back; `stop_reason` `end_turn`, `stop_sequence`, and `pause_turn` end the turn, `tool_use` calls tools, `max_tokens` and `model_context_window_exceeded` are `MaxTokens`, and `refusal` is `Refusal`. `usage` is normalized: `input_tokens` is `uncached_input_tokens` (the API reports cache reads and writes apart), the cache counts are zero when missing, and `thinking_tokens` is zero, as the API counts reasoning in `output_tokens`.
   - `408`, `429`, and every `5xx` (the API's `529` overload among them) are `RateLimited`, `retry_after_millis` read from `retry-after-ms` or `retry-after` (seconds, decimal allowed; a date is ignored).
   - `400` or `413` whose `error.type` is `request_too_large` or whose `error.message` names the prompt's length (`prompt is too long`, `too many tokens`, `context length`, `context window`, `exceed context`) is `ContextLengthExceeded`; every other `4xx` is `Rejected`. Each detail is the status, the API's `error.type`, and its `error.message` (or the body as text), cut to 1024 bytes.
   - A request the host answered with no response: a server not reached or no response come whole is `RateLimited`, as is a secret store whose storage failed; a secret missing, unopenable, or unwritable is `Rejected { status_code: 401 }`, and one whose scope denies the server `Rejected { status_code: 403 }`, as the API answers a bad key.
   - `FaultError` is kept for what no retry mends and no caller caused: a `200` that is not a message (not JSON, no `content` array, a block with no `type`, a tool's call with no id, a name no tool may have, or arguments that are not an object, an unknown or missing stop reason), a status the API never answers a message with (`1xx`, `204`, `3xx`), and a request the host would not write (`HttpsError::InvalidRequest`).

**A turn the program will not send is `Rejected { status_code: 400 }`, not a fault.** An audio or video attachment, or `provider_options` that are not an object or would rewrite the turn, are the caller's input, which the API would itself refuse with `400 invalid_request_error`; answering as it would keeps the run a `Transition` whose result says why, and `SessionReactor` faults the session with that detail exactly as for a rejection the API sends. A `FaultError` would say the program failed, which it did not.

## Consequences

- **`Program`s remain 100% tool-agnostic and typed:** `aethereal-bloomery-program`, `aethereal-bloomery-tree`, and future workspace/build programs take and return typed `Ref<K>` values with zero knowledge of LLMs or JSON tool schemas.
- **Zero changes to `Driver`, `Reactors`, or the WASM host wire protocol:** all dynamic tool orchestration runs on top of the already-merged `Shape::Link`, `Batch::stage_erased`, `ReadBatch::add_erased`, and `ReactorEnv::{stage_erased, request_erased, read_erased}` primitives.
- **Strong static + append-time verification across the erased boundary:** `validate_offer` checks `Shape::Link` `KindKey`s before turn 1; `Batch::stage_erased` mechanically checks citations against `SchemaNodes::validate_links`; `Journal::Append` checks every cited artifact exists with matching `KindId`.
- **Single-writer slot semantics:** within a wave, at most one call may write a given slot `S`, avoiding merge ambiguity on opaque artifact kinds; concurrent readers still parallelize freely.
- **Resilient production operation:** transient rate limits (`RateLimited`) and context overflows (`ContextLengthExceeded`) pause cleanly for retry or compaction instead of crashing sessions; `max_tool_result_bytes` guards context windows; `CachePolicy` + prefix determinism preserve prompt cache hit rates.
- **Provider agility:** swapping models, endpoints, credentials, or providers (including deterministic `Pure` mock providers in tests) only changes `SessionOpened`; so does handing a session to an external agent over ACP, which the same view folds into the same transcript and slots.
- **Tradeoff — loop re-entries:** a prompt is one chain of causes from its `UserPrompted`, and `SessionReactor` reacts on it once to dispatch the first turn, once to each turn's answer, and once to close each tool wave, so the reactors' `most_loop_iterations` (16 by default) bounds what one prompt may take: a prompt whose turns each run one wave reaches the limit on its ninth turn's answer, which the host refuses as `LoopLimit`, leaving the session waiting on that turn. A host running sessions sets `most_loop_iterations` above `1 + turns × (waves per turn + 1)` for the `max_turns_per_prompt` its sessions allow. The acyclic `most_causal_depth` (256 by default) does not bind first: each such turn adds four `Cause::Entry` hops, a request and its run for the provider and for the wave.
- **Tradeoff — struct-root inputs:** tools offered to an LLM must have a `SchemaNode::Struct` root input (most `Program`s already take an `*Input` struct; a single-primitive input would need a one-field wrapper struct if offered as a tool).

## Implementation Plan

Foundational prerequisites already merged on `main`:
- Erased artifact staging and reading seam (`#912`): `SchemaNodes::validate_bytes`, `Batch::stage_erased`, `ReadBatch` erased slots, `ReactorEnv::{stage_erased, read_erased, read_all_erased}`.
- First-class content-link schema metadata and mechanical citation checking (`#917`): `Shape::Link`, `SchemaNode::Link`, `SchemaNodes::validate_links`, `Ref<K>` / `ErasedRef` link shapes, `Batch::stage_erased` citation verification.
- Persisted artifact citations (`#918`): `Vault::read_artifact_citations` and `Journal::ReadArtifactCitations` for graph introspection and future GC.

Remaining piecewise PRs:

1. **Phase 2 — `aethereal-bloomery-llm` core (`#![no_std]` + `alloc`), with the shared helpers it needs in `aethereal-data` (`from_value_at` and `json_schema_at`, walking a nested schema node as `to_json_at` does, and `SchemaNodes::same_layout_at`, matching a nested node's layout against another schema):**
   - `bloomery.llm.*` vocabulary, `LlmTurnInput` / `LlmTurnResult` (including `RateLimited`, `ContextLengthExceeded`, `Rejected`), `ThinkingConfig`, `CachePolicy`, `ToolChoice`, `SamplingConfig`, `MediaRef`, `ProviderEndpoint`, normalized `TokenUsage`, `SlotDecl`, `OutputBinding`, `ToolOffer`, session events.
   - `ToolOffer` ↔ `ProgramManifest` validator, canonical JSON Schema generator (stripping bound input fields), `encode_tool_input`, and `decode_tool_result` (extracting slot updates, stripping bound output fields, enforcing `max_tool_result_bytes`).
   - Pure `plan_waves` dataflow concurrency scheduler + exhaustive unit tests.
2. **Phase 3 — `SessionView`, `SessionReactor`, and typed authoring:**
   - The typed `SessionBuilder` / `Slot<K>` / `FieldRef` / `field!` authoring seam.
   - Pure `SessionView` fold (including cumulative/per-turn cache hit ratio tracking and pause/retry state) and `SessionReactor` over `ReactorEnv` + `ReadBatch`, each declaring its typed `Subscribes` / `Reads` / `Emits` / `Config` contract (ADR-0065).
   - End-to-end tests over `Journal` + `Driver` + `Reactors` with a deterministic `Pure` mock LLM `Program` driving real `Pure` `aethereal-bloomery-tree` tools (parallel read fan-out, write-slot wave barrier, multi-turn `UserPrompted`, recoverable tool `Fault` / bad-arg feedback, `RateLimited` pause + `SessionRetryRequested`, `max_turns_per_prompt`, cancellation, prefix stability across turns, and replay).
3. **Phase 4 — Anthropic Messages API provider `Program` (§9), with the shared seam it needs in `aethereal-data` (`base64`, moved from `aethereal-http`, which re-exports it, and `Json::of_value`, a part of a read JSON tree as a value of its own):**
   - `AnthropicMessages`, a `Sampled` `Program` implementing `LlmTurnInput -> LlmTurnResult` over `aethereal-bloomery-effects::https` + `HttpsAuth`, including `ThinkingConfig`, `ContentBlock::Thinking` / `Media` / `Opaque` round-tripping, `ToolChoice`, `CachePolicy` `cache_control` breakpoint placement (`5m` / `1h`), `429`/`529`/context-overflow outcome mapping, and normalized `TokenUsage` parsing, each unit-tested as the pure function it is.
   - End-to-end tests driving `SessionReactor` with `AnthropicMessages` over the outbound HTTPS effect's handler, `Tcp`, `Http`, and `Tls` carried over scripted wires, the key lent by a `MemorySecretStore`: a tool loop over `aethereal-bloomery-tree` tools with the key on the wire alone, reasoning echoed across a tool call, media read in one batch and sent in Base64, every cache retention's breakpoints and usage, a rate limit paused and retried, and an overflow, a bad key, and a malformed answer.
