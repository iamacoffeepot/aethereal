//! Fetches over the scripted Smart HTTP server: Git's own pack of two commits landed in the journal, and the ways a
//! fetch fails or retries.

use super::{Rig, Server, advertisement, oid, side_band, target};
use crate::git::pack::fixture::OFS_PACK;
use crate::git::pack::{PackLimits, decode_pack, import_pack_history};
use crate::git::remote::root::Running;
use crate::git::remote::{FetchGit, FetchRun, FetchedGit, GitRemoteConfig, GitRemoteError, Naming, RemoteTarget};
use crate::git::wire::{
    Service, UploadCapabilities, UploadPackRequest, encode_upload_pack_request, write_flush, write_pkt_line,
};
use crate::git::{GitNames, NamedCommit};
use crate::{BlobRead, Commit, CommitRead, MemoryStore, Tree, TreeRead};
use aethereal_actor::Answered;
use aethereal_bloomery_journal::harness::{artifact, head, log};
use aethereal_bloomery_journal::{Appended, Batch, Blob, Cause, Head, HeadBinding, Heads, Ref, Seq, Symbol};
use aethereal_data::{Str, bounded, to_bytes};
use aethereal_http::{Failure, Peer};
use aethereal_substrate::harness::Unheard;
use std::collections::BTreeMap;
use std::format;
use std::vec::Vec;

/// The commit the fixture's `main` names: `Second`, whose parent is `First`.
const SECOND: &str = "19be2e873665155650daef409035f429b945cdfa";
/// The head of commits the fetches move.
const MAIN: Symbol = Symbol::new("remotes/origin/main");
/// What the remote advertises: `HEAD` points to `main`, and it serves shallow fetches and multiplexes its answer.
const CAPABILITIES: &str =
    "multi_ack side-band-64k ofs-delta shallow no-progress symref=HEAD:refs/heads/main agent=git/2";

/// A fetch of the remote's `HEAD` into [`MAIN`].
fn fetch(rig: &mut Rig, reference: &'static str) -> Result<FetchGit, Unheard> {
    let names = rig.harness.put(to_bytes(&GitNames { commits: Vec::new() })?)?;

    Ok(FetchGit {
        remote: target(),
        reference: Str::from_static(reference),
        deepen: None,
        head: MAIN,
        cause: Cause::Seed,
        names,
        naming: Naming::New,
    })
}

/// What the remote advertises of `git-upload-pack`: `HEAD` and `main` at [`SECOND`].
fn upload_advertisement() -> Vec<u8> {
    advertisement(Service::UploadPack, &[(oid(SECOND), "HEAD"), (oid(SECOND), "refs/heads/main")], CAPABILITIES)
}

/// The remote's answer to a request of [`SECOND`]: no common commit, then Git's own pack multiplexed.
fn upload_result() -> Vec<u8> {
    let mut out = Vec::new();
    assert_eq!(write_pkt_line(&mut out, b"NAK\n"), Ok(()));
    out.extend(side_band(&OFS_PACK));

    out
}

/// Serves the advertisement of `git-upload-pack` on a connection the rig accepts, and answers with the server.
fn advertise(rig: &mut Rig) -> Result<Server, Unheard> {
    let mut server = rig.accept()?;
    let get = server.request(rig)?;
    assert_eq!(get.line, "GET /owner/repo.git/info/refs?service=git-upload-pack HTTP/1.1");
    assert_eq!(get.header("authorization"), Some("Bearer ghp_test-token+42"), "the secret is sent over TLS");
    server.respond(rig, Service::UploadPack.advertisement_content_type(), &upload_advertisement())?;

    Ok(server)
}

/// The fixture's history imported apart from the journal, the oracle a fetch is checked against.
fn imported() -> (MemoryStore, Ref<Commit>) {
    let Ok(pack) = decode_pack(&OFS_PACK, &PackLimits::default()) else {
        panic!("the fixture is a pack");
    };
    let mut store = MemoryStore::new();
    let Ok(history) = import_pack_history(&pack, oid(SECOND), &BTreeMap::new(), &mut store) else {
        panic!("the fixture's history imports");
    };

    (store, history.tip)
}

#[test]
fn a_fetch_lands_the_remote_history_in_the_journal_and_moves_the_head() -> Result<(), Unheard> {
    // Catches a fetch that follows `HEAD` as advertised rather than the ref it points to, asks for capabilities the
    // remote did not advertise or reads its multiplexed answer raw, sends the secret with neither request, and lands a
    // history the journal holds otherwise than the import writes it: a blob, tree, or parent commit left out, which
    // the append would refuse as dangling, or the head moved to another commit or left where it was.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let fetch = fetch(&mut rig, "HEAD")?;
    let asked = rig.harness.ask(rig.remote, &fetch)?;
    let mut server = advertise(&mut rig)?;

    let post = server.request(&mut rig)?;
    assert_eq!(post.line, "POST /owner/repo.git/git-upload-pack HTTP/1.1");
    assert_eq!(post.header("content-type"), Some("application/x-git-upload-pack-request"));
    assert_eq!(post.header("accept"), Some("application/x-git-upload-pack-result"));
    assert_eq!(post.header("authorization"), Some("Bearer ghp_test-token+42"));
    let capabilities = UploadCapabilities { side_band_64k: true, ofs_delta: true, no_progress: true };
    let wanted = UploadPackRequest { wants: Vec::from([oid(SECOND)]), haves: Vec::new(), deepen: None, capabilities };
    assert_eq!(Ok(post.body), encode_upload_pack_request(&wanted));
    server.respond(&mut rig, Service::UploadPack.result_content_type(), &upload_result())?;

    let (store, tip) = imported();
    let Answered::Yes(FetchedGit::Ok { git_oid, commit, journal_head, names }) = rig.harness.answer(asked)? else {
        panic!("the fetch lands");
    };
    assert_eq!((git_oid, commit), (oid(SECOND), tip));
    let log = log(&mut rig.harness)?;
    assert_eq!(log.last().map(|entry| (entry.seq, entry.cause)), Some((journal_head, Cause::Seed)));
    let mut heads = Heads::new();
    for entry in &log {
        assert_eq!(heads.apply(entry), Ok(()));
    }
    assert_eq!(heads.get(&Head::<Commit>::new(MAIN)), HeadBinding::Current(tip));

    // Every commit, tree, and blob of the history is kept as the import apart from the journal wrote it.
    let mut commits = Vec::from([tip]);
    let mut trees = Vec::new();
    while let Some(reference) = commits.pop() {
        let kept = artifact(&mut rig.harness, reference)?;
        assert_eq!(store.read_commit(reference).as_ref(), Ok(&kept));
        commits.extend(kept.parents.iter().copied());
        trees.push(kept.tree);
    }
    let GitNames { commits: named } = artifact(&mut rig.harness, names.expect("the commits read are named"))?;
    assert_eq!(named.len(), trees.len(), "each commit is named");
    assert!(named.contains(&NamedCommit { commit: tip, oid: oid(SECOND) }));
    while let Some(reference) = trees.pop() {
        let kept: Tree = artifact(&mut rig.harness, reference)?;
        assert_eq!(store.read_tree(reference).as_ref(), Ok(&kept));
        for node in kept.entries.values() {
            trees.extend(node.directory());
            if let Some(blob) = node.blob() {
                let bytes: Blob = artifact(&mut rig.harness, blob)?;
                assert_eq!(store.read_blob(blob), Ok(bytes));
            }
        }
    }
    let Ok(second) = store.read_commit(tip) else {
        panic!("the tip is imported");
    };
    assert_eq!((second.message.as_str(), second.parents.len()), ("Second\n", 1));

    Ok(())
}

#[test]
fn a_ref_the_remote_does_not_advertise_fails_before_any_pack_is_asked() -> Result<(), Unheard> {
    // Catches a fetch that asks for the zero name, or for whatever the remote's `HEAD` names, when the ref asked for is
    // missing, so the head moves to a commit nobody asked for.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let fetch = fetch(&mut rig, "refs/heads/gone")?;
    let asked = rig.harness.ask(rig.remote, &fetch)?;
    let mut server = advertise(&mut rig)?;

    let missing = FetchedGit::Err(GitRemoteError::RefNotFound { reference: Str::from_static("refs/heads/gone") });
    assert_eq!(rig.harness.answer(asked)?, Answered::Yes(missing));
    assert!(server.is_quiet(&mut rig)?, "no pack is asked for");
    assert_eq!(head(&mut rig.harness)?, Seq::ZERO, "nothing is appended");

    Ok(())
}

#[test]
fn a_secret_for_a_remote_not_over_tls_is_refused_before_anything_is_dialed() -> Result<(), Unheard> {
    // Catches a target whose secret would be sent in the clear, or a dial made for a request the client would refuse
    // to send, so the server learns of a fetch it was never to see.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let remote = RemoteTarget { peer: Peer::Tcp { host: bounded!("example.test"), port: 80 }, ..target() };

    let fetch = FetchGit { remote, ..fetch(&mut rig, "HEAD")? };
    let asked = rig.harness.ask(rig.remote, &fetch)?;

    assert_eq!(rig.harness.answer(asked)?, Answered::Yes(FetchedGit::Err(GitRemoteError::Http(Failure::Insecure))));
    assert!(rig.harness.state(rig.remote)?.running.is_empty(), "no run was stood up");
    assert_eq!(rig.harness.rest(), Vec::new(), "nothing was dialed");

    Ok(())
}

/// Serves a fetch of `HEAD` up to the point its run asks the journal's head, appends a batch of another head's then,
/// and answers with what the fetch came to and the head the other batch committed at.
fn raced(rig: &mut Rig) -> Result<(Answered<FetchedGit>, Seq), Unheard> {
    let fetch = fetch(rig, "HEAD")?;
    let asked = rig.harness.ask(rig.remote, &fetch)?;
    let mut server = advertise(rig)?;
    let _post = server.request(rig)?;
    server.send(rig, &Server::ok(Service::UploadPack.result_content_type(), &upload_result()))?;
    rig.step_until("the fetch asked the journal's head", awaits_head);

    let mut batch = Batch::new();
    let Ok(notes) = batch.stage(&Blob(b"notes".to_vec())) else {
        panic!("a blob stages");
    };
    let moved = Head::<Blob>::new(Symbol::new("notes")).move_to(notes).into_event();
    assert_eq!(batch.event(&moved, Cause::Seed), Ok(()));
    let other = rig.append(&batch)?;
    rig.settle();
    let fetched = rig.harness.answer(asked)?;
    let Answered::Yes(Appended::Committed { head, .. }) = rig.harness.answer(other)? else {
        panic!("the other batch commits");
    };

    Ok((fetched, head))
}

/// Whether the rig's fetch run waits on the journal's head.
fn awaits_head(rig: &mut Rig) -> bool {
    let run = rig.harness.state(rig.remote).ok().and_then(|remote| {
        remote.running.values().find_map(|running| match running {
            Running::Fetch { run, .. } => Some(*run),
            Running::Push { .. } => None,
        })
    });

    run.is_some_and(|run| rig.harness.state(run).is_ok_and(FetchRun::awaits_head))
}

#[test]
fn an_append_that_lost_a_race_for_the_head_is_retried_after_the_head_that_won() -> Result<(), Unheard> {
    // Catches a fetch that gives up when another append lands between its read of the head and its own, which any
    // busy journal does, and one that retries past its bound or against the head it read rather than the one the
    // journal answered.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let (fetched, other) = raced(&mut rig)?;
    let Answered::Yes(FetchedGit::Ok { journal_head, .. }) = fetched else {
        panic!("the fetch lands after the other batch: {fetched:?}");
    };
    assert!(journal_head > other, "the fetch is appended after the batch that won");

    let mut once = Rig::new(GitRemoteConfig { max_append_retries: 0, ..GitRemoteConfig::default() })?;
    let (fetched, other) = raced(&mut once)?;
    let moved = FetchedGit::Err(GitRemoteError::Append(Appended::HeadMoved { actual: other }));
    assert_eq!(fetched, Answered::Yes(moved));
    assert_eq!(head(&mut once.harness)?, other, "the fetch that ran out of retries appended nothing");

    Ok(())
}

#[test]
fn a_shallow_fetch_asks_for_its_depth() -> Result<(), Unheard> {
    // Catches a depth dropped from the request, so a shallow fetch of a large history asks for all of it.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let fetch = FetchGit { deepen: Some(1), ..fetch(&mut rig, "refs/heads/main")? };
    let asked = rig.harness.ask(rig.remote, &fetch)?;
    let mut server = advertise(&mut rig)?;

    let post = server.request(&mut rig)?;
    let capabilities = UploadCapabilities { side_band_64k: true, ofs_delta: true, no_progress: true };
    let wanted =
        UploadPackRequest { wants: Vec::from([oid(SECOND)]), haves: Vec::new(), deepen: Some(1), capabilities };
    assert_eq!(Ok(post.body), encode_upload_pack_request(&wanted));
    let mut result = Vec::new();
    assert_eq!(write_pkt_line(&mut result, format!("shallow {SECOND}\n").as_bytes()), Ok(()));
    write_flush(&mut result);
    result.extend(upload_result());
    server.respond(&mut rig, Service::UploadPack.result_content_type(), &result)?;

    let Answered::Yes(FetchedGit::Ok { git_oid, .. }) = rig.harness.answer(asked)? else {
        panic!("the shallow fetch lands");
    };
    assert_eq!(git_oid, oid(SECOND));

    Ok(())
}

#[test]
fn a_large_pack_fetches_on_blocking_run_with_bounded_staging() -> Result<(), Unheard> {
    // Catches `FetchRun` regressing to a sync actor or fanning out unbounded `Journal::Stage` asks that overflow
    // `MOST_BLOCKING_INBOX = 256` when a pack contains more than 256 blobs.
    use crate::git::pack::{GitExportOptions, export_pack_range_with_options};
    use crate::samples::name;
    use crate::{BlobWrite, CommitWrite, Node, TreeWrite};
    use aethereal_actor::Declared;

    assert!(Declared::of::<FetchRun>().is_blocking());

    let mut store = MemoryStore::new();
    let mut entries = BTreeMap::new();
    for index in 0..300u32 {
        let blob = Blob(format!("blob payload {index:03}\n").into_bytes());
        let reference = store.write_blob(&blob).unwrap_or_else(|error| panic!("blob writes: {error}"));
        entries.insert(name(&format!("file_{index:03}.txt")), Node::File(reference));
    }
    let tree = Tree::new(entries);
    let tree_ref = store.write_tree(&tree).unwrap_or_else(|error| panic!("tree writes: {error}"));
    let commit = Commit {
        tree: tree_ref,
        parents: Vec::new(),
        message: Str::from_static("300 files"),
        author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
    };
    let tip = store.write_commit(&commit).unwrap_or_else(|error| panic!("commit writes: {error}"));
    let exported =
        export_pack_range_with_options(None, tip, None, 1_700_000_000_000, &store, &GitExportOptions::default())
            .unwrap_or_else(|error| panic!("pack exports: {error}"));

    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let fetch = fetch(&mut rig, "HEAD")?;
    let asked = rig.harness.ask(rig.remote, &fetch)?;
    let mut server = rig.accept()?;
    let _ = server.request(&mut rig)?;
    let advertised = advertisement(
        Service::UploadPack,
        &[(exported.tip_oid, "HEAD"), (exported.tip_oid, "refs/heads/main")],
        CAPABILITIES,
    );
    server.respond(&mut rig, Service::UploadPack.advertisement_content_type(), &advertised)?;
    let _ = server.request(&mut rig)?;
    let mut body = Vec::new();
    assert_eq!(write_pkt_line(&mut body, b"NAK\n"), Ok(()));
    body.extend(side_band(&exported.pack));
    server.respond(&mut rig, Service::UploadPack.result_content_type(), &body)?;

    let Answered::Yes(FetchedGit::Ok { git_oid, commit, .. }) = rig.harness.answer(asked)? else {
        panic!("the 300-blob fetch lands");
    };
    assert_eq!(git_oid, exported.tip_oid);
    let landed = artifact(&mut rig.harness, commit)?;
    let tree: Tree = artifact(&mut rig.harness, landed.tree)?;
    assert_eq!(tree.entries.len(), 300);

    Ok(())
}
