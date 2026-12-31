//! What the journal answers a stat of an artifact: what its vault recorded as it kept it, and none of its bytes
//! (ADR-0063).

use super::citations::Unreadable;
use super::*;

/// What the journal answers a stat of the artifact `digest`.
fn stat(harness: &mut Harness<Desk>, digest: Digest) -> Result<ArtifactStat, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &StatArtifact { digest })?;
    let Answered::Yes(stat) = harness.answer(asked)? else {
        panic!("the journal answers every stat");
    };

    Ok(stat)
}

/// What the journal answers a stat of every artifact in `digests`.
fn stats(harness: &mut Harness<Desk>, digests: Vec<Digest>) -> Result<ArtifactsStat, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &StatArtifacts { digests })?;
    let Answered::Yes(stats) = harness.answer(asked)? else {
        panic!("the journal answers every batch of stats");
    };

    Ok(stats)
}

/// The stat of `value`, kept at `recorded`.
fn kept_at<K: Kind + Plain>(value: &K, recorded: WallTime) -> Result<ArtifactStat, EncodeError> {
    Ok(ArtifactStat::Found {
        kind_key: K::KEY,
        kind_id: KindId::of::<K>(),
        payload_bytes: to_bytes(value)?.len() as u64,
        recorded_at_millis: recorded.millis(),
    })
}

#[test]
fn a_stat_says_the_payload_s_size_and_when_the_artifact_was_first_kept() -> Result<(), Unheard> {
    // Catches a size that counts the kind an artifact is framed with, a time a second staging moves or an append does
    // not record, and a batch out of the order asked, short of a digest asked twice, or failed by one not kept.
    let mut harness = over(Memory::default(), roomy())?;
    let later = WallTime::from_millis(NOW.millis() + 5_000);
    let raw = Blob(b"raw".to_vec());
    let bytes = harness.put(raw.0.clone())?;
    let Staged::Stored { reference: staged, .. } = stage(&mut harness, StagePayload::Bytes(bytes))? else {
        panic!("the bytes are kept");
    };

    harness.set_wall_time(later);
    let again = harness.put(raw.0.clone())?;
    assert!(matches!(stage(&mut harness, StagePayload::Bytes(again))?, Staged::Stored { fresh: false, .. }));
    let (batch, _, appended) = reported(b"appended");
    assert!(matches!(append(&mut harness, Seq::ZERO, &batch)?, Appended::Committed { .. }));

    let never = reference::<Blob>(b"never").digest();
    let staged_stat = kept_at(&raw, NOW)?;
    let appended_stat = kept_at(&Blob(b"appended".to_vec()), later)?;
    assert_eq!(stat(&mut harness, staged.digest())?, staged_stat);
    assert_eq!(stat(&mut harness, appended.digest())?, appended_stat);
    assert_eq!(stat(&mut harness, never)?, ArtifactStat::Missing);
    assert_eq!(
        stats(&mut harness, vec![appended.digest(), never, staged.digest(), appended.digest()])?,
        ArtifactsStat::Read { items: vec![appended_stat, ArtifactStat::Missing, staged_stat, appended_stat] }
    );
    assert_eq!(stats(&mut harness, Vec::new())?, ArtifactsStat::Read { items: Vec::new() });

    Ok(())
}

#[test]
fn a_vault_that_cannot_stat_or_recorded_too_few_bytes_fails_the_stat() -> Result<(), Unheard> {
    // Catches a failed read answered as missing, a size wrapped below the bytes an artifact is framed with, and one
    // such record failing the batch it is in.
    let digest = reference::<Blob>(b"anything").digest();
    let mut unreadable = over(Unreadable, roomy())?;
    assert_eq!(stat(&mut unreadable, digest)?, ArtifactStat::Failed);
    assert_eq!(stats(&mut unreadable, vec![digest])?, ArtifactsStat::Failed);

    let framed = vec![0; KIND_PREFIX_BYTES - 1];
    let short = Stored { kind_key: Blob::KEY, kind_id: KindId::of::<Blob>(), framed };
    let mut harness = over(Memory::rotted(digest, short), roomy())?;
    let never = reference::<Blob>(b"never").digest();
    assert_eq!(stat(&mut harness, digest)?, ArtifactStat::Failed);
    assert_eq!(
        stats(&mut harness, vec![digest, never])?,
        ArtifactsStat::Read { items: vec![ArtifactStat::Failed, ArtifactStat::Missing] }
    );

    Ok(())
}

#[test]
fn stats_asked_while_the_vault_opens_are_answered_once_it_has() -> Result<(), Unheard> {
    // Catches a stat dropped while the journal opens, or answered before its vault is open, as failed.
    let runner = Arc::new(Holding::over(Memory::default(), vec![KindId::of::<Open>()]));
    let mut harness = running(Arc::clone(&runner), roomy())?;
    let journal = harness.root::<Journal>();
    let digest = reference::<Blob>(b"never").digest();

    let one = harness.ask(journal, &StatArtifact { digest })?;
    let many = harness.ask(journal, &StatArtifacts { digests: vec![digest] })?;
    harness.settle();
    assert_eq!(harness.rest(), []);
    runner.let_go_first();

    let (one, many) = harness.answers((one, many))?;
    assert_eq!(one, Answered::Yes(ArtifactStat::Missing));
    assert_eq!(many, Answered::Yes(ArtifactsStat::Read { items: vec![ArtifactStat::Missing] }));

    Ok(())
}
