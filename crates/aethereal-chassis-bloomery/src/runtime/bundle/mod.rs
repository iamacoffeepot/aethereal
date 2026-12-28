//! Runtime `.bloom` project sharing: [`BundleTools`] (`inspect_bloom`, `import_bloom`, `export_bloom`) and the
//! `bloomery` CLI subcommands (`pack`, `inspect`, `unpack`, `open`).

pub mod cli;
mod jobs;
#[cfg(test)]
mod tests;

pub use aethereal_bloomery_bundle::{ExportBloom, ExportBloomOutcome, ImportBloom, ImportBloomOutcome, InspectBloom};

use crate::StageBus;
use aethereal_actor::{ActorRef, Answered, Anywhere, Bytes, Fault, Held, Level, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_bundle::{BloomInspection, BloomLayer};
use aethereal_bloomery_journal::{
    Append, Appended, HeadRef, Journal, ProjectId, Seq, Stage as StageArtifact, StagePayload, Staged,
};
use aethereal_bloomery_stage::{AllocateProjectId, BindStageActor, BoardStage, StageBusCommand};
use aethereal_data::{
    Bound, Boundary, Budget, Decode, DecodeError, Encode, EncodeError, Field, KeyName, Kind, KindName, Plain, Reader,
    Schema, Shape, Str, Writer, from_bytes, text, to_bytes,
};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use aethereal_ui::DefaultPins;
use aethereal_ui::{BoardReply, CorkBoard, PinLayer, PinName, PinScreen};
use core::marker::PhantomData;
use jobs::{
    BundleExporter, BundleExporterConfig, BundleInspector, BundleInspectorConfig, BundleLoader, BundleLoaderConfig,
    ExportedFile, InspectFile, InspectedFile, LoadFile, LoadedFile,
};
use std::collections::BTreeMap;

/// Maximum input bytes decoded for a bundle tool call.
const INPUT_BYTES: usize = 16 * 1024;

/// Configuration for [`BundleTools`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.tools_config")]
pub struct BundleToolsConfig;

/// Context kept while waiting for `BundleInspector`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.inspecting")]
pub struct Inspecting {
    call: u64,
}

/// Context kept while waiting for `StageBus::AllocateProjectId`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.allocating_stage")]
pub struct AllocatingStage {
    call: u64,
    path: Str,
}

/// Context kept while waiting for `BundleLoader`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.loading")]
pub struct Loading {
    call: u64,
}

/// Context kept while waiting for `BundleExporter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.exporting")]
pub struct Exporting {
    call: u64,
}

/// Context kept while waiting for `Library::PublishBytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.publishing")]
pub struct Publishing {
    call: u64,
}

/// Context kept while waiting for `CorkBoard::PinScreen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.pinning")]
pub struct Pinning {
    call: u64,
}

/// Context kept while staging one imported source blob into `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.staging_blob")]
pub struct StagingBlob {
    call: u64,
}

/// Context kept while appending the imported source branch batch to `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.appending")]
pub struct Appending {
    call: u64,
}

/// Active state of one in-flight `import_bloom` call.
#[derive(Bound)]
struct PendingImport {
    held: Held<Called>,
    stage: ProjectId,
    activate: bool,
    inspection: Option<BloomInspection>,
    branch: Option<HeadRef>,
    blobs: Vec<Bytes>,
    batch: Option<Bytes>,
    pinned: bool,
    source_imported: bool,
    expect_head: Seq,
}

/// First project identifier reserved for `.bloom` bundle imports so imported projects never collide with built-in
/// demo stages.
const FIRST_IMPORTED_PROJECT_ID: u32 = 100;

/// Toolbox worker serving `inspect_bloom`, `import_bloom`, and `export_bloom`.
pub struct BundleTools<D = ()> {
    inspect_calls: BTreeMap<u64, Held<Called>>,
    export_calls: BTreeMap<u64, Held<Called>>,
    imports: BTreeMap<u64, PendingImport>,
    next: u64,
    next_stage: ProjectId,
    board: PhantomData<fn() -> D>,
}

impl<D> Schema for BundleTools<D> {
    const SHAPE: Shape = Shape::Struct {
        name: "BundleTools",
        fields: &[
            Field { name: "inspect_calls", shape: BTreeMap::<u64, Held<Called>>::SHAPE },
            Field { name: "export_calls", shape: BTreeMap::<u64, Held<Called>>::SHAPE },
            Field { name: "imports", shape: BTreeMap::<u64, PendingImport>::SHAPE },
            Field { name: "next", shape: u64::SHAPE },
            Field { name: "next_stage", shape: ProjectId::SHAPE },
        ],
    };
}

impl<D> Kind for BundleTools<D> {
    const NAME: KindName = KindName::new("bloomery.bundle.tools");
}

impl<D, B: Boundary> Encode<B> for BundleTools<D>
where
    BTreeMap<u64, Held<Called>>: Encode<B>,
    BTreeMap<u64, PendingImport>: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.inspect_calls.encode(out)?;
        self.export_calls.encode(out)?;
        self.imports.encode(out)?;
        self.next.encode(out)?;
        self.next_stage.encode(out)
    }
}

impl<D, B: Boundary> Decode<B> for BundleTools<D>
where
    BTreeMap<u64, Held<Called>>: Decode<B>,
    BTreeMap<u64, PendingImport>: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self {
            inspect_calls: BTreeMap::<u64, Held<Called>>::decode(input)?,
            export_calls: BTreeMap::<u64, Held<Called>>::decode(input)?,
            imports: BTreeMap::<u64, PendingImport>::decode(input)?,
            next: u64::decode(input)?,
            next_stage: ProjectId::decode(input)?,
            board: PhantomData,
        })
    }
}

#[actor(
    parent = Anywhere,
    depends(Library, CorkBoard<D>, Journal, StageBus),
    spawns(BundleInspector, BundleLoader, BundleExporter)
)]
impl<D: DefaultPins> BundleTools<D> {
    fn begin(_: BundleToolsConfig) -> Result<Self, Fault> {
        Ok(Self {
            inspect_calls: BTreeMap::new(),
            export_calls: BTreeMap::new(),
            imports: BTreeMap::new(),
            next: 0,
            next_stage: ProjectId::new(FIRST_IMPORTED_PROJECT_ID),
            board: PhantomData,
        })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input = turn.read(&call.input);
        match call.tool.as_str() {
            name if name == <InspectBloom as ToolSpec>::NAME => {
                let req = match from_bytes::<InspectBloom>(input, &mut Budget::new(INPUT_BYTES)) {
                    Ok(req) => req,
                    Err(why) => return Ok(Reply::Now(Called::Refused(text!("invalid inspect_bloom input: {why}")))),
                };
                let id = self.next_id();
                let Ok(worker) = turn.spawn::<BundleInspector>(&id, BundleInspectorConfig) else {
                    return Ok(Reply::Now(Called::Refused(text!("could not spawn bundle inspector"))));
                };
                let (held, later) = turn.hold();
                self.inspect_calls.insert(id, held);
                turn.to(worker).ask(&InspectFile { path: req.path }, &Inspecting { call: id })?;
                Ok(Reply::Later(later))
            }
            name if name == <ImportBloom as ToolSpec>::NAME => {
                let req = match from_bytes::<ImportBloom>(input, &mut Budget::new(INPUT_BYTES)) {
                    Ok(req) => req,
                    Err(why) => return Ok(Reply::Now(Called::Refused(text!("invalid import_bloom input: {why}")))),
                };
                let id = self.next_id();
                let min_project = self.next_stage;
                let (held, later) = turn.hold();
                self.imports.insert(
                    id,
                    PendingImport {
                        held,
                        stage: min_project,
                        activate: req.activate,
                        inspection: None,
                        branch: None,
                        blobs: Vec::new(),
                        batch: None,
                        pinned: false,
                        source_imported: false,
                        expect_head: Seq::ZERO,
                    },
                );
                turn.to(path::<StageBus>(()))
                    .ask(&AllocateProjectId { min_project }, &AllocatingStage { call: id, path: req.path })?;
                Ok(Reply::Later(later))
            }
            name if name == <ExportBloom as ToolSpec>::NAME => {
                let req = match from_bytes::<ExportBloom>(input, &mut Budget::new(INPUT_BYTES)) {
                    Ok(req) => req,
                    Err(why) => return Ok(Reply::Now(Called::Refused(text!("invalid export_bloom input: {why}")))),
                };
                let id = self.next_id();
                let Ok(worker) = turn.spawn::<BundleExporter>(&id, BundleExporterConfig) else {
                    return Ok(Reply::Now(Called::Refused(text!("could not spawn bundle exporter"))));
                };
                let (held, later) = turn.hold();
                self.export_calls.insert(id, held);
                turn.to(worker).ask(&req, &Exporting { call: id })?;
                Ok(Reply::Later(later))
            }
            other => Ok(Reply::Now(Called::Refused(text!("unknown bundle tool `{other}`")))),
        }
    }

    #[answer]
    fn inspected(
        &mut self,
        (answered, Inspecting { call }): (Answered<InspectedFile>, Inspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.inspect_calls.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(InspectedFile::Ok(report)) => Called::output(turn, to_bytes(&report)?),
            Answered::Yes(InspectedFile::Failed(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("bundle inspector did not answer: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn exported(
        &mut self,
        (answered, Exporting { call }): (Answered<ExportedFile>, Exporting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.export_calls.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(ExportedFile::Ok(outcome)) => Called::output(turn, to_bytes(&outcome)?),
            Answered::Yes(ExportedFile::Failed(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("bundle exporter did not answer: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn stage_allocated(
        &mut self,
        (answered, AllocatingStage { call, path }): (Answered<ProjectId>, AllocatingStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        let stage = match answered {
            Answered::Yes(allocated) => allocated,
            Answered::No(_) => self.next_stage,
        };
        self.next_stage = self.next_stage.max(stage.next());
        pending.stage = stage;
        let Ok(worker) = turn.spawn::<BundleLoader>(&call, BundleLoaderConfig) else {
            turn.answer(pending.held, &Called::Refused(text!("could not spawn bundle loader")))?;
            return Ok(());
        };
        self.imports.insert(call, pending);
        turn.to(worker).ask(&LoadFile { path, stage }, &Loading { call })?;
        Ok(())
    }

    #[answer]
    fn loaded(
        &mut self,
        (answered, Loading { call }): (Answered<LoadedFile>, Loading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        let (inspection, wasm, branch, blobs, batch) = match answered {
            Answered::Yes(LoadedFile::Ready { inspection, wasm, branch, blobs, batch }) => {
                (inspection, wasm, branch, blobs, batch)
            }
            Answered::Yes(LoadedFile::Failed(why)) => {
                turn.answer(pending.held, &Called::Refused(why))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(pending.held, &Called::Refused(text!("bundle loader did not answer: {why:?}")))?;
                return Ok(());
            }
        };

        pending.inspection = Some(inspection);
        pending.branch = branch;
        pending.blobs = blobs;
        pending.batch = batch;
        self.imports.insert(call, pending);

        if let Some(module) = wasm {
            turn.to(path::<Library>(())).ask(&PublishBytes { modules: vec![module] }, &Publishing { call })?;
            return Ok(());
        }

        self.advance_source_import(call, turn)
    }

    #[answer]
    fn published(
        &mut self,
        (answered, Publishing { call }): (Answered<BytesPublished>, Publishing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(BytesPublished::Published { .. }) => {}
            Answered::Yes(other) => {
                turn.answer(
                    pending.held,
                    &Called::Refused(Str::copy_str(&format!("library refused bundle .wasm: {other:?}"))),
                )?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(
                    pending.held,
                    &Called::Refused(Str::copy_str(&format!("library did not answer PublishBytes: {why:?}"))),
                )?;
                return Ok(());
            }
        }

        let Some(inspection) = pending.inspection.as_ref() else {
            turn.answer(pending.held, &Called::Refused(text!("missing inspection state after publish")))?;
            return Ok(());
        };
        let pin_label = pending.stage.pin_label();
        let Some(key_name) = KeyName::parse(pin_label.as_str()) else {
            turn.answer(pending.held, &Called::Refused(text!("imported stage pin label is not a valid KeyName")))?;
            return Ok(());
        };
        let pin = PinScreen {
            name: PinName::of(key_name),
            kind: inspection.manifest.entry.actor_kind.clone(),
            layer: Some(to_pin_layer(inspection.manifest.entry.layer)),
            at: None,
        };
        self.imports.insert(call, pending);
        turn.to(path::<CorkBoard<D>>(())).ask(&pin, &Pinning { call })?;

        Ok(())
    }

    #[answer]
    fn pinned(
        &mut self,
        (answered, Pinning { call }): (Answered<BoardReply>, Pinning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(BoardReply::Pinned(pinned)) => {
                pending.pinned = true;
                if pinned.layer == PinLayer::Board {
                    turn.to(path::<StageBus>(()))
                        .send(&BindStageActor { actor: pinned.actor, stage: BoardStage::Project(pending.stage) })?;
                }
            }
            Answered::Yes(BoardReply::Done) => {
                pending.pinned = true;
            }
            Answered::Yes(BoardReply::Refused(why)) => {
                // If the screen name is already pinned, PublishBytes already hot-reloaded its kind head live.
                let already_pinned = why.as_str().contains("already");
                if already_pinned {
                    pending.pinned = true;
                } else {
                    turn.answer(pending.held, &Called::Refused(text!("CorkBoard refused pin: {why}")))?;
                    return Ok(());
                }
            }
            Answered::No(why) => {
                turn.answer(pending.held, &Called::Refused(text!("CorkBoard did not answer PinScreen: {why:?}")))?;
                return Ok(());
            }
        }

        if let Some(inspection) = &pending.inspection {
            turn.to(path::<StageBus>(())).send(&StageBusCommand::RegisterImportedStage {
                id: pending.stage,
                title: inspection.manifest.title.clone(),
                summary: inspection.manifest.description.clone(),
                activate: pending.activate,
            })?;
        }

        self.imports.insert(call, pending);
        self.advance_source_import(call, turn)
    }

    #[answer]
    fn blob_staged(
        &mut self,
        (answered, StagingBlob { call }): (Answered<Staged>, StagingBlob),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Staged::Stored { .. }) => {
                self.imports.insert(call, pending);
                self.advance_source_import(call, turn)
            }
            other => {
                turn.answer(pending.held, &Called::Refused(text!("journal refused imported source blob: {other:?}")))?;
                Ok(())
            }
        }
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, Appending { call }): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Appended::Committed { first, head }) => {
                let branch_label =
                    pending.branch.as_ref().map_or_else(|| Str::from_static("<none>"), HeadRef::to_ref_name);
                turn.log(
                    Level::Info,
                    format_args!("imported .bloom branch {branch_label} committed seq={first:?}..={head:?}"),
                );
                pending.source_imported = pending.branch.is_some();
                Self::finish_import(pending, turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => {
                pending.expect_head = actual;
                self.imports.insert(call, pending);
                self.send_import_batch(call, turn)
            }
            other => {
                turn.answer(pending.held, &Called::Refused(text!("journal refused imported branch batch: {other:?}")))?;
                Ok(())
            }
        }
    }
}

impl<D: DefaultPins> BundleTools<D> {
    /// Allocates a fresh unique call and worker key.
    fn next_id(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    /// Stages the next pending source blob, appends the branch batch once all blobs are stored, or completes the call
    /// when the bundle has no source tree.
    fn advance_source_import(&mut self, call: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(mut pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        if let Some(blob) = pending.blobs.pop() {
            self.imports.insert(call, pending);
            turn.to(path::<Journal>(()))
                .ask(&StageArtifact { payload: StagePayload::Bytes(blob) }, &StagingBlob { call })?;
            return Ok(());
        }
        if pending.batch.is_some() {
            self.imports.insert(call, pending);
            return self.send_import_batch(call, turn);
        }

        Self::finish_import(pending, turn)
    }

    /// Appends the prepared source-branch batch against `pending.expect_head`.
    fn send_import_batch(&mut self, call: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(pending) = self.imports.remove(&call) else {
            return Ok(());
        };
        let Some(batch) = pending.batch.clone() else {
            return Self::finish_import(pending, turn);
        };
        let expect_head = pending.expect_head;
        self.imports.insert(call, pending);
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending { call })?;

        Ok(())
    }

    /// Answers the caller with [`ImportBloomOutcome`].
    fn finish_import(pending: PendingImport, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(inspection) = pending.inspection else {
            turn.answer(pending.held, &Called::Refused(text!("missing inspection summary")))?;
            return Ok(());
        };
        let outcome = ImportBloomOutcome {
            id: inspection.manifest.id.clone(),
            title: inspection.manifest.title.clone(),
            mode: inspection.manifest.mode,
            stage: pending.stage,
            actor_kind: inspection.manifest.entry.actor_kind.clone(),
            branch: pending.branch,
            pinned: pending.pinned,
            source_imported: pending.source_imported,
            inspection,
        };
        let called = Called::output(turn, to_bytes(&outcome)?);
        turn.answer(pending.held, &called)?;

        Ok(())
    }
}

/// Converts a bundle manifest layer to a `CorkBoard` [`PinLayer`].
const fn to_pin_layer(layer: BloomLayer) -> PinLayer {
    match layer {
        BloomLayer::Back => PinLayer::Back,
        BloomLayer::Board => PinLayer::Board,
        BloomLayer::Top => PinLayer::Top,
    }
}

impl<D: DefaultPins> Tool for BundleTools<D> {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::of_spec::<InspectBloom>(),
            ToolSheet::of_spec::<ImportBloom>(),
            ToolSheet::of_spec::<ExportBloom>(),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}
