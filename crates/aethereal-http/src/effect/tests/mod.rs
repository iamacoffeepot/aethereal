//! The handler on a bare engine beside the journal and the driver, its effects asked by programs the driver runs on a
//! native executor, and its connections carried over wires whose server the test plays with scripted records, as the
//! client's tests carry them (ADR-0036, ADR-0064, ADR-0066).

mod driving;

use super::{HttpsEffects, HttpsEffectsConfig};
use crate::HOST_NAME_BYTES;
use crate::client::tests::{PEER, Rig, Runs, SECRET, keyed, store};
use aethereal_actor::{ActorRef, Answered, Services, Unanswered};
use aethereal_data::{Budget, Kind, KindId, Plain, Str, from_bytes, to_bytes};
use aethereal_journal::memory::Memory;
use aethereal_journal::{
    Append, Appended, ArtifactRead, Batch, Cause, EntriesRead, Entry, Journal, JournalConfig, ReadArtifact,
    ReadEntries, Seq, Vault,
};
use aethereal_program::{
    Driver, DriverSettings, EffectCall, EffectHandler, Executor, Fault, FaultReason, HandleEffect, HttpsAuth,
    HttpsAuthError, HttpsError, HttpsHeader, HttpsMethod, HttpsOutcome, HttpsReply, HttpsRequest, Program, Transition,
    unpack,
};
use aethereal_secrets::SecretStore;
use aethereal_substrate::harness::{Jobbed, Requested, Steps, Unheard};
use aethereal_tcp::Connect as TcpConnect;
use aethereal_tls::scripted::{Deliver, Record, Wire, WireConfig, WireWriting};
use aethereal_tls::{Carried, TlsFailure};
use driving::{Fetch, Mislabel, Replaying, bundle};
use std::sync::Arc;

/// A rig running the journal, the driver over the [`Replaying`] executor, and the handler beside `Http` and `Tls`, its
/// host serving a store that keeps [`SECRET`] as `anthropic/api-key` for `example.test`, recording its jobs.
fn rig() -> Result<(Rig, ActorRef<HttpsEffects>), Unheard> {
    let secrets: Arc<dyn SecretStore> = Arc::new(store(SECRET, &["https:example.test"]));
    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let executor: Arc<dyn Executor> = Arc::new(Replaying);
    let services =
        Services::none().with::<dyn SecretStore>(secrets).with::<dyn Vault>(vault).with::<dyn Executor>(executor);
    let mut rig = Rig::of(Runs::Tls, services)?;
    let journal = JournalConfig { most_artifact_bytes: 1 << 16, most_batch_events: 64, most_read_entries: 64 };
    let Ok(driver) = DriverSettings::default().config() else {
        panic!("the default settings fit a driver");
    };
    rig.harness.add_root::<Journal>(&(), journal)?;
    rig.harness.add_root::<Driver>(&(), driver)?;
    rig.harness.add_root::<HttpsEffects>(&(), HttpsEffectsConfig)?;
    Steps::engine(rig.harness.host()).record_jobs();
    settle(&mut rig);
    let effects = rig.harness.root::<HttpsEffects>();

    Ok((rig, effects))
}

/// A `GET` of `path` on `example.test`.
fn get(path: &str) -> HttpsRequest {
    HttpsRequest::new(HttpsMethod::Get, Str::copy_str("example.test"), Str::copy_str(path))
}

/// Settles the engine until no step hands out a job: so each job run inline, and all that follows from its answer,
/// has run.
fn settle(rig: &mut Rig) {
    loop {
        rig.harness.settle();
        let started = Steps::engine(rig.harness.host())
            .take_jobbed()
            .into_iter()
            .any(|jobbed| matches!(jobbed, Jobbed::Started { .. }));
        if !started {
            return;
        }
    }
}

/// Every entry of the log.
fn log(rig: &mut Rig) -> Result<Vec<Entry>, Unheard> {
    let journal = rig.harness.root::<Journal>();
    let asked = rig.harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = rig.harness.answer(asked)? else {
        panic!("the journal reads its log");
    };
    let bytes = rig.harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?)
}

/// Commits a request to run `P` on `request`, beside the tests' bundle, and answers with the request's position.
fn run<P: Program<Input = HttpsRequest>>(rig: &mut Rig, request: &HttpsRequest) -> Result<Seq, Unheard> {
    let mut batch = Batch::new();
    let staged = batch.stage(&bundle()).and_then(|bundle| Ok((bundle, batch.stage(request)?)));
    let Ok((bundle, input)) = staged else {
        panic!("the bundle and the request stage");
    };
    assert_eq!(batch.event(&aethereal_program::Requested::for_program::<P>(bundle, input), Cause::Seed), Ok(()));
    let expect_head = log(rig)?.last().map_or(Seq::ZERO, |entry| entry.seq);
    let batch = rig.harness.put(to_bytes(&batch)?)?;
    let journal = rig.harness.root::<Journal>();
    let asked = rig.harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(Appended::Committed { .. }) = rig.harness.answer(asked)? else {
        panic!("the request commits");
    };

    Ok(log(rig)?.last().map_or(Seq::ZERO, |entry| entry.seq))
}

/// Asks for a run of [`Fetch`] on `request`, as a program asks the effect, and answers with the request's position.
fn ask(rig: &mut Rig, request: &HttpsRequest) -> Result<Seq, Unheard> {
    run::<Fetch>(rig, request)
}

/// The event of `K` the request at `request` caused, once every run has settled.
fn caused<K: Kind + Plain>(rig: &mut Rig, request: Seq) -> Result<Option<K>, Unheard> {
    settle(rig);
    let caused = log(rig)?
        .into_iter()
        .find(|entry| entry.kind_key == K::KEY && entry.cause == Cause::Entry(request))
        .map(|entry| from_bytes::<K>(&entry.payload, &mut Budget::new(1 << 16)))
        .transpose()?;

    Ok(caused)
}

/// What the run the request at `request` asked for came to: the outcome its result holds, read back from the journal.
fn outcome(rig: &mut Rig, request: Seq) -> Result<HttpsOutcome, Unheard> {
    let Some(transition) = caused::<Transition>(rig, request)? else {
        panic!("the run made its result");
    };
    let journal = rig.harness.root::<Journal>();
    let asked = rig.harness.ask(journal, &ReadArtifact { digest: transition.result.digest() })?;
    let Answered::Yes(ArtifactRead::Found { kind_key, payload, .. }) = rig.harness.answer(asked)? else {
        panic!("the journal keeps the run's result");
    };
    assert_eq!(kind_key, HttpsOutcome::KEY);
    let bytes = rig.harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(unpack::<HttpsOutcome>(&bytes)?)
}

/// Why the run the request at `request` asked for failed.
fn fault(rig: &mut Rig, request: Seq) -> Result<Fault, Unheard> {
    let Some(fault) = caused::<Fault>(rig, request)? else {
        panic!("the run failed");
    };

    Ok(fault)
}

/// Answers the next dial `Tls` asks of the outside with the wire keyed `key`, and answers with the wire and the server
/// dialed, its host and port.
fn carry(rig: &mut Rig, key: u64) -> Result<(ActorRef<Wire>, (String, u16)), Unheard> {
    let dial: Requested<TcpConnect> = rig.harness.asked()?;
    let dialed = (dial.request.host.to_string(), dial.request.port);
    rig.harness.add_root::<Wire>(&key, WireConfig)?;
    let wire = keyed(&mut rig.harness, key);
    rig.harness.reply(dial, &Carried { transport: Wire::transport(wire), peer: PEER })?;
    rig.harness.settle();

    Ok((wire, dialed))
}

/// Every record written to `wire` so far, the engine settled first, across a job.
fn records(rig: &mut Rig, wire: ActorRef<Wire>) -> Result<Vec<Record>, Unheard> {
    settle(rig);
    let written = rig.harness.state(wire)?.written().to_vec();

    Ok(Record::decode_all(&written).unwrap_or_else(|_| panic!("whole records were written")))
}

/// The plaintext written to `wire` so far: what its records of data carry.
fn plaintext(rig: &mut Rig, wire: ActorRef<Wire>) -> Result<String, Unheard> {
    let sent: Vec<u8> = records(rig, wire)?
        .into_iter()
        .flat_map(|record| match record {
            Record::Data(bytes) => bytes,
            _ => Vec::new(),
        })
        .collect();

    Ok(String::from_utf8_lossy(&sent).into_owned())
}

/// Delivers `records` over `wire`, and settles, across a job.
fn deliver(rig: &mut Rig, wire: ActorRef<Wire>, records: &[Record]) -> Result<(), Unheard> {
    let bytes = rig.harness.put(Record::encode_all(records))?;
    rig.harness.tell(wire, &Deliver { bytes })?;
    settle(rig);

    Ok(())
}

#[test]
fn a_request_that_would_not_write_is_answered_invalid_and_nothing_is_dialed() -> Result<(), Unheard> {
    // Catches a request dialed before it is checked, so a server is reached, and a connection opened, for a request
    // that is never sent; a header the client writes itself or a target it cannot passed on unchecked; and a secret's
    // name or a host past its bound taken as some other failure.
    let (mut rig, _) = rig()?;
    let long_host = Str::copy_str(&"h".repeat(HOST_NAME_BYTES + 1));
    let unwritable = [
        get("/v1").with_header(HttpsHeader::new(Str::copy_str("content-length"), Str::copy_str("0"))),
        get("v1"),
        get("/v1").with_auth(HttpsAuth::bearer(Str::copy_str("not a name"))),
        get("/v1").with_auth(HttpsAuth::basic(Str::copy_str("bot:admin"), Str::copy_str("anthropic/api-key"))),
        HttpsRequest { host: long_host, ..get("/v1") },
    ];

    for request in &unwritable {
        let asked = ask(&mut rig, request)?;
        let outcome = outcome(&mut rig, asked)?;
        assert!(matches!(outcome, HttpsOutcome::Err(HttpsError::InvalidRequest { .. })), "{request:?}: {outcome:?}");
    }
    assert_eq!(rig.harness.rest(), Vec::new(), "nothing was dialed");

    Ok(())
}

#[test]
fn effects_at_once_are_each_fetched_over_tls_on_a_connection_of_their_own_and_answered_their_own() -> Result<(), Unheard>
{
    // Catches an effect dialed in the clear or at another port; two effects' answers crossed, or one lost, when their
    // responses come in another order than they were asked; a secret not sent, sent with the wrong request, or handed
    // back unscrubbed; and a connection left open once its one request is answered.
    let (mut rig, _) = rig()?;
    let signed = get("/signed").with_auth(HttpsAuth::bearer(Str::copy_str("anthropic/api-key")));
    let plain =
        get("/plain").at_port(8443).with_header(HttpsHeader::new(Str::copy_str("accept"), Str::copy_str("text/plain")));
    let signed_asked = ask(&mut rig, &signed)?;
    let (signed_wire, signed_dial) = carry(&mut rig, 0)?;
    let plain_asked = ask(&mut rig, &plain)?;
    let (plain_wire, plain_dial) = carry(&mut rig, 1)?;
    assert_eq!(signed_dial, (String::from("example.test"), 443));
    assert_eq!(plain_dial, (String::from("example.test"), 8443));
    for wire in [signed_wire, plain_wire] {
        deliver(&mut rig, wire, &[Record::ServerDone { alpn: String::from("http/1.1") }])?;
    }

    let signed_head = plaintext(&mut rig, signed_wire)?;
    let plain_head = plaintext(&mut rig, plain_wire)?;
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
        &mut rig,
        plain_wire,
        &[Record::Data(b"HTTP/1.1 200 OK\r\nX-Kind: plain\r\ncontent-length: 5\r\n\r\nplain".to_vec())],
    )?;
    deliver(&mut rig, signed_wire, &[Record::Data(signed_response.into_bytes())])?;

    let plain_header = HttpsHeader::new(Str::copy_str("x-kind"), Str::copy_str("plain"));
    let length = HttpsHeader::new(Str::copy_str("content-length"), Str::copy_str("5"));
    let plain_reply = HttpsReply { status: 200, headers: vec![plain_header, length], body: b"plain".to_vec() };
    assert_eq!(outcome(&mut rig, plain_asked)?, HttpsOutcome::Ok(plain_reply));
    let HttpsOutcome::Ok(signed_reply) = outcome(&mut rig, signed_asked)? else {
        panic!("the signed request was answered");
    };
    assert_eq!((signed_reply.status, signed_reply.body), (401, b"bad key [REDACTED]".to_vec()));
    for wire in [signed_wire, plain_wire] {
        assert_eq!(rig.harness.state(wire)?.writing(), WireWriting::Shut, "the connection was hung up");
    }

    Ok(())
}

#[test]
fn an_effect_the_handler_cannot_serve_is_answered_with_why() -> Result<(), Unheard> {
    // Catches a call of another kind's key, relayed for the HTTPS request's id, served as an HTTPS request; a
    // handshake that failed or a secret the store refuses for the server dialed answered as some other failure, or not
    // answered at all, leaving the run suspended.
    let (mut rig, _) = rig()?;
    let mislabeled = run::<Mislabel>(&mut rig, &get("/v1"))?;
    let refused = fault(&mut rig, mislabeled)?;
    assert_eq!(refused.reason, FaultReason::DisallowedEffect, "{}", refused.detail);
    assert_eq!(rig.harness.rest(), Vec::new(), "nothing was dialed");

    let rejected = ask(&mut rig, &get("/v1"))?;
    let (wire, _) = carry(&mut rig, 0)?;
    deliver(&mut rig, wire, &[Record::Reject(TlsFailure::CertificateRejected)])?;
    let outcome_rejected = outcome(&mut rig, rejected)?;
    assert!(matches!(outcome_rejected, HttpsOutcome::Err(HttpsError::Unreached { .. })), "{outcome_rejected:?}");

    let elsewhere = HttpsRequest { host: Str::copy_str("elsewhere.test"), ..get("/v1") }
        .with_auth(HttpsAuth::bearer(Str::copy_str("anthropic/api-key")));
    let denied = ask(&mut rig, &elsewhere)?;
    let (wire, _) = carry(&mut rig, 1)?;
    deliver(&mut rig, wire, &[Record::ServerDone { alpn: String::from("http/1.1") }])?;
    assert_eq!(outcome(&mut rig, denied)?, HttpsOutcome::Err(HttpsError::Auth(HttpsAuthError::ScopeDenied)));
    assert_eq!(plaintext(&mut rig, wire)?, "", "nothing of the request was sent");

    Ok(())
}

#[test]
fn an_effect_mailed_by_any_but_the_driver_is_refused_and_nothing_is_dialed() -> Result<(), Unheard> {
    // Catches a handler that serves whoever mails it an effect, so an actor that is not the driver, or a guest that
    // names its type, has the host's secret sent to a server of its choosing without any program asking.
    let (mut rig, effects) = rig()?;
    let request = get("/v1").with_auth(HttpsAuth::bearer(Str::copy_str("anthropic/api-key")));
    let call =
        EffectCall { kind_key: HttpsRequest::KEY, kind_id: KindId::of::<HttpsRequest>(), payload: to_bytes(&request)? };
    let effect = HandleEffect { call: rig.harness.put(to_bytes(&call)?)? };

    // The handler as the driver holds it, by the protocol it registered: an `ActorRef` of its type does not build.
    let asked = rig.harness.ask(effects.protocol::<EffectHandler>(), &effect)?;

    assert_eq!(rig.harness.answer(asked)?, Answered::No(Unanswered::Unreadable));
    settle(&mut rig);
    assert_eq!(rig.harness.rest(), Vec::new(), "nothing was dialed");

    Ok(())
}
