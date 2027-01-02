//! The handler on a bare engine beside the journal and the driver, its effects asked by programs the driver runs on a
//! native executor, and its connections carried over wires whose server the test plays with scripted records, as the
//! HTTP client's tests carry them (ADR-0036, ADR-0064, ADR-0066).

mod bench;
mod driving;

use super::{HttpsEffects, HttpsEffectsConfig};
use crate::driving::{add_driver, fault, result, run, settle};
use crate::https::{
    HttpsAuth, HttpsAuthError, HttpsError, HttpsHeader, HttpsMethod, HttpsOutcome, HttpsReply, HttpsRequest,
};
use aethereal_actor::{ActorRef, Answered, Services, Unanswered};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Journal, JournalConfig, Seq, Vault};
use aethereal_bloomery_program::{EffectCall, EffectHandler, FaultReason, HandleEffect};
use aethereal_data::{Kind, KindId, Str, text, to_bytes};
use aethereal_http::HOST_NAME_BYTES;
use aethereal_secrets::SecretStore;
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_tls::TlsFailure;
use aethereal_tls::scripted::{Record, Served, WireWriting};
use bench::{SECRET, store};
use driving::{Fetch, Mislabel, PROGRAMS};
use std::sync::Arc;

/// A rig running the journal, the driver over the [`Replaying`](crate::driving::Replaying) executor, and the handler
/// beside `Http` and `Tls`, its host serving a store that keeps [`SECRET`] as `anthropic/api-key` for `example.test`,
/// recording its jobs.
fn rig() -> Result<(Harness<Bench>, ActorRef<HttpsEffects>), Unheard> {
    let secrets: Arc<dyn SecretStore> = Arc::new(store(SECRET, &["https:example.test"]));
    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let services = Services::none().with::<dyn SecretStore>(secrets).with::<dyn Vault>(vault);
    let mut harness = bench::harness(services)?;
    let journal = JournalConfig { most_artifact_bytes: 1 << 16, most_batch_events: 64, most_read_entries: 64 };
    harness.add_root::<Journal>(&(), journal)?;
    add_driver(&mut harness, &PROGRAMS)?;
    harness.add_root::<HttpsEffects>(&(), HttpsEffectsConfig)?;
    Steps::engine(harness.host()).record_jobs();
    settle(&mut harness);
    let effects = harness.root::<HttpsEffects>();

    Ok((harness, effects))
}

/// A `GET` of `path` on `example.test`.
fn get(path: &'static str) -> HttpsRequest {
    HttpsRequest::new(HttpsMethod::Get, text!("example.test"), Str::from_static(path))
}

/// Asks for a run of [`Fetch`] on `request`, as a program asks the effect, and answers with the request's position.
fn ask(harness: &mut Harness<Bench>, request: &HttpsRequest) -> Result<Seq, Unheard> {
    run::<Fetch>(harness, &PROGRAMS, request)
}

/// What the run the request at `request` asked for came to: the outcome its result holds, read back from the journal.
fn outcome(harness: &mut Harness<Bench>, request: Seq) -> Result<HttpsOutcome, Unheard> {
    result::<HttpsOutcome>(harness, request)
}

/// Answers the next dial `Tls` asks of the outside with the wire keyed `key`, and answers with its server and what was
/// dialed, its host and port.
fn carry(harness: &mut Harness<Bench>, key: u64) -> Result<(Served, (String, u16)), Unheard> {
    let (served, dial) = Served::accept(harness, key)?;
    harness.settle();

    Ok((served, (dial.host.to_string(), dial.port)))
}

/// The plaintext written to `served` since last read, the engine settled first, across a job.
fn plaintext(harness: &mut Harness<Bench>, served: &mut Served) -> Result<String, Unheard> {
    settle(harness);
    let sent = served.plaintext(harness)?;

    Ok(String::from_utf8_lossy(&sent).into_owned())
}

/// Delivers `records` from `served`, and settles, across a job.
fn deliver(harness: &mut Harness<Bench>, served: &Served, records: &[Record]) -> Result<(), Unheard> {
    served.deliver(harness, records)?;
    settle(harness);

    Ok(())
}

#[test]
fn a_request_that_would_not_write_is_answered_invalid_and_nothing_is_dialed() -> Result<(), Unheard> {
    // Catches a request dialed before it is checked, so a server is reached, and a connection opened, for a request
    // that is never sent; a header the client writes itself or a target it cannot passed on unchecked; and a secret's
    // name or a host past its bound taken as some other failure.
    let (mut harness, _) = rig()?;
    let long_host = Str::from_owned("h".repeat(HOST_NAME_BYTES + 1));
    let unwritable = [
        get("/v1").with_header(HttpsHeader::new(text!("content-length"), text!("0"))),
        get("v1"),
        get("/v1").with_auth(HttpsAuth::bearer(text!("not a name"))),
        get("/v1").with_auth(HttpsAuth::basic(text!("bot:admin"), text!("anthropic/api-key"))),
        HttpsRequest { host: long_host, ..get("/v1") },
    ];

    for request in &unwritable {
        let asked = ask(&mut harness, request)?;
        let outcome = outcome(&mut harness, asked)?;
        assert!(matches!(outcome, HttpsOutcome::Err(HttpsError::InvalidRequest { .. })), "{request:?}: {outcome:?}");
    }
    assert_eq!(harness.rest(), Vec::new(), "nothing was dialed");

    Ok(())
}

#[test]
fn effects_at_once_are_each_fetched_over_tls_on_a_connection_of_their_own_and_answered_their_own() -> Result<(), Unheard>
{
    // Catches an effect dialed in the clear or at another port; two effects' answers crossed, or one lost, when their
    // responses come in another order than they were asked; a secret not sent, sent with the wrong request, or handed
    // back unscrubbed; and a connection left open once its one request is answered.
    let (mut harness, _) = rig()?;
    let signed = get("/signed").with_auth(HttpsAuth::bearer(text!("anthropic/api-key")));
    let plain = get("/plain").at_port(8443).with_header(HttpsHeader::new(text!("accept"), text!("text/plain")));
    let signed_asked = ask(&mut harness, &signed)?;
    let (mut signed_server, signed_dial) = carry(&mut harness, 0)?;
    let plain_asked = ask(&mut harness, &plain)?;
    let (mut plain_server, plain_dial) = carry(&mut harness, 1)?;
    assert_eq!(signed_dial, (String::from("example.test"), 443));
    assert_eq!(plain_dial, (String::from("example.test"), 8443));
    for served in [&signed_server, &plain_server] {
        served.shake(&mut harness)?;
        settle(&mut harness);
    }

    let signed_head = plaintext(&mut harness, &mut signed_server)?;
    let plain_head = plaintext(&mut harness, &mut plain_server)?;
    assert!(signed_head.starts_with("GET /signed HTTP/1.1\r\nhost: example.test\r\n"), "{signed_head}");
    assert!(signed_head.ends_with("\r\nauthorization: Bearer sk-ant/test+key=42\r\n\r\n"), "{signed_head}");
    assert!(
        plain_head.starts_with("GET /plain HTTP/1.1\r\nhost: example.test:8443\r\naccept: text/plain\r\n"),
        "{plain_head}"
    );
    assert!(!plain_head.contains("authorization"), "{plain_head}");
    let echoed = "bad key sk-ant/test+key=42";
    let signed_response = format!("HTTP/1.1 401 Unauthorized\r\ncontent-length: {}\r\n\r\n{echoed}", echoed.len());
    deliver(
        &mut harness,
        &plain_server,
        &[Record::Data(b"HTTP/1.1 200 OK\r\nX-Kind: plain\r\ncontent-length: 5\r\n\r\nplain".to_vec())],
    )?;
    deliver(&mut harness, &signed_server, &[Record::Data(signed_response.into_bytes())])?;

    let plain_header = HttpsHeader::new(text!("x-kind"), text!("plain"));
    let length = HttpsHeader::new(text!("content-length"), text!("5"));
    let plain_reply = HttpsReply { status: 200, headers: vec![plain_header, length], body: b"plain".to_vec() };
    assert_eq!(outcome(&mut harness, plain_asked)?, HttpsOutcome::Ok(plain_reply));
    let HttpsOutcome::Ok(signed_reply) = outcome(&mut harness, signed_asked)? else {
        panic!("the signed request was answered");
    };
    assert_eq!((signed_reply.status, signed_reply.body), (401, b"bad key [REDACTED]".to_vec()));
    for served in [signed_server, plain_server] {
        assert_eq!(harness.state(served.wire)?.writing(), WireWriting::Shut, "the connection was hung up");
    }

    Ok(())
}

#[test]
fn an_effect_the_handler_cannot_serve_is_answered_with_why() -> Result<(), Unheard> {
    // Catches a call of another kind's key, relayed for the HTTPS request's id, served as an HTTPS request; a
    // handshake that failed or a secret the store refuses for the server dialed answered as some other failure, or not
    // answered at all, leaving the run suspended.
    let (mut harness, _) = rig()?;
    let mislabeled = run::<Mislabel>(&mut harness, &PROGRAMS, &get("/v1"))?;
    let refused = fault(&mut harness, mislabeled)?;
    assert_eq!(refused.reason, FaultReason::DisallowedEffect, "{}", refused.detail);
    assert_eq!(harness.rest(), Vec::new(), "nothing was dialed");

    let rejected = ask(&mut harness, &get("/v1"))?;
    let (served, _) = carry(&mut harness, 0)?;
    deliver(&mut harness, &served, &[Record::Reject(TlsFailure::CertificateRejected)])?;
    let outcome_rejected = outcome(&mut harness, rejected)?;
    assert!(matches!(outcome_rejected, HttpsOutcome::Err(HttpsError::Unreached { .. })), "{outcome_rejected:?}");

    let elsewhere = HttpsRequest { host: text!("elsewhere.test"), ..get("/v1") }
        .with_auth(HttpsAuth::bearer(text!("anthropic/api-key")));
    let denied = ask(&mut harness, &elsewhere)?;
    let (mut served, _) = carry(&mut harness, 1)?;
    served.shake(&mut harness)?;
    settle(&mut harness);
    assert_eq!(outcome(&mut harness, denied)?, HttpsOutcome::Err(HttpsError::Auth(HttpsAuthError::ScopeDenied)));
    assert_eq!(plaintext(&mut harness, &mut served)?, "", "nothing of the request was sent");

    Ok(())
}

#[test]
fn an_effect_mailed_by_any_but_the_driver_is_refused_and_nothing_is_dialed() -> Result<(), Unheard> {
    // Catches a handler that serves whoever mails it an effect, so an actor that is not the driver, or a guest that
    // names its type, has the host's secret sent to a server of its choosing without any program asking.
    let (mut harness, effects) = rig()?;
    let request = get("/v1").with_auth(HttpsAuth::bearer(text!("anthropic/api-key")));
    let call =
        EffectCall { kind_key: HttpsRequest::KEY, kind_id: KindId::of::<HttpsRequest>(), payload: to_bytes(&request)? };
    let effect = HandleEffect { call: harness.put(to_bytes(&call)?)? };

    // The handler as the driver holds it, by the protocol it registered: an `ActorRef` of its type does not build.
    let asked = harness.ask(effects.protocol::<EffectHandler>(), &effect)?;

    assert_eq!(harness.answer(asked)?, Answered::No(Unanswered::Unreadable));
    settle(&mut harness);
    assert_eq!(harness.rest(), Vec::new(), "nothing was dialed");

    Ok(())
}
