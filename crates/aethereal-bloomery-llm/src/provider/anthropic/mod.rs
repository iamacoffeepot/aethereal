//! The Anthropic Messages API as a provider (ADR-0069, §9): [`AnthropicMessages`], a sampled program that answers a
//! turn with one `POST` to `/v1/messages` over the outbound HTTPS effect (ADR-0067).
//!
//! A turn's run reads every media attachment it holds in one batch, writes the turn as the API's JSON (its tools, tool
//! choice, reasoning, cache breakpoints, sampling, and the provider's own options), asks its host to fetch it, sent with
//! the secret the turn names, and reads what came back into an [`LlmTurnResult`]. The API's key never enters the turn,
//! the journal, or the program: the host lends it to the one request.
//!
//! Every part is a function of the turn alone, so it is deterministic: `media` gathers the attachments, `request`
//! writes the request, `response` reads the answer, and `error` classes what is not an answer.

mod error;
mod media;
mod request;
mod response;
mod wire;

pub use error::UNSENDABLE_STATUS;
pub use request::TURN_FIELDS;

use crate::{LlmTurnInput, LlmTurnResult};
use aethereal_bloomery_effects::https::{HTTPS_PORT, HttpsEnv, HttpsRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use media::Media;

/// The tag of the reasoning and opaque blocks the API writes: a block of another tag is not sent to it.
pub const ANTHROPIC_TAG: &str = "anthropic";

/// The API's host.
pub const DEFAULT_HOST: &str = "api.anthropic.com";

/// The API's port.
pub const DEFAULT_PORT: u16 = HTTPS_PORT;

/// The path of the Messages API.
pub const DEFAULT_PATH: &str = "/v1/messages";

/// The `anthropic-version` a request is sent with, unless the provider's options name another.
pub const DEFAULT_VERSION: &str = "2023-06-01";

/// The Anthropic Messages API, answering a turn with one request: sampled, since the model's answer is not a function
/// of the turn, and a retry must ask again rather than reuse a refusal.
///
/// The turn's endpoint, when it names one, replaces [`DEFAULT_HOST`], [`DEFAULT_PORT`], and [`DEFAULT_PATH`], so the
/// same program reaches a proxy or a test's server. The turn's auth names the secret, as
/// `HttpsAuth::header("anthropic/api-key", "x-api-key")`.
///
/// What the turn holds that the API does not take, an audio or video attachment or options that would rewrite the
/// turn, is [`LlmTurnResult::Rejected`] with [`UNSENDABLE_STATUS`], as the API rejects a request it cannot read, and
/// nothing is sent.
#[derive(Debug, Default, Clone, Copy)]
pub struct AnthropicMessages;

impl Program for AnthropicMessages {
    const NAME: ProgramName = ProgramName::new("bloomery.llm.provider.anthropic");
    const DOC: &'static str = "Answers an LLM turn through the Anthropic Messages API.";

    type Mode = Sampled<(HttpsRequest,)>;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, env: &mut Env<Self::Mode>) -> Result<LlmTurnResult, FaultError> {
        let blobs = match media::attached(input) {
            Ok(blobs) => blobs,
            Err(unsendable) => return unsendable.into_result(),
        };
        let media = Media::fetch(blobs, env).await?;
        let request = match request::encode(input, &media) {
            Ok(request) => request,
            Err(unsendable) => return unsendable.into_result(),
        };
        let outcome = env.https_fetch(&request).await?;

        response::read(outcome)
    }
}
