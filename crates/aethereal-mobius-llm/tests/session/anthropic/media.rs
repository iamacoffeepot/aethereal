//! Media through the API: a prompt's image and document, and a tool result's, each read from the journal and sent in
//! Base64.

use super::{SECRET_NAME, UNCACHED, body, engine, message, open};
use crate::programs::anthropic_bundle;
use aethereal_data::{Budget, Json, Str, base64, text};
use aethereal_mobius_effects::https::HttpsAuth;
use aethereal_mobius_journal::{Batch, Blob, Cause};
use aethereal_mobius_llm::provider::anthropic::AnthropicMessages;
use aethereal_mobius_llm::{
    CachePolicy, ContentBlock, LlmTurnInput, MediaRef, MediaType, Message, Role, SamplingConfig, ThinkingConfig,
    ToolChoice, ToolName, UserPrompted,
};
use aethereal_mobius_program::Requested;
use aethereal_substrate::harness::Unheard;

/// A PNG's first bytes, as an image attached.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nimage";

/// A PDF's first bytes, as a document attached.
const PDF: &[u8] = b"%PDF-1.7\ndocument";

/// `bytes` in Base64.
fn in_base64(bytes: &[u8]) -> String {
    let mut encoded = String::new();
    base64::encode(bytes, &mut encoded);
    encoded
}

#[test]
fn a_prompts_image_and_document_are_read_and_sent_in_base64() -> Result<(), Unheard> {
    // Catches an attachment's digest sent in place of its bytes, its bytes not read from the journal, an image sent as
    // a document or the reverse, and a media type misnamed.
    let mut engine = engine()?;
    open(&mut engine, "media", &[], |builder| {
        builder.cache_policy(CachePolicy::Off);
    })?;
    let mut batch = Batch::new();
    let staged = batch.stage(&Blob(PNG.to_vec())).and_then(|png| Ok((png, batch.stage(&Blob(PDF.to_vec()))?)));
    let Ok((png, pdf)) = staged else {
        panic!("the attachments stage");
    };
    let prompted = UserPrompted {
        session: crate::session_id("media"),
        content: text!("Describe these."),
        attachments: vec![
            MediaRef { media_type: MediaType::ImagePng, data: png },
            MediaRef { media_type: MediaType::ApplicationPdf, data: pdf },
        ],
    };
    assert_eq!(batch.event(&prompted, Cause::Seed), Ok(()));
    engine.commit(&batch)?;

    let (_, request) =
        engine.serve(&message(r#"{"type":"text","text":"A picture and a paper."}"#, "end_turn", UNCACHED))?;
    let expected = format!(
        concat!(
            r#""messages":[{{"role":"user","content":[{{"type":"text","text":"Describe these."}},"#,
            r#"{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{}"}}}},"#,
            r#"{{"type":"document","source":{{"type":"base64","media_type":"application/pdf","data":"{}"}}}}]}}]"#
        ),
        in_base64(PNG),
        in_base64(PDF)
    );
    assert!(body(&request).contains(&expected), "{request}");

    Ok(())
}

#[test]
fn a_tool_results_attachments_are_sent_beside_its_text() -> Result<(), Unheard> {
    // Catches a tool result's attachments left unread or unsent, its text dropped beside them, and a blob attached
    // twice read or written wrongly the second time.
    let mut engine = engine()?;
    let mut batch = Batch::new();
    let staged = batch
        .stage(&anthropic_bundle().0)
        .and_then(|bundle| Ok((bundle, batch.stage(&Blob(PNG.to_vec()))?, batch.stage(&Blob(PDF.to_vec()))?)));
    let Ok((bundle, png, pdf)) = staged else {
        panic!("the bundle and the attachments stage");
    };
    let image = MediaRef { media_type: MediaType::ImagePng, data: png };
    let document = MediaRef { media_type: MediaType::ApplicationPdf, data: pdf };
    let Ok(name) = ToolName::parse("render") else {
        panic!("the name conforms");
    };
    let Ok(arguments) = Json::parse("{}", &mut Budget::new(64)) else {
        panic!("the arguments are JSON");
    };
    let input = LlmTurnInput {
        model: text!("claude-opus-5-5"),
        system: Str::empty(),
        messages: vec![
            Message { role: Role::User, content: vec![ContentBlock::Media(image)] },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse { id: text!("toolu_r"), name, input: arguments }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: text!("toolu_r"),
                    content: text!("rendered"),
                    attachments: vec![image, document],
                    is_error: false,
                }],
            },
        ],
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        output_schema: None,
        max_tokens: 256,
        thinking: ThinkingConfig::Off,
        cache_policy: CachePolicy::Off,
        sampling: SamplingConfig::default(),
        endpoint: None,
        auth: Some(HttpsAuth::header(Str::from_static(SECRET_NAME), text!("x-api-key"))),
        provider_options: None,
    };
    let Ok(staged_input) = batch.stage(&input) else {
        panic!("the turn stages");
    };
    assert_eq!(batch.event(&Requested::for_program::<AnthropicMessages>(bundle, staged_input), Cause::Seed), Ok(()));
    engine.commit(&batch)?;

    let (_, request) = engine.serve(&message(r#"{"type":"text","text":"ok"}"#, "end_turn", UNCACHED))?;
    let image_block = format!(
        r#"{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{}"}}}}"#,
        in_base64(PNG)
    );
    let result = format!(
        concat!(
            r#"{{"type":"tool_result","tool_use_id":"toolu_r","content":[{{"type":"text","text":"rendered"}},{}, "#,
            r#"{{"type":"document","source":{{"type":"base64","media_type":"application/pdf","data":"{}"}}}}]}}"#
        ),
        image_block,
        in_base64(PDF)
    )
    .replace(", ", ",");
    let sent = body(&request);
    assert!(sent.contains(&format!(r#"{{"role":"user","content":[{image_block}]}}"#)), "{sent}");
    assert!(sent.contains(&result), "{sent}");

    Ok(())
}
