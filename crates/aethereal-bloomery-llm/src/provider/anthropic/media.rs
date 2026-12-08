//! A turn's media attachments: each blob fetched once, in one read of every one, for the request to write in Base64
//! as the block the Messages API reads it in, an image or a document.

use super::error::Unsendable;
use crate::{ContentBlock, LlmTurnInput, MediaRef, MediaType};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, ProgramMode, ReadBatch};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::slice;

/// The block the Messages API reads a media type in: `image` or `document`.
///
/// # Errors
///
/// [`Unsendable::Media`] for audio and video, which it does not take.
pub const fn block_type(media_type: MediaType) -> Result<&'static str, Unsendable> {
    match media_type {
        MediaType::ImagePng | MediaType::ImageJpeg | MediaType::ImageWebp | MediaType::ImageGif => Ok("image"),
        MediaType::ApplicationPdf => Ok("document"),
        MediaType::AudioWav
        | MediaType::AudioMp3
        | MediaType::AudioOgg
        | MediaType::VideoMp4
        | MediaType::VideoWebm => Err(Unsendable::Media(media_type)),
    }
}

/// Every blob the turn's messages attach, each once, in the order of their digests: those of media blocks and of tool
/// results alike.
///
/// # Errors
///
/// [`Unsendable::Media`] for the first attachment of a type the API does not take: refused before anything is read.
pub fn attached(input: &LlmTurnInput) -> Result<Vec<Ref<Blob>>, Unsendable> {
    let mut blobs = BTreeSet::new();
    let attachments = input.messages.iter().flat_map(|message| &message.content).flat_map(|block| match block {
        ContentBlock::Media(media) => slice::from_ref(media),
        ContentBlock::ToolResult { attachments, .. } => attachments.as_slice(),
        _ => &[],
    });
    for MediaRef { media_type, data } in attachments {
        block_type(*media_type)?;
        blobs.insert(*data);
    }

    Ok(blobs.into_iter().collect())
}

/// The turn's attachments: each blob's bytes, as read, encoded only as they are written into the request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Media {
    fetched: BTreeMap<Ref<Blob>, Vec<u8>>,
}

impl Media {
    /// The bytes of every one of `blobs`, read through `env` in one batch: no round trip when there are none.
    ///
    /// # Errors
    ///
    /// The read's failure: a blob the journal does not keep, or the host's answer missing.
    pub async fn fetch<M: ProgramMode>(blobs: Vec<Ref<Blob>>, env: &mut Env<M>) -> Result<Self, FaultError> {
        let mut batch = ReadBatch::new();
        let slice = batch.add_all(&blobs);
        let fetched = env.read_batch(batch).await.take_all(slice);
        let mut media = Self::default();
        for (blob, bytes) in blobs.into_iter().zip(fetched) {
            media.insert(blob, bytes?.0);
        }

        Ok(media)
    }

    /// Keeps `bytes` as the bytes of `blob`.
    pub fn insert(&mut self, blob: Ref<Blob>, bytes: Vec<u8>) {
        self.fetched.insert(blob, bytes);
    }

    /// The bytes of `blob`.
    ///
    /// # Errors
    ///
    /// [`Unsendable::Unfetched`] when they were not fetched.
    pub fn bytes(&self, blob: Ref<Blob>) -> Result<&[u8], Unsendable> {
        self.fetched.get(&blob).map(Vec::as_slice).ok_or(Unsendable::Unfetched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CachePolicy, Message, Role, SamplingConfig, ThinkingConfig, ToolChoice};
    use aethereal_bloomery_journal::Batch;
    use aethereal_data::{Str, text};
    use alloc::vec;

    /// A blob of `bytes`.
    fn blob(bytes: &[u8]) -> Ref<Blob> {
        let Ok(blob) = Batch::new().stage(&Blob(bytes.to_vec())) else {
            panic!("a blob stages");
        };
        blob
    }

    /// A turn of one user message holding `content`.
    fn turn(content: Vec<ContentBlock>) -> LlmTurnInput {
        LlmTurnInput {
            model: text!("m"),
            system: Str::empty(),
            messages: vec![Message { role: Role::User, content }],
            tools: vec![],
            tool_choice: ToolChoice::Auto,
            output_schema: None,
            max_tokens: 1,
            thinking: ThinkingConfig::Off,
            cache_policy: CachePolicy::Off,
            sampling: SamplingConfig::default(),
            endpoint: None,
            auth: None,
            provider_options: None,
        }
    }

    #[test]
    fn every_blob_attached_is_read_once_and_audio_refuses_the_turn_first() {
        // Catches a tool result's attachments missed, so their bytes are never read; a blob attached twice read twice;
        // and a turn with audio read before it is refused.
        let image = MediaRef { media_type: MediaType::ImagePng, data: blob(b"png") };
        let report = MediaRef { media_type: MediaType::ApplicationPdf, data: blob(b"pdf") };
        let result = |attachments| ContentBlock::ToolResult {
            tool_use_id: text!("t"),
            content: Str::empty(),
            attachments,
            is_error: false,
        };
        let input = turn(vec![ContentBlock::Media(image), result(vec![report, image])]);
        let mut expected = vec![image.data, report.data];
        expected.sort();
        assert_eq!(attached(&input), Ok(expected));

        let clip = MediaRef { media_type: MediaType::AudioOgg, data: blob(b"ogg") };
        assert_eq!(attached(&turn(vec![result(vec![clip])])), Err(Unsendable::Media(MediaType::AudioOgg)));
    }
}
