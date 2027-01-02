//! Programmable `#[agent]` actor contract, colony mail vocabulary, [`HumanInbox`], typed [`Patch`], and the
//! `bloomery.agents` WebAssembly custom section (Bloomery ADR-0005, ADR-0006).
//!
//! Mirroring `aethereal-bloomery-stage` (Bloomery ADR-0003), every programmable Bloomery agent is a standard
//! Aethereal actor taking `&mut Turn<'_, Self>` rather than a custom wrapper context:
//! - Stack `#[agent(label = "...", prompt = "...", on = [...])]` directly above `#[actor(...)]` (and optionally
//!   `#[tools]` from `aethereal-tools` on the same `impl` block). `#[agent]` automatically injects `replaceable`,
//!   `spawns(AgentActor)`, and `with(aethereal_bloomery_agent::agent)`.
//! - Address peer agents and the first-class live `HumanActor` uniformly through typed
//!   [`ActorPath`](aethereal_data::ActorPath) values (with concise colony-relative rendering via [`format_relative_path`]
//!   and [`parse_relative_path`] strictly at prompt/wire boundaries) alongside secondary [`AgentId`] metadata.
//! - Compile guest bundles with `--cfg aethereal_guest` to emit both `aethereal.declared` and `bloomery.agents`
//!   automatically via [`agents!`], verified on the host with [`read_agent_manifest`].

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(any(test, feature = "actor"))]
extern crate std;

mod vocab;

#[cfg(feature = "actor")]
pub mod agent;
#[cfg(feature = "mail")]
mod colony;
#[cfg(feature = "mail")]
mod inbox;
#[cfg(feature = "mail")]
mod mail;
#[cfg(feature = "actor")]
pub mod manifest;
#[cfg(feature = "mail")]
mod proposal;

pub use aethereal_bloomery_journal::{AgentId, AgentSessionId, HeadRef, ProjectId, StageId};
pub use vocab::{
    ACTIVE_AGENTS, AGENT_SECTION_NAME, AgentBundleManifest, AgentKeyed, AgentManifest, AgentManifestError,
    AgentPauseChanged, AgentSet, AgentStateSaved, CodeSource, DEFAULT_AGENT_KIND_NAME, HUMAN_ACTOR_KIND_NAME,
    MAX_AGENT_CRATE_NAME_BYTES, MAX_AGENT_LABEL_BYTES, MAX_AGENT_PROMPT_BYTES, MAX_AGENT_SOURCE_FILE_BYTES,
    RelativePathError, STARTER_AGENT_NAMESPACE, colony_agent_path, colony_human_path, colony_supervisor,
    format_relative_path, is_human_actor_path, logical_actor_path, parse_relative_path, read_agent_bundle_manifest,
    strip_generation_segment,
};

#[cfg(feature = "actor")]
pub use aethereal_bloomery_derive::agent;
#[cfg(feature = "actor")]
pub use aethereal_tools::{ToolSheet, ToolSpec, Tooling, tools};
#[cfg(feature = "actor")]
pub use agent::{
    Agent, AgentActor, AgentBus, AgentBusConfig, AgentBusEvent, AgentGuest, AgentToolsSnapshot, BroadcastEvent,
    CompactSelf, DefaultAgent, DefaultAgentConfig, DeliverControl, DeliverEvent, DeliverIdentity, DeliverMail,
    DeliverPatchVerified, DeliverStateRestore, DeliverTimer, DeliverTurnDone, HibernateSelf, InterruptSelf,
    MAX_AGENT_STATE_BYTES, MAX_AGENT_TOOLS_PER_AGENT, OfferAgentTools, PromptSelf, RESERVED_AGENT_TOOL_NAMES,
    ReadAgentTools, RegisterAgent, ReportStatus, SaveAgentState, ScheduleSelf, SendMail, SetCodeSource, SpawnChild,
    SubscribeColonyBridge, ToolsEndpoint, VerifyPatchProposal, WithdrawAgentTools, resolve_logical_path,
};
#[cfg(feature = "mail")]
pub use colony::{
    Colony, ColonyAction, ColonyAgent, ColonyArchetypeChoice, ColonyArchiveCountdown, ColonyArchivePolicy,
    ColonyCodeOverride, ColonyCompactThreshold, ColonyConfig, ColonyDeployedAgent, ColonyHearing, ColonyIdleHibernate,
    ColonyKnownGoodWasm, ColonyParent, ColonyPatchSummary, ColonyRuntimeHearing, ColonySelectedAgent, ColonySnapshot,
    ColonyTool, ColonyToolResult, EmitColonyToolResult, ReadColonySnapshot, SubscribeColony, SubscribeColonyRuntime,
    SyncColonySnapshot, UnsubscribeColony,
};
#[cfg(feature = "mail")]
pub use inbox::{
    AutoTriagePolicy, HumanInbox, InboxEntry, InboxEntryId, InboxEntryKind, Patch, PatchId, PatchPreviewWasm,
    PatchReviewCard,
};
#[cfg(feature = "mail")]
pub use mail::{
    AgentControl, AgentEvent, AgentIdentity, AgentLifetime, AgentMail, AgentStateRestore, AgentStatus, AgentTimer,
    CompactionPolicy, DEFAULT_COMPACT_AFTER_TOKENS, DEFAULT_IDLE_HIBERNATE_SECONDS, DataLink, DataLinkPatch,
    InitialPrompt, MailAttachment, MailPayload, PromptRequest, SessionScope, SpawnAgentSpec, SupervisionScope,
    TimerToken, TurnDone, TurnOutcome,
};
#[cfg(feature = "actor")]
pub use manifest::{
    declared_is_replaceable, declared_offers_tooling, declared_spawns_agent_actor, read_agent_manifest,
};
#[cfg(feature = "mail")]
pub use proposal::{
    AttentionDischarge, MergeStatus, PatchProposal, PatchTestSummary, PatchVerificationOutcome, PatchVerified,
    ProposalBase, ProposalBuildRef, ProposalCrateTarget, ProposalTree,
};

/// Items named by [`agents!`], `#[agent]`, `agent::handles!`, and `agent::depends!` so agent crates need not import
/// them explicitly.
#[cfg(feature = "actor")]
#[doc(hidden)]
pub mod __private {
    pub use crate::manifest::section;
    pub use aethereal_actor::{Anyone, Carries, Conforms, Fault, Handles, ProtocolPath, Takes, Turn, guest};
    pub use aethereal_data::{Kind, KindKey};
}

/// An agent's `Handles`: [`AgentMail`], [`AgentEvent`], [`TurnDone`], [`AgentTimer`], [`AgentControl`], and
/// [`AgentIdentity`], followed by each of `$own`.
///
/// Re-exported as `aethereal_bloomery_agent::agent::handles!` for `#[actor(..., with(aethereal_bloomery_agent::agent))]`.
#[cfg(feature = "actor")]
#[doc(hidden)]
#[macro_export]
macro_rules! agent_handles {
    ($($own:ty),* $(,)?) => {
        (
            $crate::AgentMail,
            $crate::AgentEvent,
            $crate::TurnDone,
            $crate::AgentTimer,
            $crate::AgentControl,
            $crate::AgentIdentity,
            $crate::PatchVerified,
            $crate::AgentStateRestore,
            $($own,)*
        )
    };
}

/// An agent's `Depends`: narrowed [`AgentBus`]: [`AgentGuest`], followed by each of `$own`.
///
/// Re-exported as `aethereal_bloomery_agent::agent::depends!` for `#[actor(..., with(aethereal_bloomery_agent::agent))]`.
#[cfg(feature = "actor")]
#[doc(hidden)]
#[macro_export]
macro_rules! agent_depends {
    ($($own:ty),* $(,)?) => {
        ($crate::__private::ProtocolPath<$crate::AgentBus, $crate::AgentGuest>, $($own,)*)
    };
}

/// Implements [`AgentMail`], [`AgentEvent`], [`TurnDone`], [`AgentTimer`], [`AgentControl`], and [`AgentIdentity`]
/// actor handlers for each listed [`Agent`] type without emitting `guest!` or `bloomery.agents` (used internally by
/// [`agents!`] and library stubs).
#[cfg(feature = "actor")]
#[doc(hidden)]
#[macro_export]
macro_rules! impl_agent_handlers {
    ($($agent:ty),+ $(,)?) => {
        $(
            impl $crate::__private::Takes<$crate::AgentMail> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::AgentMail> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::AgentMail> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    mail: $crate::AgentMail,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_mail(self, mail, turn)
                }
            }

            impl $crate::__private::Takes<$crate::AgentEvent> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::AgentEvent> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::AgentEvent> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    event: $crate::AgentEvent,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_event(self, event, turn)
                }
            }

            impl $crate::__private::Takes<$crate::TurnDone> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::TurnDone> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::TurnDone> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    done: $crate::TurnDone,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_turn_done(self, done, turn)
                }
            }

            impl $crate::__private::Takes<$crate::AgentTimer> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::AgentTimer> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::AgentTimer> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    timer: $crate::AgentTimer,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_timer(self, timer, turn)
                }
            }

            impl $crate::__private::Takes<$crate::AgentControl> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::AgentControl> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::AgentControl> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    control: $crate::AgentControl,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_control(self, control, turn)
                }
            }

            impl $crate::__private::Takes<$crate::AgentIdentity> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::AgentIdentity> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::AgentIdentity> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    identity: $crate::AgentIdentity,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_identity(self, identity, turn)
                }
            }

            impl $crate::__private::Takes<$crate::PatchVerified> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::PatchVerified> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::PatchVerified> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    verified: $crate::PatchVerified,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_patch_verified(self, verified, turn)
                }
            }

            impl $crate::__private::Takes<$crate::AgentStateRestore> for $agent {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::AgentStateRestore> for $agent {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::AgentStateRestore> for $agent {
                type Returns = ();

                fn handle(
                    &mut self,
                    restore: $crate::AgentStateRestore,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::agent::__handle_restore_state(self, restore, turn)
                }
            }
        )+
    };
}

/// Implements [`AgentActor`] handlers for every listed [`Agent`], checks manifest invariants at compile time, and
/// under `#[cfg(aethereal_guest)]` subsumes `aethereal_actor::guest!(...)` and emits the `bloomery.agents`
/// WebAssembly custom section containing ONLY the listed agents (excluding internal `helpers`).
///
/// Single-agent crates normally invoke this automatically through `#[agent(...)]`; multi-agent crates pass
/// `bundle = false` on each `#[agent(...)]` block and call `agents!(AgentA, AgentB; helpers: HelperA)` once at crate
/// root.
#[cfg(feature = "actor")]
#[macro_export]
macro_rules! agents {
    ($($agent:ty),+ $(; helpers: $($helper:ty),+)? $(,)?) => {
        $crate::impl_agent_handlers!($($agent),+);

        const _: () = {
            const AGENTS: &[&$crate::__private::section::DeclaredAgent] = &[
                $(&$crate::__private::section::DeclaredAgent::of::<$agent>()),+
            ];
            assert!(
                $crate::__private::section::distinct(AGENTS),
                "an agent module's agents must have distinct actor kinds"
            );
            assert!(
                $crate::__private::section::valid(AGENTS),
                "an agent module's agents must declare non-empty labels, bounded prompts and source paths, and                  distinct subscriptions"
            );
        };

        #[cfg(aethereal_guest)]
        $crate::__private::guest!($($agent),+ $(, $($helper),+)?);

        #[cfg(all(aethereal_guest, target_family = "wasm"))]
        const _: () = {
            const AGENTS: &[&$crate::__private::section::DeclaredAgent] = &[
                $(&$crate::__private::section::DeclaredAgent::of::<$agent>()),+
            ];
            const LEN: usize = $crate::__private::section::len(AGENTS);
            #[unsafe(link_section = "bloomery.agents")]
            #[used]
            static SECTION: [u8; LEN] = $crate::__private::section::bytes::<LEN>(AGENTS);
        };
    };
}
