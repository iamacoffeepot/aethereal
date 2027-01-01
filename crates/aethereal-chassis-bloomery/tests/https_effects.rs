//! A program's HTTPS effect over the native host's TLS (ADR-0064, ADR-0066, ADR-0067): a module run by the driver, its
//! effect dialing a loopback server of the test's own, which the client trusts beside the platform's roots.
#![allow(clippy::disallowed_methods, reason = "a test reads the bundle it runs, outside the engine")]

use aethereal_actor::Answered;
use aethereal_bloomery_effects::https::{HttpsAuthError, HttpsEffects, HttpsError, HttpsOutcome};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, ErasedRef, GetHead, HeadIs, Journal,
    JournalSettings, ReadArtifact, ReadEntries, Seq,
};
use aethereal_bloomery_program::{Call, Called, Driver, DriverSettings, ProgramRef};
use aethereal_chassis_bloomery::host::{NativeDriver, NativeJournal};
use aethereal_chassis_headless::served::{
    Authority, Dates, Peering, ProtocolVersion, Roots, Server, listening, request_head, run,
};
use aethereal_chassis_headless::{Headless, SecretsBootSettings, TlsBootSettings};
use aethereal_data::{Budget, from_bytes, text, to_bytes};
use aethereal_guest_program::{HttpsProbe, Probe, Probed};
use aethereal_http::{Http, HttpSettings};
use aethereal_secrets::Secrets;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tcp::Tcp;
use aethereal_tls::{Tls, TlsSettings};
use std::fs;

/// The secret the loopback server is reached with.
const LOOPBACK_SECRET: &[u8] = b"sk-loopback-0123456789";

/// An engine whose reads hold the head of a response to a client of `http`.
fn engine(http: &HttpSettings) -> EngineSettings {
    EngineSettings { read_limit: http.most_read_bytes().try_into().unwrap_or(u32::MAX), ..EngineSettings::default() }
}

/// The bundle of programs the build script built, as its `.wasm` bytes.
fn bundle_wasm() -> Vec<u8> {
    let Ok(wasm) = fs::read(env!("AETHEREAL_GUEST_PROGRAM")) else {
        panic!("the build script built the bundle");
    };

    wasm
}

/// Appends `batch` at the head as it is, which commits.
fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head: expect_head }) = harness.answer(asked)? else {
        panic!("the journal answers its head");
    };
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(appended) = harness.answer(asked)? else {
        panic!("the journal answers every append");
    };
    assert!(matches!(appended, Appended::Committed { .. }), "the batch commits, not {appended:?}");

    Ok(())
}

/// The plain bytes of every entry of the log, as the journal reads them back.
fn log_bytes(harness: &mut Harness<Headless>) -> Result<Vec<u8>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };

    Ok(harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default())
}

/// The plain bytes of the artifact `reference` names, as the journal keeps it on disk.
fn artifact_bytes(harness: &mut Harness<Headless>, reference: ErasedRef) -> Result<Vec<u8>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
        panic!("the journal keeps the artifact");
    };

    Ok(harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default())
}

/// Whether `haystack` holds `needle` anywhere.
fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

#[test]
fn a_wasm_program_fetches_over_https_with_a_secret_it_never_sees_and_none_out_of_its_scope() -> Result<(), Unheard> {
    // Catches the whole path of a program's HTTPS effect broken anywhere between a real module and a real TLS 1.3
    // server: a request the module asks that the driver does not relay, or the handler does not dial over TLS; a
    // secret the host's store lends that never reaches the header; a server's echo of the secret handed back to the
    // module unscrubbed, and so committed to the journal; a second effect of the same run that never resumes it; and a
    // secret scoped to another host sent to this one, or the refused request half written.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("program", &authority);
    let (listener, port) = listening();
    let secrets = SecretsBootSettings {
        external: vec![
            roots.external("local/api-key", LOOPBACK_SECRET, format!("https:localhost:{port}")),
            roots.external("anthropic/api-key", b"sk-ant-elsewhere-0123", String::from("https:api.anthropic.com")),
        ],
        ..SecretsBootSettings::default()
    };
    let journal = JournalSettings {
        root: roots.beside("journal"),
        most_artifact_bytes: 1 << 24,
        most_batch_events: 64,
        most_read_entries: 64,
        ..JournalSettings::default()
    };
    let driver = DriverSettings { most_concurrent_runs: 2, memory_limit_bytes: 16 << 20, ..DriverSettings::default() };
    let http = HttpSettings::default();
    let tls = TlsBootSettings { limits: TlsSettings::default(), extra_roots: Some(roots.path()) };
    let program = Headless::program()
        .with_engine(engine(&http))
        .root::<Tcp>()
        .root_with::<Tls>(tls)
        .root_with::<Http>(http)
        .root_with::<Secrets>(secrets)
        .root_by::<NativeJournal>(journal)
        .root_by::<NativeDriver>(driver)
        .root::<HttpsEffects>();
    let mut harness = Harness::of(program)?;
    let probe = Probe { port, secrets: vec![text!("local/api-key"), text!("anthropic/api-key")] };
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(bundle_wasm()))?;
    let input = batch.stage(&probe)?;
    batch.event(&probe, Cause::Seed)?;
    commit(&mut harness, &batch)?;

    let driver = harness.root::<Driver>();
    let program = ProgramRef::of::<HttpsProbe>(bundle);
    let called = harness.ask(driver, &Call { program, input: input.erase(), cause: Cause::Seed })?;
    let mut lent = Server::shaken(&mut harness, &listener, authority.serving("localhost", Dates::Current));
    assert_eq!(lent.session.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    let head = request_head(&mut harness, &mut lent);
    assert!(head.starts_with(&format!("GET /v1/messages HTTP/1.1\r\nhost: localhost:{port}\r\n")), "{head}");
    assert!(head.ends_with("\r\nauthorization: Bearer sk-loopback-0123456789\r\n\r\n"), "{head}");
    let echoed = b"{\"error\":\"invalid x-api-key: sk-loopback-0123456789\"}";
    let mut response = format!("HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n", echoed.len()).into_bytes();
    response.extend_from_slice(echoed);
    lent.send(&response);

    let mut refused = Server::shaken(&mut harness, &listener, authority.serving("localhost", Dates::Current));
    let Answered::Yes(Called::Transition { result, .. }) = harness.answer(called)? else {
        panic!("the run finishes");
    };
    let hung_up = run(&mut harness, &mut refused, |_, server| !matches!(server.peering, Peering::Talking));
    assert!(hung_up, "the refused request's connection is hung up");
    assert!(refused.plain.is_empty(), "nothing of the refused request was sent");

    let artifact = artifact_bytes(&mut harness, result)?;
    let Ok(Probed { outcomes }) = from_bytes::<Probed>(&artifact, &mut Budget::new(1 << 16)) else {
        panic!("the result reads");
    };
    let [HttpsOutcome::Ok(reply), denied] = outcomes.as_slice() else {
        panic!("the first fetch is answered, and there are two: {outcomes:?}");
    };
    assert_eq!(reply.status, 401);
    assert_eq!(reply.body, b"{\"error\":\"invalid x-api-key: [REDACTED]\"}");
    assert_eq!(denied, &HttpsOutcome::Err(HttpsError::Auth(HttpsAuthError::ScopeDenied)));
    let log = log_bytes(&mut harness)?;
    assert!(holds(&artifact, b"[REDACTED]"), "the journal keeps the scrubbed body");
    assert!(!holds(&artifact, LOOPBACK_SECRET), "the journal's artifact holds no secret");
    assert!(!holds(&log, LOOPBACK_SECRET), "the journal's log holds no secret");

    Ok(())
}
