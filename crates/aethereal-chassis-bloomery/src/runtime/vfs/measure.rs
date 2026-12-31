//! What a stat or a listing says of a file, taken from what the journal recorded of its blob and none of its bytes.

use aethereal_actor::WallTime;
use aethereal_bloomery_journal::{ArtifactStat, Blob};
use aethereal_data::{KindId, Plain, Str, text};

/// How large a file's blob is, and when the journal first kept it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Measured {
    /// How many bytes the file holds.
    pub bytes: u64,
    /// When the journal first kept them, under whatever path or branch.
    pub modified: WallTime,
}

impl Measured {
    /// The measure of the blob the journal answered `stat` of, or why it is none.
    pub fn of(stat: ArtifactStat) -> Result<Self, Str> {
        let (kind_id, payload_bytes, recorded_at_millis) = match stat {
            ArtifactStat::Found { kind_id, payload_bytes, recorded_at_millis, .. } => {
                (kind_id, payload_bytes, recorded_at_millis)
            }
            ArtifactStat::Missing => return Err(text!("the journal keeps no such artifact")),
            ArtifactStat::Failed => return Err(text!("the journal could not stat the artifact")),
        };
        if kind_id != KindId::of::<Blob>() {
            return Err(text!("the artifact is no blob"));
        }
        let Some(bytes) = Blob::byte_len_from_payload_bytes(payload_bytes) else {
            return Err(text!("the artifact is shorter than any blob"));
        };

        Ok(Self { bytes, modified: WallTime::from_millis(recorded_at_millis) })
    }
}
