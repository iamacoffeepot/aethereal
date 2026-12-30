//! The job that appends a batch, checked, to the log (ADR-0063).

use crate::Decision as Decided;
use crate::{Appended, BYTES_PER_WRITTEN, Batch, JournalConfig, KindSchema, Seq, StagedArtifact, StagedEvent, Vault};
use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::{Bound, Budget, KindId, KindKey, Plain, framed_digest, from_bytes, to_bytes};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

/// Checks the batch packed in `batch` and appends it after `expect_head` through the host's vault. Private to this
/// crate, so every append is checked, and one at a time.
#[derive(Bound)]
#[kind(name = "bloomery.journal.commit")]
pub struct Commit {
    pub expect_head: Seq,
    pub batch: Bytes,
    /// When it is appended, by the host's wall clock.
    pub recorded_at_millis: u64,
    /// The journal's bounds.
    pub config: JournalConfig,
}

/// What the journal keeps for the append it runs: nothing, as it runs one at a time and keeps its asker in its lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.committing")]
pub struct Committing;

/// What a [`Commit`] job hands back to [`Journal`](crate::Journal): the public [`Appended`] answer plus, when
/// committed, the encoded committed entries so the journal can serve recent reads inline from its tail cache.
#[derive(Bound)]
#[kind(name = "bloomery.journal.committed")]
pub enum Committed {
    /// Committed through `head`, with the plain-encoded `Vec<Entry>` if it fit the blob budget.
    Committed { first: Seq, head: Seq, entries: Option<Bytes> },
    /// Refused or failed.
    Other(Appended),
}

impl Job for Commit {
    type Done = Committed;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Committed, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(Committed::Other(Appended::Failed));
        };
        let Checked { events, artifacts, schemas } = match check(job.read(&self.batch), self.config) {
            Ok(checked) => checked,
            Err(refused) => return Ok(Committed::Other(refused)),
        };
        let staged_events = events.clone();
        let decided = vault.append(self.expect_head, self.recorded_at_millis, events, artifacts, schemas).await;
        let outcome = match decided {
            Ok(Decided::Committed { first, head }) => {
                let mut seq = first;
                let mut committed = Vec::with_capacity(staged_events.len());
                for event in staged_events {
                    committed.push(event.into_entry(seq, self.recorded_at_millis));
                    if let Some(next) = seq.next() {
                        seq = next;
                    }
                }
                let entries = to_bytes(&committed).ok().map(|raw| job.put(raw));
                Committed::Committed { first, head, entries }
            }
            Ok(Decided::HeadMoved { actual }) => Committed::Other(Appended::HeadMoved { actual }),
            Ok(Decided::DanglingRef { target }) => Committed::Other(Appended::DanglingRef { target }),
            Ok(Decided::KindMismatch { target, actual }) => Committed::Other(Appended::KindMismatch { target, actual }),
            Ok(Decided::InvalidCause { seq }) => Committed::Other(Appended::InvalidCause { seq }),
            Err(_) => Committed::Other(Appended::Failed),
        };

        Ok(outcome)
    }
}

/// A batch read back and checked: what is left for the vault to check is what only its log and its artifacts show.
#[derive(Debug, PartialEq, Eq)]
struct Checked {
    events: Vec<StagedEvent>,
    artifacts: Vec<StagedArtifact>,
    schemas: Vec<KindSchema>,
}

/// The batch `bytes` hold, checked: within `config`'s bounds, holding an event, every kind it writes described by a
/// schema it holds that describes it, and every artifact named by the digest of its own framed bytes. The bounds are
/// checked before its shape, so a batch too large is answered so whatever else is wrong with it.
fn check(bytes: &[u8], config: JournalConfig) -> Result<Checked, Appended> {
    let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));
    let batch = from_bytes::<Batch>(bytes, &mut budget).map_err(|_| Appended::Malformed)?;
    let (artifacts, events, schemas) = batch.into_parts();

    let most_events = usize::try_from(config.most_batch_events).unwrap_or(usize::MAX);
    let most_artifact_bytes = usize::try_from(config.most_artifact_bytes).unwrap_or(usize::MAX);
    let has_too_many = events.len() > most_events;
    let has_too_large = artifacts.iter().any(|artifact| artifact.payload().len() > most_artifact_bytes);
    if has_too_many || has_too_large {
        return Err(Appended::TooLarge);
    }

    if events.is_empty() {
        return Err(Appended::Malformed);
    }

    let mut described = BTreeSet::new();
    for schema in &schemas {
        if !schema.is_consistent() {
            return Err(Appended::Malformed);
        }
        described.insert((schema.kind_key, schema.kind_id));
    }

    let is_described = |kind: (KindKey, KindId)| described.contains(&kind);
    let events_described = events.iter().all(|event| is_described((event.kind_key(), event.kind_id())));
    let artifacts_true = artifacts.iter().all(|artifact| {
        let reference = artifact.reference();
        let is_named =
            framed_digest(reference.kind_key(), reference.kind_id(), artifact.payload()) == reference.digest();

        is_named && is_described((reference.kind_key(), reference.kind_id()))
    });
    if !(events_described && artifacts_true) {
        return Err(Appended::Malformed);
    }

    Ok(Checked { events, artifacts, schemas })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Count, Tally};
    use crate::{Blob, Cause, ErasedRef};
    use aethereal_data::{Kind, to_bytes};
    use alloc::collections::BTreeMap;
    use alloc::vec;

    /// Bounds no test batch reaches.
    const ROOMY: JournalConfig =
        JournalConfig { most_artifact_bytes: 1024, most_batch_events: 8, most_read_entries: 8 };

    /// A batch of one blob of `blob_bytes` bytes and `events` counts.
    fn batch(blob_bytes: usize, events: u32) -> Batch {
        let mut batch = Batch::new();
        assert!(batch.stage(&Blob(vec![7; blob_bytes])).is_ok());
        for value in 0..events {
            assert_eq!(batch.event(&Count { value }, Cause::Seed), Ok(()));
        }
        batch
    }

    /// What `check` makes of `batch`'s bytes under `config`.
    fn checked(batch: &Batch, config: JournalConfig) -> Result<Checked, Appended> {
        check(&to_bytes(batch).unwrap_or_default(), config)
    }

    #[test]
    fn a_batch_within_its_bounds_is_taken_whole() {
        // Catches a check that drops an artifact, an event, or a schema on the way to the vault.
        let built = batch(4, 2);
        let Ok(Checked { events, artifacts, schemas }) = checked(&built, ROOMY) else {
            panic!("the batch is taken");
        };
        assert_eq!((events.as_slice(), artifacts.as_slice()), (built.events(), built.artifacts()));
        assert_eq!(schemas, built.schemas().cloned().collect::<Vec<_>>());
    }

    #[test]
    fn bounds_are_inclusive_and_checked_first() {
        // Catches a bound off by one, a bound on the batch's bytes rather than its artifacts' or its events, and a
        // batch too large answered malformed for something else it holds.
        // A blob of 4 bytes is 8 written: its count, then its bytes.
        let tight = JournalConfig { most_artifact_bytes: 8, most_batch_events: 2, most_read_entries: 8 };
        assert!(checked(&batch(4, 2), tight).is_ok());
        assert_eq!(checked(&batch(5, 2), tight), Err(Appended::TooLarge));
        assert_eq!(checked(&batch(4, 3), tight), Err(Appended::TooLarge));
        assert_eq!(checked(&batch(5, 0), tight), Err(Appended::TooLarge));
    }

    #[test]
    fn a_batch_of_no_events_or_unreadable_bytes_is_malformed() {
        // Catches an append that commits nothing and answers a range of no entries, and bytes that do not read as a
        // batch taken as an empty one.
        assert_eq!(checked(&batch(4, 0), ROOMY), Err(Appended::Malformed));
        assert_eq!(check(&[1, 2, 3], ROOMY), Err(Appended::Malformed));
    }

    /// A batch's layout, of parts a test chose: the bytes a sender no honest batch is built by writes, which `check`
    /// reads as a batch.
    #[derive(Plain)]
    struct Forged {
        artifacts: Vec<ForgedArtifact>,
        events: Vec<StagedEvent>,
        schemas: BTreeMap<KindId, KindSchema>,
    }

    /// An artifact's layout, of parts a test chose.
    #[derive(Plain)]
    struct ForgedArtifact {
        reference: ErasedRef,
        payload: Vec<u8>,
        citations: Vec<ErasedRef>,
    }

    impl Forged {
        /// The parts `batch` holds, as they are.
        fn of(batch: Batch) -> Self {
            let (artifacts, events, schemas) = batch.into_parts();
            let artifacts = artifacts
                .iter()
                .map(|artifact| ForgedArtifact {
                    reference: artifact.reference(),
                    payload: artifact.payload().to_vec(),
                    citations: artifact.citations().to_vec(),
                })
                .collect();
            let schemas = schemas.into_iter().map(|schema| (schema.kind_id, schema)).collect();

            Self { artifacts, events, schemas }
        }
    }

    #[test]
    fn a_batch_taken_apart_is_written_as_the_batch() {
        // Catches the forgeries below falling out of step with a batch's layout, so each is refused for not reading
        // as a batch rather than for what it forges.
        let honest = batch(4, 1);
        assert_eq!(to_bytes(&Forged::of(honest.clone())), to_bytes(&honest));
    }

    #[test]
    fn a_forged_batch_is_malformed() {
        // Catches an artifact kept under a digest that is not its bytes', an event of a kind no schema describes, and
        // a schema that describes another kind than it claims: each would be kept, and read back as something else.
        let other = Forged::of({
            let mut other = Batch::new();
            assert!(other.stage(&Blob(vec![8; 4])).is_ok());
            other
        });
        let mut swapped = Forged::of(batch(4, 1));
        swapped.artifacts[0].reference = other.artifacts[0].reference;
        let mut undescribed = Forged::of(batch(4, 1));
        undescribed.schemas.remove(&KindId::of::<Count>());
        let mut misdescribed = Forged::of(batch(4, 1));
        if let Some(schema) = misdescribed.schemas.get_mut(&KindId::of::<Count>()) {
            schema.name = <Tally as Kind>::NAME;
        }

        for forged in [swapped, undescribed, misdescribed] {
            assert_eq!(check(&to_bytes(&forged).unwrap_or_default(), ROOMY), Err(Appended::Malformed));
        }
    }
}
