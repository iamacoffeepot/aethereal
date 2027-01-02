//! Live static program tool refresh for one [`AcpSession`] worker.
//!
//! Applies `SessionToolsUpdated` to an active worker without restarting its session or clobbering in-flight turns:
//! re-describes referenced bundles through `Driver` (guarded by a monotonic generation counter), diffs old vs new
//! [`ToolSheet`]s against `Mcp` (`WithdrawScoped` removed or changed static tools, `OfferScoped` added or changed
//! static tools), and recycles any idle ACP connection (or marks [`LinkRecycle::PendingOnIdle`] during an active turn)
//! so the subprocess reconnects with a fresh `tools/list`.

use super::link::{DECLARATION_BUDGET_BYTES, static_tool_sheets};
use super::{AcpSession, Describing, Link, Offering, Toolbox, Turning};
use crate::mail::{ApplySessionSlots, ApplySessionTools};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_llm::codec::{tool_declarations, validate_offer};
use aethereal_bloomery_program::{
    BundleDescribed, BundleManifest, DescribeBundle, Driver, ProgramManifest, ProgramRef, unpack,
};
use aethereal_data::{Budget, Plain, Str, text};
use aethereal_mcp::Mcp;
use aethereal_tools::{OfferScoped, Offered, ToolSheet, Tooling, WithdrawScoped};
use core::mem;
use std::collections::{BTreeMap, BTreeSet};

/// Synchronization state machine for refreshing static program tools on `Mcp` after `SessionToolsUpdated`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.static_tools_sync")]
pub enum StaticToolsSync {
    #[default]
    Idle,
    /// A static tool list update arrived while initial `OfferScoped` was in flight and must sync once it settles.
    Dirty,
    /// Describing tool bundles from `Driver` for the updated static tool list (`generation` drops stale replies).
    Describing { generation: u64, programs: BTreeMap<ProgramRef, ProgramManifest>, left: u32 },
    /// Offering added or updated static tool sheets to `Mcp` with no newer updates queued.
    Offering { sheets: Vec<ToolSheet> },
    /// Offering added or updated static tool sheets to `Mcp`, and another update arrived while in flight.
    OfferingDirty { sheets: Vec<ToolSheet> },
}

/// Whether the live ACP connection must be closed as soon as the active turn finishes so the next turn reconnects with
/// an updated MCP `tools/list`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.link_recycle")]
pub enum LinkRecycle {
    #[default]
    Current,
    /// A toolset change occurred during an active turn; recycle the link once the turn becomes idle.
    PendingOnIdle,
}

impl AcpSession {
    /// Merges newly declared slots into this worker without clobbering any slot already present.
    pub fn apply_session_slots(&mut self, apply: ApplySessionSlots) {
        if self.turning == Turning::Ending {
            return;
        }
        for (name, decl) in apply.slots {
            if !self.slots.contains_key(&name) {
                self.opened.slots.entry(name.clone()).or_insert(decl);
                self.slots.insert(name, decl);
            }
        }
    }

    /// Replaces this worker's static offered tool list, updating `Toolbox`, `Mcp`, permission allowlist, and link
    /// freshness without disrupting an active turn.
    pub fn apply_session_tools(&mut self, apply: ApplySessionTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.turning == Turning::Ending || self.opened.tools == apply.tools {
            return Ok(());
        }
        self.opened.tools = apply.tools;

        match &self.toolbox {
            Toolbox::Unread => Ok(()),
            Toolbox::Reading { .. } => {
                self.toolbox = Toolbox::Unread;
                self.read_tools(turn)
            }
            Toolbox::Ready { .. } => {
                if !self.tools_offered && matches!(self.link, Link::Offering { .. }) {
                    self.static_tools_sync = StaticToolsSync::Dirty;
                    return Ok(());
                }
                self.sync_static_tools_to_mcp(turn)
            }
        }
    }

    /// Re-describes bundles referenced by `self.opened.tools` and prepares a diffed `Mcp` static-tool sync.
    pub fn sync_static_tools_to_mcp(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &mut self.static_tools_sync {
            StaticToolsSync::Offering { sheets } => {
                let sheets = mem::take(sheets);
                self.static_tools_sync = StaticToolsSync::OfferingDirty { sheets };
                return Ok(());
            }
            StaticToolsSync::OfferingDirty { .. } => return Ok(()),
            StaticToolsSync::Idle | StaticToolsSync::Dirty | StaticToolsSync::Describing { .. } => {}
        }

        let bundles: BTreeSet<Ref<Blob>> = self.opened.tools.iter().map(|offer| offer.program.bundle).collect();
        self.describe_generation = self.describe_generation.wrapping_add(1);
        let generation = self.describe_generation;
        for bundle in &bundles {
            turn.to(path::<Driver>(()))
                .ask(&DescribeBundle { bundle: *bundle }, &Describing { bundle: *bundle, generation })?;
        }
        let left = u32::try_from(bundles.len()).unwrap_or(u32::MAX);
        self.static_tools_sync = StaticToolsSync::Describing { generation, programs: BTreeMap::new(), left };

        self.finish_static_tools_describe(turn)
    }

    /// Incorporates one `Driver::DescribeBundle` answer belonging to an in-flight live static-tool refresh.
    pub fn take_static_sync_manifest(
        &mut self,
        bundle: Ref<Blob>,
        generation: u64,
        answered: Answered<BundleDescribed>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let StaticToolsSync::Describing { generation: active, programs, left } = &mut self.static_tools_sync else {
            return Ok(());
        };
        if *active != generation {
            return Ok(());
        }
        let manifest = match answered {
            Answered::Yes(BundleDescribed::Found { manifest }) => unpack::<BundleManifest>(turn.read(&manifest))
                .map_err(|error| text!("tool bundle {:?} declares no programs: {error}", bundle.digest())),
            Answered::Yes(BundleDescribed::Invalid { detail }) => {
                Err(text!("tool bundle {:?} is not a bundle of programs: {detail}", bundle.digest()))
            }
            Answered::Yes(_) => Err(text!("the journal keeps no tool bundle {:?}", bundle.digest())),
            Answered::No(unanswered) => Err(text!("the driver did not describe a tool bundle: {unanswered:?}")),
        };
        let manifest = match manifest {
            Ok(manifest) => manifest,
            Err(detail) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "failed to refresh static tool manifests for session {}: {detail}",
                        self.opened.session
                    ),
                );
                self.static_tools_sync = StaticToolsSync::Idle;
                return self.resume_after_static_sync(turn);
            }
        };
        for offer in self.opened.tools.iter().filter(|offer| offer.program.bundle == bundle) {
            if let Some(program) = manifest.program(&offer.program.name) {
                programs.insert(offer.program, program.clone());
            }
        }
        *left = left.saturating_sub(1);

        self.finish_static_tools_describe(turn)
    }

    /// Validates refreshed offers once all bundles are described, updates `self.toolbox`, and diffs static sheets
    /// against `Mcp`.
    fn finish_static_tools_describe(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !matches!(self.static_tools_sync, StaticToolsSync::Describing { left: 0, .. }) {
            return Ok(());
        }
        let prev = mem::replace(&mut self.static_tools_sync, StaticToolsSync::Idle);
        let StaticToolsSync::Describing { programs: manifests, .. } = prev else {
            return Ok(());
        };

        let checked = self.opened.tools.iter().try_for_each(|offer| {
            let tool = &offer.tool_name;
            let manifest = manifests
                .get(&offer.program)
                .ok_or_else(|| text!("tool {tool}: its bundle declares no program {}", offer.program.name))?;
            validate_offer(offer, manifest, &self.slots).map_err(|error| text!("tool {tool}: {error}"))
        });
        let declared = checked.and_then(|()| {
            tool_declarations(&self.opened.tools, &manifests, &mut Budget::new(DECLARATION_BUDGET_BYTES))
                .map_err(|error| text!("{error}"))
        });
        let declarations = match declared {
            Ok(declarations) => declarations,
            Err(detail) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "failed to validate refreshed static tools for session {}: {detail}",
                        self.opened.session
                    ),
                );
                return self.resume_after_static_sync(turn);
            }
        };

        let desired_sheets = static_tool_sheets(&self.opened.tools, &manifests, &declarations);
        self.toolbox = Toolbox::Ready { manifests, declarations };

        if !self.tools_offered {
            if matches!(self.link, Link::Offering { .. }) {
                self.static_tools_sync = StaticToolsSync::Dirty;
                return Ok(());
            }
            self.recycle_idle_link_for_tool_change(turn)?;
            return self.resume_after_static_sync(turn);
        }

        let desired_by_name: BTreeMap<Str, ToolSheet> =
            desired_sheets.iter().map(|sheet| (sheet.name.clone(), sheet.clone())).collect();

        // Resync stage or local-agent tools first if any currently offered dynamic tool now collides with a newly
        // added static tool, so its synchronous `WithdrawScoped` lands before our `OfferScoped`.
        if self.offered_stage_tools.iter().any(|name| desired_by_name.contains_key(name)) {
            self.sync_stage_tools_to_mcp(turn)?;
        }
        if self.offered_local_agent_tools.iter().any(|name| desired_by_name.contains_key(name)) {
            self.sync_local_agent_tools_to_mcp(turn)?;
        }

        let worker = turn.me().protocol::<Tooling>();
        let to_withdraw: Vec<Str> = self
            .offered_static_sheets
            .iter()
            .filter(|(name, old_sheet)| desired_by_name.get(*name) != Some(*old_sheet))
            .map(|(name, _)| name.clone())
            .collect();
        let withdrew = !to_withdraw.is_empty();
        for name in to_withdraw {
            turn.to(path::<Mcp>(())).send(&WithdrawScoped { scope: self.scope, tool: name.clone(), worker })?;
            self.offered_static_sheets.remove(&name);
        }

        let to_offer: Vec<ToolSheet> = desired_sheets
            .into_iter()
            .filter(|sheet| self.offered_static_sheets.get(&sheet.name) != Some(sheet))
            .collect();

        if to_offer.is_empty() {
            if matches!(self.link, Link::SyncingInitialTools { .. }) {
                return self.maybe_open_after_initial_sync(turn);
            }
            if withdrew {
                self.recycle_idle_link_for_tool_change(turn)?;
            }
            return self.advance(turn);
        }

        self.static_tools_sync = StaticToolsSync::Offering { sheets: to_offer.clone() };
        let offer = OfferScoped { scope: self.scope, tools: to_offer, worker };
        turn.to(path::<Mcp>(())).ask(&offer, &Offering::StaticSync)?;
        Ok(())
    }

    /// Completes an in-flight static tool `OfferScoped` with `Mcp` and reruns once if another update arrived in flight.
    pub fn take_static_sync_offered(
        &mut self,
        answered: &Answered<Offered>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (sheets, rerun) = match mem::replace(&mut self.static_tools_sync, StaticToolsSync::Idle) {
            StaticToolsSync::Offering { sheets } => (sheets, false),
            StaticToolsSync::OfferingDirty { sheets } => (sheets, true),
            StaticToolsSync::Idle | StaticToolsSync::Dirty | StaticToolsSync::Describing { .. } => (Vec::new(), false),
        };

        match answered {
            Answered::Yes(Offered::Yes) => {
                for sheet in sheets {
                    self.offered_static_sheets.insert(sheet.name.clone(), sheet);
                }
            }
            Answered::Yes(refused) => {
                turn.log(
                    Level::Warn,
                    format_args!("Mcp refused refreshed static tools for session {}: {refused:?}", self.opened.session),
                );
            }
            Answered::No(unanswered) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Mcp did not answer refreshed static tools for session {}: {unanswered:?}",
                        self.opened.session
                    ),
                );
            }
        }

        if rerun {
            return self.sync_static_tools_to_mcp(turn);
        }
        if matches!(self.link, Link::SyncingInitialTools { .. }) {
            return self.maybe_open_after_initial_sync(turn);
        }
        if matches!(answered, Answered::Yes(Offered::Yes)) {
            self.recycle_idle_link_for_tool_change(turn)?;
        }

        self.advance(turn)
    }

    fn resume_after_static_sync(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.link, Link::SyncingInitialTools { .. }) {
            return self.maybe_open_after_initial_sync(turn);
        }
        self.advance(turn)
    }
}
