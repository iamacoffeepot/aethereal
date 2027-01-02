//! Journal schema evolution ledger and compatibility proof (ADR-0063, ADR-0065).
//!
//! Every subscribed journal event kind in Bloomery is enrolled in `schemas/journal-kinds.json` with an append-only
//! history of its shipped layouts `(kind_id_hex, schema_base64, sample_payload_base64)`:
//! - Changing a field on any enrolled event changes its `KindId` and fails this test with the exact JSON layout record
//!   to append to `schemas/journal-kinds.json` (never removing any prior layout).
//! - Every historical layout recorded in the ledger is decoded through `<CurrentType as Migrate<Journaled>>::migrate`
//!   so forgetting `#[migrate(default)]` or breaking compatibility with a previously shipped journal layout fails CI.

#![cfg(not(target_arch = "wasm32"))]

use aethereal_bloomery_acp::{AcpTurnTelemetry, ConfiguredThoughtLevel};
use aethereal_bloomery_agent::{AgentPauseChanged, AgentStateSaved};
use aethereal_bloomery_build::{AttentionVerdictRecorded, SteeringCadenceChanged};
use aethereal_bloomery_build::{
    BaseLayer, BuildCompleted, BuildFailed, BuildGraph, BuildRequested, BuildStage, SabiToolchain, StepCompleted,
    StepFailed,
};
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_git::{
    GitRemoteConfig, GitRemoteConfigured, GitRemoteRemoved, GitSyncDirection, GitSynced, SyncedNames,
};
use aethereal_bloomery_journal::{Blob, Cause, Entry, ErasedRef, HeadMoved, Journaled, Ref, Seq, Symbol};
use aethereal_bloomery_llm::{
    AcpDriver, AcpSessionBound, AgentProfileName, ExternalSessionId, LlmTurnDispatched, LlmTurnInput, LlmTurnReceived,
    LlmTurnResult, MediaRef, Message, PauseReason, ProgramBundleUpgraded, Role, SessionAnswer, SessionCancelled,
    SessionCompacted, SessionDriver, SessionFaulted, SessionId, SessionOpened, SessionPaused, SessionQuery,
    SessionRetryRequested, SessionSlotsAdded, SessionToolsUpdated, SessionView, SlotName, StopReason, ToolCallInput,
    ToolCallSettled, ToolName, ToolWaveDispatched, TurnCompleted, TurnStopReason, UserPrompted,
};
use aethereal_bloomery_program::{Fault, FaultReason, Memoized, ProgramName, ProgramRef, Requested, Transition};
use aethereal_bloomery_proof::{
    CrateRoot, ProofClaim, ProofEvidence, ProofKey, ProofKind, ProofRecorded, ProofScope, ProofVerdict, ProverKind,
};
use aethereal_bloomery_reactor::{
    ReactorFault, ReactorFaultReason, ReactorName, ViewFault, ViewFaultReason, ViewFoldResume, ViewFoldStep, ViewName,
    ViewQueryReply, ViewRun,
};
use aethereal_bloomery_stage::{
    AttentionFrameId, AttentionSummary, AttentionVerdict, CostSummary, DomainReviewAttached, DomainReviewCard, HeadRef,
    MergeStatus, PatchCommitRef, PatchDeployPin, PatchDiffStats, PatchTreeRef, ReviewDomain, StageId, SteeringCadence,
};
use aethereal_bloomery_stage::{ProjectRosterChanged, ProjectRosterState};
use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
use aethereal_bloomery_tree::git::{GitNames, GitOid};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentConfig, AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentId, AgentModelChoice, AgentPatchClosed,
    AgentPatchLinked, AgentPinned, AgentPrompted, AgentRenamed, AgentRescoped, AgentRole, AgentRosterChanged,
    AgentRosterState, AgentScope, AgentThoughtLevel, BuildDeployed, DeskId, DeskPrewarm, DeskRequested, DeskSession,
    PatchCloseOutcome, PatchClosed, PatchMergeChecked, PatchQueued, StagePinLayer, StagePinned,
};
use aethereal_chassis_bloomery::runtime::{DeployedScreenTried, DeploysKept, TrialOutcome};
use aethereal_data::base64;
use aethereal_data::{
    ActorPath, Budget, Decode, Digest, Kind, KindId, KindName, Migrate, NamedSchema, Plain, Schema, SchemaNodes, Str,
    from_bytes, from_json, text, to_bytes, to_json,
};
use aethereal_math::Vec2;
use std::collections::BTreeMap;

const LEDGER_JSON: &str = include_str!("../schemas/journal-kinds.json");

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct SchemaLedger {
    kinds: Vec<KindRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct KindRecord {
    kind_name: Str,
    layouts: Vec<LayoutRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct LayoutRecord {
    kind_id_hex: Str,
    note: Str,
    schema_base64: Str,
    sample_payload_base64: Str,
}

/// Historical layout of `bloomery.llm.tool_call_settled` shipped before `input: ToolCallInput` was added.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_call_settled")]
struct ToolCallSettledV0 {
    session: SessionId,
    tool_use_id: Str,
    tool_name: ToolName,
    content: Str,
    attachments: Vec<MediaRef>,
    is_error: bool,
    slot_updates: BTreeMap<SlotName, ErasedRef>,
}

fn hex_of(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn encode_base64(bytes: &[u8]) -> Str {
    let mut out = String::new();
    base64::encode(bytes, &mut out);
    Str::from_owned(out)
}

fn make_layout<K: Kind + Plain>(sample: &K, note: &str) -> LayoutRecord {
    let id_bytes = to_bytes(&KindId::of::<K>()).expect("encode kind id");
    let schema_bytes = to_bytes(&SchemaNodes::of(&K::SHAPE)).expect("encode schema");
    let payload_bytes = to_bytes(sample).expect("encode sample payload");
    LayoutRecord {
        kind_id_hex: Str::from_owned(hex_of(&id_bytes)),
        note: Str::copy_str(note),
        schema_base64: encode_base64(&schema_bytes),
        sample_payload_base64: encode_base64(&payload_bytes),
    }
}

fn layout_json<T: Plain + Schema>(value: &T) -> String {
    let schema = SchemaNodes::of(&T::SHAPE);
    let encoded = to_bytes(value).expect("encode record");
    to_json(&schema, &encoded, &mut Budget::new(1 << 20)).expect("serialize record")
}

fn dummy_ref<K: Kind>() -> Ref<K> {
    ErasedRef::from_parts(K::KEY, KindId::of::<K>(), Digest::of(K::NAME.as_str().as_bytes()))
        .typed::<K>()
        .expect("typed ref")
}

fn verify_and_migrate_kind<K>(ledger: &SchemaLedger, sample: &K, extra_historical: &[LayoutRecord])
where
    K: Kind + Plain + Decode<Journaled> + Migrate<Journaled>,
{
    let name = Str::copy_str(K::NAME.as_str());
    let current = make_layout(sample, "current");

    let Some(record) = ledger.kinds.iter().find(|rec| rec.kind_name == name) else {
        let mut layouts = extra_historical.to_vec();
        layouts.push(current);
        let snippet = layout_json(&KindRecord { kind_name: name.clone(), layouts });
        panic!(
            "journal kind `{name}` is missing from crates/aethereal-chassis-bloomery/schemas/journal-kinds.json;\n\
             append this KindRecord:\n{snippet}"
        );
    };

    for historical in extra_historical {
        if !record.layouts.iter().any(|l| l.kind_id_hex == historical.kind_id_hex) {
            let snippet = layout_json(historical);
            panic!(
                "historical layout {} for `{name}` is missing from schemas/journal-kinds.json;\n\
                 append this LayoutRecord:\n{snippet}",
                historical.kind_id_hex
            );
        }
    }

    if !record.layouts.iter().any(|l| l.kind_id_hex == current.kind_id_hex) {
        let snippet = layout_json(&current);
        panic!(
            "journal kind `{name}` changed layout to KindId {} which is not recorded in schemas/journal-kinds.json;\n\
             append this LayoutRecord (keep all prior layouts so evolution stays tested):\n{snippet}",
            current.kind_id_hex
        );
    }

    // Prove EVERY historical and current layout recorded under `name` migrates cleanly into `K`.
    for layout in &record.layouts {
        let schema_bytes =
            base64::decode(layout.schema_base64.as_str()).expect("valid base64 schema in journal-kinds.json");
        let payload_bytes = base64::decode(layout.sample_payload_base64.as_str())
            .expect("valid base64 sample payload in journal-kinds.json");
        let schema = from_bytes::<SchemaNodes>(&schema_bytes, &mut Budget::new(1 << 20))
            .expect("decode SchemaNodes from journal-kinds.json");
        let named = NamedSchema::of(&schema);
        let mut budget = Budget::new(payload_bytes.len().saturating_mul(8).max(65_536));
        K::migrate(&named, &payload_bytes, &mut budget).unwrap_or_else(|error| {
            panic!(
                "journal kind `{name}` failed to migrate from recorded layout {} ({}): {error}",
                layout.kind_id_hex, layout.note
            )
        });
    }
}

fn verify_core_and_build_kinds(ledger: &SchemaLedger) {
    let prog_ref = ProgramRef { bundle: dummy_ref::<Blob>(), name: ProgramName::new("sample") };
    let erased_blob = dummy_ref::<Blob>().erase();

    verify_and_migrate_kind(ledger, &HeadMoved { symbol: Symbol::new("engine/main"), to: erased_blob }, &[]);
    verify_and_migrate_kind(ledger, &Booted { started_millis: 1 }, &[]);
    verify_and_migrate_kind(ledger, &DeploysKept, &[]);
    let tried = DeployedScreenTried { kind: KindName::new("bloomery.desk"), outcome: TrialOutcome::Begun };
    verify_and_migrate_kind(ledger, &tried, &[]);
    verify_and_migrate_kind(
        ledger,
        &ReactorFault {
            reactor: ReactorName::new("bloomery.desk"),
            entry: Seq::new(1),
            reason: ReactorFaultReason::Failed,
            detail: text!("fault"),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &ViewFault {
            view: ViewName::new("bloomery.llm.session"),
            entry: Seq::new(1),
            reason: ViewFaultReason::Failed,
            detail: text!("fault"),
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &Requested { program: prog_ref, input: erased_blob }, &[]);
    verify_and_migrate_kind(ledger, &Transition { program: prog_ref, input: erased_blob, result: erased_blob }, &[]);
    verify_and_migrate_kind(
        ledger,
        &Memoized { program: prog_ref, input: erased_blob, result: erased_blob, of: Seq::new(1) },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &Fault { program: prog_ref, input: erased_blob, reason: FaultReason::Failed, detail: text!("err") },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &BuildRequested {
            target: text!("pong"),
            tree: dummy_ref::<Tree>(),
            toolchain: dummy_ref::<SabiToolchain>(),
            base: dummy_ref::<BaseLayer>(),
            graph: dummy_ref::<BuildGraph>(),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &StepCompleted {
            build: Seq::new(1),
            stage: BuildStage::Analyse,
            crate_name: text!("pong"),
            unit_name: text!("pong"),
            module_digest: Digest::of(b"mod"),
            input_digest: Digest::of(b"in"),
            result: dummy_ref::<Blob>(),
            staged: Vec::new(),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &StepFailed {
            build: Seq::new(1),
            stage: BuildStage::Analyse,
            crate_name: text!("pong"),
            unit_name: text!("pong"),
            module_digest: Digest::of(b"mod"),
            input_digest: Digest::of(b"in"),
            detail: text!("failed"),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &BuildCompleted {
            build: Seq::new(1),
            target: text!("pong"),
            wasm: dummy_ref::<Blob>(),
            diagnostics: Str::default(),
            cached_steps: 1,
            ran_steps: 1,
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &BuildFailed {
            build: Seq::new(1),
            target: text!("pong"),
            failed_crate: text!("pong"),
            detail: text!("err"),
            diagnostics: Str::default(),
        },
        &[],
    );
}

fn verify_llm_lifecycle_kinds(ledger: &SchemaLedger, session: &SessionId, profile: &AgentProfileName) {
    verify_and_migrate_kind(
        ledger,
        &SessionOpened {
            session: session.clone(),
            driver: SessionDriver::Acp(AcpDriver {
                agent: profile.clone(),
                model: None,
                mode: None,
                external_session_id: None,
            }),
            system: Str::default(),
            tools: Vec::new(),
            slots: BTreeMap::new(),
            max_tool_result_bytes: 8192,
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &AcpSessionBound {
            session: session.clone(),
            external_session_id: ExternalSessionId::parse("ext-1").expect("external session id"),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &AcpTurnTelemetry {
            session: session.clone(),
            agent: text!("agy"),
            model: None,
            mode: None,
            thought_level: ConfiguredThoughtLevel::ProviderDefault,
            setup_millis: 10,
            prompt_millis: 20,
            first_event_millis: None,
            first_thought_millis: None,
            first_message_millis: None,
            thought_chunks: 0,
            thought_bytes: 0,
            message_chunks: 1,
            message_bytes: 42,
            permission_requests: 0,
            permission_denials: 0,
            observed_tools: Vec::new(),
            usage: None,
            context_tokens: 0,
            context_limit_tokens: 0,
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &UserPrompted { session: session.clone(), content: text!("hi"), attachments: Vec::new() },
        &[],
    );
    verify_and_migrate_kind(ledger, &SessionRetryRequested { session: session.clone() }, &[]);
    verify_and_migrate_kind(ledger, &SessionCancelled { session: session.clone(), reason: text!("stopped") }, &[]);
    verify_and_migrate_kind(
        ledger,
        &SessionCompacted { session: session.clone(), summary_messages: Vec::new(), through_seq: Seq::new(1) },
        &[],
    );
}

fn verify_llm_turn_kinds(ledger: &SchemaLedger, session: &SessionId) {
    let tool_name = ToolName::parse("read_file").expect("tool name");
    let tool_settled_v0 = make_layout(
        &ToolCallSettledV0 {
            session: session.clone(),
            tool_use_id: text!("call-1"),
            tool_name: tool_name.clone(),
            content: text!("ok"),
            attachments: Vec::new(),
            is_error: false,
            slot_updates: BTreeMap::new(),
        },
        "pre-input ToolCallSettled layout before PR #1064",
    );

    verify_and_migrate_kind(
        ledger,
        &LlmTurnDispatched { session: session.clone(), turn_index: 0, input: dummy_ref::<LlmTurnInput>() },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &LlmTurnReceived {
            session: session.clone(),
            turn_index: 0,
            result: dummy_ref::<LlmTurnResult>(),
            assistant_message: Message { role: Role::Assistant, content: Vec::new() },
            stop_reason: StopReason::EndTurn,
            usage: None,
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &SessionPaused {
            session: session.clone(),
            reason: PauseReason::RateLimited { retry_after_millis: Some(1000), detail: text!("busy") },
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &SessionFaulted { session: session.clone(), detail: text!("fault") }, &[]);
    verify_and_migrate_kind(
        ledger,
        &ToolWaveDispatched {
            session: session.clone(),
            turn_index: 0,
            wave_index: 0,
            calls: Vec::new(),
            immediate_errors: Vec::new(),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &ToolCallSettled {
            session: session.clone(),
            tool_use_id: text!("call-1"),
            tool_name,
            input: ToolCallInput::Omitted,
            content: text!("ok"),
            attachments: Vec::new(),
            is_error: false,
            slot_updates: BTreeMap::new(),
        },
        &[tool_settled_v0],
    );
    verify_and_migrate_kind(
        ledger,
        &TurnCompleted {
            session: session.clone(),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: text!("done"),
            slots: BTreeMap::new(),
        },
        &[],
    );
}

fn verify_desk_and_agent_kinds(ledger: &SchemaLedger, session: &SessionId, profile: &AgentProfileName) {
    let agent_config = AgentConfig {
        profile: profile.clone(),
        model: AgentModelChoice::ProviderDefault,
        thought_level: AgentThoughtLevel::Medium,
    };

    verify_and_migrate_kind(
        ledger,
        &DeskRequested {
            session: DeskSession::first(DeskId(text!("desk"))),
            text: text!("hello"),
            viewport: Vec2::new(1280.0, 720.0),
            strokes: Vec::new(),
            pins: Vec::new(),
            media: Vec::new(),
            pin_sources: Vec::new(),
            pin_viewers: Vec::new(),
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &DeskPrewarm { session: DeskSession::first(DeskId(text!("desk"))) }, &[]);
    verify_and_migrate_kind(ledger, &ProgramBundleUpgraded { from: dummy_ref::<Blob>(), to: dummy_ref::<Blob>() }, &[]);
    verify_and_migrate_kind(ledger, &SessionSlotsAdded { session: session.clone(), slots: BTreeMap::new() }, &[]);
    verify_and_migrate_kind(ledger, &SessionToolsUpdated { session: session.clone(), tools: Vec::new() }, &[]);
    verify_and_migrate_kind(
        ledger,
        &BuildDeployed {
            commit: dummy_ref::<Commit>(),
            tree: dummy_ref::<Tree>(),
            builds: Vec::new(),
            modules: Vec::new(),
            publish: 1,
            kinds: Vec::new(),
            promoted: false,
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &StagePinned {
            stage: aethereal_bloomery_journal::ProjectId::new(1),
            kind: KindName::new("bloomery.demo"),
            layer: StagePinLayer::Board,
            at: None,
            modules: Vec::new(),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &AgentCreated {
            agent_id: AgentId::new(1),
            session: session.clone(),
            generation: 1,
            branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(1)),
            role: AgentRole::Main,
            scope: AgentScope::General,
            title: text!("Main"),
            config: agent_config.clone(),
            initial_prompt: None,
            initial_media: Vec::new(),
            system_prompt: Str::empty(),
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &AgentRenamed { agent_id: AgentId(1), title: text!("Renamed") }, &[]);
    verify_and_migrate_kind(ledger, &AgentRescoped { agent_id: AgentId(1), scope: AgentScope::General }, &[]);
    verify_and_migrate_kind(ledger, &AgentPinned { agent_id: AgentId(1), pinned: true }, &[]);
    verify_and_migrate_kind(ledger, &AgentConfigChanged { agent_id: AgentId(1), config: agent_config.clone() }, &[]);
    verify_and_migrate_kind(ledger, &AgentRosterChanged { agent_id: AgentId(1), state: AgentRosterState::Active }, &[]);
    verify_and_migrate_kind(
        ledger,
        &AgentGenerationOpened {
            agent_id: AgentId::new(1),
            session: session.clone(),
            generation: 2,
            branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(1)),
            config: agent_config,
            reason: text!("resume"),
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &AgentPrompted { agent_id: AgentId(1), content: text!("go"), media: Vec::new(), sources: Vec::new() },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &AgentPatchLinked {
            agent_id: AgentId::new(1),
            patch_id: 1,
            title: text!("Patch"),
            branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(1)),
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &AgentPatchClosed { agent_id: AgentId(1), patch_id: 1 }, &[]);
    verify_and_migrate_kind(
        ledger,
        &AgentStateSaved {
            actor: ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:1"),
            state_envelope: vec![1, 2, 3, 4],
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &AgentPauseChanged { agent_id: AgentId(1), paused: true }, &[]);
}

#[test]
fn all_journal_event_kinds_match_ledger_and_migrate_from_every_historical_layout() {
    // Catches any unrecorded journal event layout change or missing `#[migrate(default)]` that would fault views on
    // existing journals (ADR-0063, ADR-0065).
    let ledger_schema = SchemaNodes::of(&SchemaLedger::SHAPE);
    let ledger_bytes = from_json(&ledger_schema, LEDGER_JSON, &mut Budget::new(1 << 22))
        .expect("parse crates/aethereal-chassis-bloomery/schemas/journal-kinds.json");
    let ledger = from_bytes::<SchemaLedger>(&ledger_bytes, &mut Budget::new(1 << 22)).expect("decode SchemaLedger");
    let session = SessionId::parse("desk-1").expect("session id");
    let profile = AgentProfileName::parse("default").expect("profile");

    verify_core_and_build_kinds(&ledger);
    verify_llm_lifecycle_kinds(&ledger, &session, &profile);
    verify_llm_turn_kinds(&ledger, &session);
    verify_desk_and_agent_kinds(&ledger, &session, &profile);
    verify_git_and_project_roster_kinds(&ledger);
    verify_proof_kinds(&ledger);
}

#[test]
fn session_view_folds_historical_pre_input_tool_call_settled_without_faulting() {
    // Catches `SessionView` faulting on historical pre-PR-#1064 `ToolCallSettled` entries lacking `input`.
    let session = SessionId::parse("desk-legacy").expect("session id");
    let opened = SessionOpened {
        session: session.clone(),
        driver: SessionDriver::Acp(AcpDriver {
            agent: AgentProfileName::parse("default").expect("profile"),
            model: None,
            mode: None,
            external_session_id: None,
        }),
        system: Str::default(),
        tools: Vec::new(),
        slots: BTreeMap::new(),
        max_tool_result_bytes: 8192,
    };
    let legacy_settled = ToolCallSettledV0 {
        session: session.clone(),
        tool_use_id: text!("call-legacy"),
        tool_name: ToolName::parse("read_file").expect("tool name"),
        content: text!("hello from v0"),
        attachments: Vec::new(),
        is_error: false,
        slot_updates: BTreeMap::new(),
    };

    let prompted = UserPrompted { session: session.clone(), content: text!("check file"), attachments: Vec::new() };
    let e1 = Entry {
        seq: Seq::new(1),
        kind_key: SessionOpened::KEY,
        kind_id: KindId::of::<SessionOpened>(),
        cause: Cause::Seed,
        recorded_at_millis: 0,
        payload: to_bytes(&opened).expect("encode opened"),
        citations: Vec::new(),
    };
    let e2 = Entry {
        seq: Seq::new(2),
        kind_key: UserPrompted::KEY,
        kind_id: KindId::of::<UserPrompted>(),
        cause: Cause::Seed,
        recorded_at_millis: 0,
        payload: to_bytes(&prompted).expect("encode prompted"),
        citations: Vec::new(),
    };
    let e3 = Entry {
        seq: Seq::new(3),
        kind_key: ToolCallSettledV0::KEY,
        kind_id: KindId::of::<ToolCallSettledV0>(),
        cause: Cause::Seed,
        recorded_at_millis: 0,
        payload: to_bytes(&legacy_settled).expect("encode v0 settled"),
        citations: Vec::new(),
    };

    let mut run = ViewRun::new::<SessionView>();
    assert_eq!(run.fold_batch(vec![e1, e2, e3]), ViewFoldStep::ReadSchema(KindId::of::<ToolCallSettledV0>()));
    assert_eq!(
        run.resume(ViewFoldResume::Schema(Some(SchemaNodes::of(&ToolCallSettledV0::SHAPE)))),
        ViewFoldStep::Done
    );

    let reply = run.query(&to_bytes(&SessionQuery::BySession(session)).expect("encode query"));
    let ViewQueryReply::Answer { payload, .. } = reply else {
        panic!("SessionView must answer cleanly after evolving ToolCallSettledV0: {reply:?}");
    };
    let answer = from_bytes::<SessionAnswer>(&payload, &mut Budget::new(1 << 20)).expect("decode SessionAnswer");
    let SessionAnswer::Session(state) = answer else {
        panic!("expected SessionAnswer::Session");
    };
    assert!(
        !state.messages().is_empty(),
        "migrated historical ToolCallSettledV0 must fold into SessionView transcript"
    );
}

fn verify_git_and_project_roster_kinds(ledger: &SchemaLedger) {
    verify_and_migrate_kind(
        ledger,
        &GitRemoteConfigured {
            config: GitRemoteConfig {
                head: Symbol::new("project/ichor"),
                url: text!("https://github.com/owner/ichor.git"),
                remote_branch: text!("refs/heads/main"),
                secret_name: Some(text!("git/github")),
                author_name: text!("Ada Lovelace"),
                author_email: text!("ada@example.com"),
                link_policy: GitLinkPolicy::Refuse,
            },
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &ProjectRosterChanged {
            project: aethereal_bloomery_journal::ProjectId::new(1),
            state: ProjectRosterState::Archived,
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &PatchQueued {
            patch_id: 1,
            stage: StageId::Void,
            title: text!("Sample patch"),
            summary: text!("Summary"),
            branch: HeadRef::Branch(text!("feat/sample")),
            crate_dir: text!("crates/demo"),
            commit: dummy_ref::<Commit>(),
            base_commit: PatchCommitRef::Absent,
            base_tree: PatchTreeRef::Absent,
            tree: dummy_ref::<Tree>(),
            build: Seq::new(1),
            pin: PatchDeployPin::Absent,
            files_touched: text!("src/sample.rs"),
            diff_stats: PatchDiffStats::default(),
            diff_lines: Vec::new(),
            merge_status: MergeStatus::Clean,
            cost: CostSummary::default(),
            attention: AttentionSummary::default(),
            attention_report_json: Str::empty(),
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &PatchClosed { patch_id: 1, outcome: PatchCloseOutcome::Merged }, &[]);
    verify_and_migrate_kind(
        ledger,
        &PatchMergeChecked { patch_id: 1, main_commit: dummy_ref::<Commit>(), status: MergeStatus::Clean },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &DomainReviewAttached {
            patch_id: Some(1),
            branch: Str::from_static("feat/sample"),
            commit: Some(dummy_ref::<Commit>().digest()),
            card: DomainReviewCard {
                domain: ReviewDomain::default(),
                title: text!("UI check"),
                summary: text!("Clean"),
                comparisons: Vec::new(),
                metrics: Vec::new(),
                critiques: Vec::new(),
                audio_ab: None,
            },
        },
        &[],
    );
    verify_and_migrate_kind(
        ledger,
        &AttentionVerdictRecorded {
            patch_id: 1,
            frame_id: AttentionFrameId::from_external("frame-1"),
            fingerprint: text!("fp-1"),
            verdict: AttentionVerdict::RealCatch,
            verdict_jsonl: Str::from_static("{}"),
        },
        &[],
    );
    verify_and_migrate_kind(ledger, &SteeringCadenceChanged { cadence: SteeringCadence::PerCompile }, &[]);
    verify_and_migrate_kind(ledger, &GitRemoteRemoved { head: Symbol::new("project/ichor") }, &[]);
    verify_and_migrate_kind(
        ledger,
        &GitSynced {
            direction: GitSyncDirection::Push,
            head: Symbol::new("project/ichor"),
            remote_oid: GitOid::ZERO,
            bloomery_commit: dummy_ref::<Commit>(),
            updated: true,
            names: SyncedNames::New(dummy_ref::<GitNames>()),
        },
        &[],
    );
}

fn verify_proof_kinds(ledger: &SchemaLedger) {
    let sample = ProofRecorded {
        tree: dummy_ref::<Tree>(),
        claims: vec![ProofClaim {
            key: ProofKey {
                scope: ProofScope::Crate(CrateRoot::RepoRoot),
                kind: ProofKind::Test,
                prover: ProverKind::BloomeryWasm,
            },
            verdict: ProofVerdict::Passed,
            duration_millis: 10,
        }],
        evidence: ProofEvidence::None,
    };
    verify_and_migrate_kind(ledger, &sample, &[]);
}
