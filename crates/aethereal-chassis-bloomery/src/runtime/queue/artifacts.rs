//! Automatic extraction of Sabi Cost (`.cost.ledger`, `.cost.survey`) and Sabi Attention (`sabi-attention.json`)
//! artifacts from `BuildStage::Analyse` [`StepCompleted`] entries stored in Bloomery's `Journal`.

use aethereal_bloomery_build::SabiBlob;
use aethereal_bloomery_build::sabi::{classify_sabi_outputs, from_sabi};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Budget, Digest, Plain, Str, from_bytes};
use sabi_contracts::{AnalyseResult, Blob as SabiBlobKind, unframe};

/// Recorded `BuildStage::Analyse` output references for one target crate build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildAnalyseStep {
    /// Journal blob holding the framed `sabi_contracts::AnalyseResult`.
    pub result: Ref<Blob>,
    /// Framed artifacts staged alongside `result` (including every `OutputFile.bytes`).
    pub staged: Vec<SabiBlob>,
}

/// Decoded UTF-8 Sabi Cost and Attention texts extracted from one build's `AnalyseResult.outputs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildSabiArtifacts {
    pub cost_ledger_text: Option<Str>,
    pub cost_survey_text: Option<Str>,
    pub attention_report_json: Option<Str>,
}

/// Which auxiliary Sabi output blob is currently being read from `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.sabi_output_slot")]
pub enum SabiOutputSlot {
    CostLedger,
    CostSurvey,
    AttentionReport,
}

/// Ordered queue of staged journal blobs remaining to read for one build's Sabi outputs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingOutputReads {
    pub remaining: Vec<(SabiOutputSlot, Digest)>,
    pub collected: BuildSabiArtifacts,
}

/// Unframes `result_bytes` as `sabi_contracts::AnalyseResult` and resolves the journal blob digests for any Sabi Cost
/// or Sabi Attention files listed in `AnalyseResult.outputs`.
#[must_use]
pub fn plan_output_reads(journal_payload: &[u8], staged: &[SabiBlob]) -> Vec<(SabiOutputSlot, Digest)> {
    let Some(framed_result) = unwrap_journal_blob(journal_payload) else {
        return Vec::new();
    };
    let Ok(analysed) = unframe::<AnalyseResult>(&framed_result) else {
        return Vec::new();
    };
    let refs = classify_sabi_outputs(&analysed.outputs);
    let mut reads = Vec::new();

    if let Some(ledger_ref) = refs.cost_ledger {
        if let Some(digest) = resolve_staged_digest(staged, from_sabi(ledger_ref.digest())) {
            reads.push((SabiOutputSlot::CostLedger, digest));
        }
    }

    if let Some(survey_ref) = refs.cost_survey {
        if let Some(digest) = resolve_staged_digest(staged, from_sabi(survey_ref.digest())) {
            reads.push((SabiOutputSlot::CostSurvey, digest));
        }
    }

    if let Some(attention_ref) = refs.attention_report {
        if let Some(digest) = resolve_staged_digest(staged, from_sabi(attention_ref.digest())) {
            reads.push((SabiOutputSlot::AttentionReport, digest));
        }
    }

    reads
}

/// Unframes one staged `sabi_contracts::Blob` and decodes its UTF-8 text payload.
#[must_use]
pub fn decode_sabi_blob_text(journal_payload: &[u8]) -> Option<Str> {
    let framed_bytes = unwrap_journal_blob(journal_payload)?;
    let SabiBlobKind(raw) = unframe::<SabiBlobKind>(&framed_bytes).ok()?;
    let text = String::from_utf8(raw).ok()?;
    Some(Str::from_owned(text))
}

fn unwrap_journal_blob(journal_payload: &[u8]) -> Option<Vec<u8>> {
    let mut budget = Budget::new(journal_payload.len().saturating_mul(4).max(65_536));
    from_bytes::<Blob>(journal_payload, &mut budget).ok().map(|blob| blob.0)
}

fn resolve_staged_digest(staged: &[SabiBlob], sabi_digest: Digest) -> Option<Digest> {
    staged.iter().find(|entry| entry.sabi_digest == sabi_digest).map(|entry| entry.blob.digest())
}
