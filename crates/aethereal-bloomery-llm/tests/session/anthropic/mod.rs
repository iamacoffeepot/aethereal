//! The Anthropic provider end to end: sessions whose provider is [`AnthropicMessages`], each turn a request the engine
//! fetches over the outbound HTTPS effect, sent with a secret its store lends, from a server the test plays.

mod caching;
mod media;
mod outcomes;
mod thinking;
mod tools;

use crate::harness::Engine;
use crate::programs::{anthropic_bundle, tools_bundle};
use crate::{offer_tools, session_id, workspace};
use aethereal_bloomery_effects::https::HttpsAuth;
use aethereal_bloomery_journal::{Batch, Cause, Ref};
use aethereal_bloomery_llm::provider::anthropic::AnthropicMessages;
use aethereal_bloomery_llm::{SessionBuilder, SessionOpened};
use aethereal_bloomery_program::ProgramRef;
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Str, text};
use aethereal_secrets::{
    MemorySecretStore, SecretInput, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretStore,
};
use aethereal_substrate::harness::Unheard;
use std::fmt::Write as _;
use std::sync::Arc;

/// The API key the tests send: long enough to be scrubbed, and holding bytes a URL encodes.
const SECRET: &[u8] = b"sk-ant/test+key=42";

/// The secret's name in the store.
const SECRET_NAME: &str = "anthropic/api-key";

/// An engine serving outbound HTTPS, its store keeping [`SECRET`] as [`SECRET_NAME`] for the API's host alone.
fn engine() -> Result<Engine, Unheard> {
    let store = MemorySecretStore::new();
    let Ok(name) = SecretName::new(SECRET_NAME) else {
        panic!("the name conforms");
    };
    let Ok(input) = SecretInput::new(SECRET.to_vec()) else {
        panic!("a secret has bytes");
    };
    let Ok(scope) = SecretScope::new("https:api.anthropic.com") else {
        panic!("the scope conforms");
    };
    let policy = SecretPolicy { allowed_scopes: vec![scope], description: Str::empty() };
    assert!(store.put(name, input, policy, SecretRetention::Ephemeral).is_ok(), "the store keeps the secret");
    let secrets: Arc<dyn SecretStore> = Arc::new(store);

    Engine::with_https(secrets)
}

/// Opens the session `name` through [`AnthropicMessages`] over a workspace of `files`, the tree tools offered over it,
/// sent with the secret by `x-api-key`, `configure` setting the rest; answers with the workspace as it began.
fn open(
    engine: &mut Engine,
    name: &str,
    files: &[(&str, &str)],
    configure: impl FnOnce(&mut SessionBuilder),
) -> Result<Ref<Tree>, Unheard> {
    let mut batch = Batch::new();
    let staged = batch.stage(&tools_bundle().0).and_then(|tools| Ok((tools, batch.stage(&anthropic_bundle().0)?)));
    let Ok((tools, provider)) = staged else {
        panic!("the bundles stage");
    };
    let workspace = workspace(&mut batch, files);
    let mut builder = SessionBuilder::new(
        session_id(name),
        ProgramRef::of::<AnthropicMessages>(provider),
        text!("claude-opus-5-5"),
        text!("You keep a workspace of text files."),
    );
    builder.auth(HttpsAuth::header(Str::from_static(SECRET_NAME), text!("x-api-key")));
    configure(&mut builder);
    let Ok(()) = offer_tools(&mut builder, tools, workspace) else {
        panic!("the tools are offered");
    };
    let opened: SessionOpened = builder.build();
    assert_eq!(batch.event(&opened, Cause::Seed), Ok(()));
    engine.commit(&batch)?;

    Ok(workspace)
}

/// An HTTP/1.1 response of `status` with `headers`, its body the JSON `body`.
fn response(status: u16, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let extra = headers.iter().fold(String::new(), |mut extra, (name, value)| {
        let _ = write!(extra, "{name}: {value}\r\n");
        extra
    });
    format!(
        "HTTP/1.1 {status} Status\r\n{extra}content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// A `200` holding the model's message of the content blocks `content`, stopped for `stop_reason`, with the usage
/// `usage`.
fn message(content: &str, stop_reason: &str, usage: &str) -> Vec<u8> {
    let body = format!(
        r#"{{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{content}],"stop_reason":"{stop_reason}","stop_sequence":null,"usage":{usage}}}"#
    );
    response(200, &[], &body)
}

/// The usage of a turn that wrote ten tokens and read none of its hundred prompt tokens from the cache.
const UNCACHED: &str = r#"{"input_tokens":100,"output_tokens":10}"#;

/// The body of the request `request`, its head left off.
fn body(request: &str) -> &str {
    let Some((_, body)) = request.split_once("\r\n\r\n") else {
        panic!("the request has a head and a body: {request}");
    };
    body
}
