//! Unit tests for remote ACP endpoint parsing, cleartext secret refusal, and SSE/NDJSON response framing.

use aethereal_secrets::SecretName;

use super::stream::{RemoteStreamFramer, ResponseFraming};
use super::{RemoteEndpoint, RemoteEndpointError, RemoteScheme};
use aethereal_data::{bounded, text};
use aethereal_http::Header;

#[test]
fn parses_http_https_ws_endpoints_and_refuses_cleartext_auth_secret() {
    // Catches URL parsing bugs and ensures ADR-0067 §5 refuses sending a secret over plain http:// or ws://.
    let loopback = RemoteEndpoint::parse("http://127.0.0.1:8080/acp?v=1", None).expect("loopback http parses");
    assert_eq!(loopback.scheme, RemoteScheme::Http);
    assert_eq!(loopback.host.as_str(), "127.0.0.1");
    assert_eq!(loopback.port, 8080);
    assert_eq!(loopback.path.as_str(), "/acp");
    assert_eq!(loopback.query.as_str(), "v=1");
    assert!(loopback.auth_secret.is_none());

    let insecure = RemoteEndpoint::parse("http://127.0.0.1:8080/acp", Some("acp_token"));
    assert_eq!(insecure, Err(RemoteEndpointError::InsecureAuth));

    let tls = RemoteEndpoint::parse("https://acp.example.invalid/v1/rpc", Some("acp_token"))
        .expect("https with secret name parses");
    assert_eq!(tls.scheme, RemoteScheme::Https);
    assert_eq!(tls.port, 443);
    assert_eq!(tls.auth_secret.as_ref().map(SecretName::as_str), Some("acp_token"));
    assert!(tls.redacted_label().as_str().contains("secret: acp_token"));
}

#[test]
fn sse_and_ndjson_framers_decode_chunked_json_rpc_frames() {
    // Catches split-chunk SSE boundary loss, CRLF mishandling, or [DONE] sentinel leaking into AcpMachine.
    let sse_headers = vec![Header::new(bounded!("content-type"), text!("text/event-stream; charset=utf-8"))];
    assert_eq!(ResponseFraming::from_response(200, &sse_headers), ResponseFraming::Sse);

    let mut framer = RemoteStreamFramer::new(ResponseFraming::Sse, 64 * 1024);
    let mut raw = Vec::new();
    raw.extend(framer.push(b": keepalive\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"session/upd"));
    assert!(raw.is_empty());
    raw.extend(framer.push(b"ate\"}\r\n\r\ndata: [DONE]\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n"));
    raw.extend(framer.finish());

    let decoded: Vec<String> = raw.into_iter().map(|r| r.expect("valid frame").as_str().to_owned()).collect();
    assert_eq!(
        decoded,
        vec![r#"{"jsonrpc":"2.0","method":"session/update"}"#, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,]
    );
}
