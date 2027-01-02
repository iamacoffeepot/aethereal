//! Pushes over the scripted Smart HTTP server: a history of two commits read from the journal, sent as a pack the
//! server decodes, and the ways a push is refused.

use super::{Rig, Server, advertisement, oid, pkt_lines, side_band, target};
use crate::git::pack::{
    DecodedPack, ExportedPack, GitExportOptions, GitLinkPolicy, PackLimits, decode_pack, export_pack_range_with_options,
};
use crate::git::remote::{GitRemoteConfig, GitRemoteError, PushGit, PushedGit};
use crate::git::wire::{Service, write_flush, write_pkt_line};
use crate::git::{GitIdentity, GitNames, GitOid, NamedCommit, ObjectKind, decode_commit, decode_tree};
use crate::samples::name;
use crate::{
    BlobWrite, BranchLink, Commit, CommitWrite, LinkTarget, MemoryStore, Node, SymlinkTarget, Tree, TreeWrite,
};
use aethereal_actor::Answered;
use aethereal_bloomery_journal::harness::commit;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Head, Ref, Symbol};
use aethereal_data::{Budget, Str, from_bytes};
use aethereal_substrate::harness::{Asked, Unheard};
use std::collections::BTreeMap;
use std::format;
use std::string::String;
use std::vec::Vec;

/// When the pushed Git commits are recorded: 2023-11-14T22:13:20Z.
const RECORDED_AT_MILLIS: u64 = 1_700_000_000_000;
/// The remote's ref the pushes move.
const MAIN: &str = "refs/heads/main";
/// Who made the seeded commits.
const AUTHOR: &str = "Ada Lovelace <ada@example.com>";
/// What the remote advertises of `git-receive-pack`.
const CAPABILITIES: &str = "report-status delete-refs side-band-64k ofs-delta agent=git/2";
/// The files of the seeded history: the first commit's `README.md`, the second's, the executable, and the source.
const README: &[u8] = b"hello\n";
const README_EDITED: &[u8] = b"hello, world\n";
const RUN: &[u8] = b"#!/bin/sh\necho run\n";
const LIB: &[u8] = b"pub fn lib() {}\n";

/// A history of two commits, kept in the journal and, apart from it, in a store, the oracle a push is checked
/// against: `First` adds `README.md`, `bin/run.sh`, and `src/lib.rs`; `Second` edits `README.md` and adds a
/// symlink to it.
struct Seeded {
    store: MemoryStore,
    first: Ref<Commit>,
    second: Ref<Commit>,
}

/// Writes each value to both a store and a batch, checking both name it alike.
struct Seeder {
    store: MemoryStore,
    batch: Batch,
}

impl Seeder {
    fn blob(&mut self, bytes: &[u8]) -> Ref<Blob> {
        let blob = Blob(bytes.to_vec());
        let (Ok(kept), Ok(staged)) = (self.store.write_blob(&blob), self.batch.stage(&blob)) else {
            panic!("the blob is written");
        };
        assert_eq!(kept, staged);
        kept
    }

    fn tree<const N: usize>(&mut self, entries: [(&str, Node); N]) -> Ref<Tree> {
        let tree = Tree::new(entries.into_iter().map(|(text, node)| (name(text), node)).collect());
        let (Ok(kept), Ok(staged)) = (self.store.write_tree(&tree), self.batch.stage(&tree)) else {
            panic!("the tree is written");
        };
        assert_eq!(kept, staged);
        kept
    }

    fn commit(&mut self, tree: Ref<Tree>, parents: &[Ref<Commit>], message: &'static str) -> Ref<Commit> {
        let commit = Commit {
            tree,
            parents: parents.to_vec(),
            message: Str::from_static(message),
            author: Some(Str::from_static(AUTHOR)),
        };
        let (Ok(kept), Ok(staged)) = (self.store.write_commit(&commit), self.batch.stage(&commit)) else {
            panic!("the commit is written");
        };
        assert_eq!(kept, staged);
        kept
    }
}

/// Appends the seeded history to the rig's journal, its head `main` at `Second`.
fn seed(rig: &mut Rig) -> Result<Seeded, Unheard> {
    let mut seeder = Seeder { store: MemoryStore::new(), batch: Batch::new() };
    let (readme, edited, run, lib) =
        (seeder.blob(README), seeder.blob(README_EDITED), seeder.blob(RUN), seeder.blob(LIB));
    let bin = seeder.tree([("run.sh", Node::Executable(run))]);
    let src = seeder.tree([("lib.rs", Node::File(lib))]);
    let first_tree =
        seeder.tree([("README.md", Node::File(readme)), ("bin", Node::Directory(bin)), ("src", Node::Directory(src))]);
    let Ok(target) = SymlinkTarget::parse("README.md") else {
        panic!("the target is a target");
    };
    let second_tree = seeder.tree([
        ("README.md", Node::File(edited)),
        ("bin", Node::Directory(bin)),
        ("link", Node::Symlink(target)),
        ("src", Node::Directory(src)),
    ]);
    let first = seeder.commit(first_tree, &[], "First\n");
    let second = seeder.commit(second_tree, &[first], "Second\n");
    let moved = Head::<Commit>::new(Symbol::new("main")).move_to(second).into_event();
    assert_eq!(seeder.batch.event(&moved, Cause::Seed), Ok(()));
    commit(&mut rig.harness, &seeder.batch)?;

    Ok(Seeded { store: seeder.store, first, second })
}

/// A push of `tip` to [`MAIN`] from `base`, Git naming it `git_base_oid`.
fn push(base: Option<(Ref<Commit>, GitOid)>, tip: Ref<Commit>, force: bool) -> PushGit {
    PushGit {
        remote: target(),
        remote_ref: Str::from_static(MAIN),
        base: base.map(|(base, _)| base),
        tip,
        git_base_oid: base.map(|(_, oid)| oid),
        names: Vec::new(),
        recorded_at_millis: RECORDED_AT_MILLIS,
        force,
        link_policy: GitLinkPolicy::Refuse,
        identity_override: None,
    }
}

/// The pack the oracle writes of `base..tip`.
fn exported(seeded: &Seeded, base: Option<(Ref<Commit>, GitOid)>, tip: Ref<Commit>) -> ExportedPack {
    let (base, git_base_oid) = base.unzip();
    let options = GitExportOptions::default();
    let exported = export_pack_range_with_options(base, tip, git_base_oid, RECORDED_AT_MILLIS, &seeded.store, &options);
    let Ok(exported) = exported else {
        panic!("the oracle exports the range");
    };
    exported
}

/// Checks that the push `asked` moved the remote's ref from `old_oid`, and sent and named what the oracle did.
fn assert_pushed(rig: &mut Rig, asked: Asked<PushedGit>, old: GitOid, oracle: &ExportedPack) -> Result<(), Unheard> {
    let Answered::Yes(PushedGit::Ok { old_oid, new_oid, names }) = rig.harness.answer(asked)? else {
        panic!("the push lands");
    };
    assert_eq!((old_oid, new_oid), (old, oracle.tip_oid));
    let bytes = rig.harness.read(&names).expect("the names are held");
    let GitNames { commits } = from_bytes(bytes, &mut Budget::new(1 << 16))?;
    let sent: Vec<NamedCommit> = oracle.commits.iter().map(|&(commit, oid)| NamedCommit { commit, oid }).collect();
    assert_eq!(commits, sent, "each commit sent is named");

    Ok(())
}

/// Serves the advertisement of `git-receive-pack`, `main` at `remote_main` when the remote has it, on a connection
/// the rig accepts, and answers with the server.
fn advertise(rig: &mut Rig, remote_main: Option<GitOid>) -> Result<Server, Unheard> {
    let mut server = rig.accept()?;
    let get = server.request(rig)?;
    assert_eq!(get.line, "GET /owner/repo.git/info/refs?service=git-receive-pack HTTP/1.1");
    assert_eq!(get.header("authorization"), Some("Bearer ghp_test-token+42"), "the secret is sent over TLS");
    let refs: Vec<(GitOid, &str)> = remote_main.map(|oid| (oid, MAIN)).into_iter().collect();
    let advertised = advertisement(Service::ReceivePack, &refs, CAPABILITIES);
    server.respond(rig, Service::ReceivePack.advertisement_content_type(), &advertised)?;

    Ok(server)
}

/// The push the client posted: its one ref update's line, and the pack, decoded as the remote decodes it.
fn received(server: &mut Server, rig: &mut Rig) -> Result<(String, Vec<u8>, DecodedPack), Unheard> {
    let post = server.request(rig)?;
    assert_eq!(post.line, "POST /owner/repo.git/git-receive-pack HTTP/1.1");
    assert_eq!(post.header("content-type"), Some("application/x-git-receive-pack-request"));
    assert_eq!(post.header("accept"), Some("application/x-git-receive-pack-result"));
    let (lines, pack) = pkt_lines(&post.body);
    let [update] = &lines[..] else {
        panic!("the push moves one ref: {lines:?}");
    };
    let Ok(decoded) = decode_pack(pack, &PackLimits::default()) else {
        panic!("the pushed pack decodes");
    };

    Ok((String::from_utf8_lossy(update).into_owned(), pack.to_vec(), decoded))
}

/// The remote's report: `unpack ok`, then `status` of [`MAIN`], multiplexed.
fn report(status: &str) -> Vec<u8> {
    let mut report = Vec::new();
    for line in ["unpack ok\n", &format!("{status}\n")] {
        assert_eq!(write_pkt_line(&mut report, line.as_bytes()), Ok(()));
    }
    write_flush(&mut report);

    side_band(&report)
}

#[test]
fn a_push_sends_the_journal_history_as_a_pack_the_remote_decodes() -> Result<(), Unheard> {
    // Catches a push that leaves a tree, blob, or parent commit of the journal's history out of its pack, reads one
    // twice into a pack holding it twice, writes a commit whose parent, message, or author differs from the journal's,
    // or moves the remote's ref from anything but the zero name it has never had.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let seeded = seed(&mut rig)?;
    let asked = rig.harness.ask(rig.remote, &push(None, seeded.second, false))?;
    let mut server = advertise(&mut rig, None)?;

    let (update, pack, decoded) = received(&mut server, &mut rig)?;
    let oracle = exported(&seeded, None, seeded.second);
    assert_eq!(update, format!("{} {} {MAIN}\0report-status side-band-64k\n", GitOid::ZERO, oracle.tip_oid));
    assert_eq!(pack, oracle.pack, "the pack is the history's, each object once");
    // Two commits; the first's root, `bin`, and `src`, and the second's root; four files and the symlink's target.
    assert_eq!(decoded.len(), 11);
    let oids: BTreeMap<Ref<Commit>, GitOid> = oracle.commits.iter().copied().collect();
    let commit = |oid: GitOid| {
        let Some(object) = decoded.get(oid) else {
            panic!("the pack holds {oid}");
        };
        assert_eq!(object.kind, ObjectKind::Commit);
        let Ok(commit) = decode_commit(&object.body) else {
            panic!("{oid} is a commit");
        };
        commit
    };
    let (first, second) = (commit(oids[&seeded.first]), commit(oids[&seeded.second]));
    assert_eq!((first.message.as_str(), first.parents.len()), ("First\n", 0));
    assert_eq!((second.message.as_str(), &second.parents[..]), ("Second\n", &[oids[&seeded.first]][..]));
    assert_eq!((second.author.name.as_str(), second.author.email.as_str()), ("Ada Lovelace", "ada@example.com"));
    assert_eq!(second.author.timestamp_seconds, 1_700_000_000);
    for bytes in [README, README_EDITED, RUN, LIB, b"README.md"] {
        let blob = decoded.get(GitOid::hash_object(ObjectKind::Blob, bytes)).map(|object| &object.body[..]);
        assert_eq!(blob, Some(bytes), "the pack holds every file, named as Git names it");
    }

    server.respond(&mut rig, Service::ReceivePack.result_content_type(), &report(&format!("ok {MAIN}")))?;

    assert_pushed(&mut rig, asked, GitOid::ZERO, &oracle)
}

#[test]
fn a_push_past_a_ref_that_moved_is_refused_unless_forced() -> Result<(), Unheard> {
    // Catches a push that overwrites commits another pushed since its base, sending its pack before it knows the ref
    // will not move, and a forced push that names the old object it last saw rather than the one the remote holds,
    // which the remote refuses.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let seeded = seed(&mut rig)?;
    let theirs = oid("0123456789abcdef00ff102030405060708090a0");

    let asked = rig.harness.ask(rig.remote, &push(None, seeded.second, false))?;
    let mut server = advertise(&mut rig, Some(theirs))?;
    let refused =
        GitRemoteError::NonFastForward { remote_ref: Str::from_static(MAIN), expected: GitOid::ZERO, actual: theirs };
    assert_eq!(rig.harness.answer(asked)?, Answered::Yes(PushedGit::Err(refused)));
    assert!(server.is_quiet(&mut rig)?, "no pack is sent");

    let asked = rig.harness.ask(rig.remote, &push(None, seeded.second, true))?;
    let mut server = advertise(&mut rig, Some(theirs))?;
    let (update, _, _) = received(&mut server, &mut rig)?;
    let oracle = exported(&seeded, None, seeded.second);
    assert_eq!(update, format!("{theirs} {} {MAIN}\0report-status side-band-64k\n", oracle.tip_oid));
    server.respond(&mut rig, Service::ReceivePack.result_content_type(), &report(&format!("ok {MAIN}")))?;

    assert_pushed(&mut rig, asked, theirs, &oracle)
}

#[test]
fn a_push_from_a_base_sends_what_the_base_lacks_and_surfaces_the_remote_refusing_it() -> Result<(), Unheard> {
    // Catches a push from a base that sends the base's commits again, or names the base's parent by anything but its
    // Git name, and a remote's `ng` read as the ref having moved.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let seeded = seed(&mut rig)?;
    let base = (seeded.first, exported(&seeded, None, seeded.first).tip_oid);

    let asked = rig.harness.ask(rig.remote, &push(Some(base), seeded.second, false))?;
    let mut server = advertise(&mut rig, Some(base.1))?;
    let (update, pack, decoded) = received(&mut server, &mut rig)?;
    let oracle = exported(&seeded, Some(base), seeded.second);
    assert_eq!(update, format!("{} {} {MAIN}\0report-status side-band-64k\n", base.1, oracle.tip_oid));
    assert_eq!(pack, oracle.pack);
    let commits = decoded.iter().filter(|(_, object)| object.kind == ObjectKind::Commit).count();
    assert_eq!(commits, 1, "only the commit the base lacks is sent");

    let rejected = format!("ng {MAIN} pre-receive hook declined");
    server.respond(&mut rig, Service::ReceivePack.result_content_type(), &report(&rejected))?;
    let refused = GitRemoteError::Rejected {
        remote_ref: Str::from_static(MAIN),
        reason: Str::from_static("pre-receive hook declined"),
    };
    assert_eq!(rig.harness.answer(asked)?, Answered::Yes(PushedGit::Err(refused)));

    Ok(())
}

#[test]
fn a_large_tree_pushes_on_blocking_run_via_batched_reads() -> Result<(), Unheard> {
    // Catches `PushRun` regressing to a sync actor or fanning out unbounded per-artifact `ReadArtifact` asks that
    // overflow `MOST_BLOCKING_INBOX = 256` when a pushed commit holds more than 256 blobs.
    use crate::git::remote::PushRun;
    use aethereal_actor::Declared;

    assert!(Declared::of::<PushRun>().is_blocking());

    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let mut seeder = Seeder { store: MemoryStore::new(), batch: Batch::new() };
    let mut entries = BTreeMap::new();
    for index in 0..300u32 {
        let content = format!("pushed payload {index:03}\n");
        let blob = seeder.blob(content.as_bytes());
        entries.insert(name(&format!("item_{index:03}.txt")), Node::File(blob));
    }
    let tree = Tree::new(entries);
    let (Ok(kept_tree), Ok(staged_tree)) = (seeder.store.write_tree(&tree), seeder.batch.stage(&tree)) else {
        panic!("the tree is written");
    };
    assert_eq!(kept_tree, staged_tree);
    let tip = seeder.commit(kept_tree, &[], "300 files\n");
    let moved = Head::<Commit>::new(Symbol::new("main")).move_to(tip).into_event();
    assert_eq!(seeder.batch.event(&moved, Cause::Seed), Ok(()));
    commit(&mut rig.harness, &seeder.batch)?;

    let asked = rig.harness.ask(rig.remote, &push(None, tip, false))?;
    let mut server = advertise(&mut rig, None)?;
    let (_, pack, decoded) = received(&mut server, &mut rig)?;
    let options = GitExportOptions::default();
    let oracle = export_pack_range_with_options(None, tip, None, RECORDED_AT_MILLIS, &seeder.store, &options)
        .unwrap_or_else(|error| panic!("pack exports: {error}"));
    assert_eq!(pack, oracle.pack);
    let blobs = decoded.iter().filter(|(_, object)| object.kind == ObjectKind::Blob).count();
    assert_eq!(blobs, 300);

    server.respond(&mut rig, Service::ReceivePack.result_content_type(), &report(&format!("ok {MAIN}")))?;

    assert_pushed(&mut rig, asked, GitOid::ZERO, &oracle)
}

#[test]
fn a_push_applies_link_policy_and_explicit_identity_override() -> Result<(), Unheard> {
    // Catches `PushRun` dropping `GitLinkPolicy::Materialize` link targets when reading journal artifacts, refusing to
    // honor `GitLinkPolicy::Refuse`, or ignoring an explicit `GitIdentity` override on exported commits.
    let mut rig = Rig::new(GitRemoteConfig::default())?;
    let mut seeder = Seeder { store: MemoryStore::new(), batch: Batch::new() };
    let main_blob = seeder.blob(b"fn main() {}\n");
    let asset_blob = seeder.blob(b"linked-mesh-bytes");
    let linked_dir = seeder.tree([("hero.sculpt", Node::File(asset_blob))]);
    let link = BranchLink {
        target: LinkTarget::Tree(linked_dir),
        head: Symbol::new("project/atelier"),
        source_path: None,
        follow: true,
    };
    let root_tree = seeder.tree([("main.rs", Node::File(main_blob)), ("assets", Node::Link(link))]);
    let tip = seeder.commit(root_tree, &[], "Commit with link\n");
    let moved = Head::<Commit>::new(Symbol::new("main")).move_to(tip).into_event();
    assert_eq!(seeder.batch.event(&moved, Cause::Seed), Ok(()));
    commit(&mut rig.harness, &seeder.batch)?;

    // 1. Refuse policy fails before dialing.
    let refused_ask = rig.harness.ask(rig.remote, &push(None, tip, false))?;
    rig.settle();
    assert!(matches!(rig.harness.answer(refused_ask)?, Answered::Yes(PushedGit::Err(GitRemoteError::Convert { .. }))));

    // 2. Materialize policy + explicit identity override succeeds and exports linked subtree + attributed commit.
    let identity = GitIdentity { name: Str::from_static("Grace Hopper"), email: Str::from_static("grace@example.com") };
    let mut req = push(None, tip, false);
    req.link_policy = GitLinkPolicy::Materialize;
    req.identity_override = Some(identity.clone());
    let asked = rig.harness.ask(rig.remote, &req)?;
    let mut server = advertise(&mut rig, None)?;
    let (_, pack, decoded) = received(&mut server, &mut rig)?;
    let (link_policy, identity_override) = (GitLinkPolicy::Materialize, Some(identity));
    let options = GitExportOptions { link_policy, identity_override, ..GitExportOptions::default() };
    let oracle = export_pack_range_with_options(None, tip, None, RECORDED_AT_MILLIS, &seeder.store, &options)
        .unwrap_or_else(|error| panic!("materialized pack exports: {error}"));
    assert_eq!(pack, oracle.pack);

    let commit_obj = decoded.get(oracle.tip_oid).expect("pushed commit in pack");
    let parsed_commit = decode_commit(&commit_obj.body).expect("parse pushed commit");
    assert_eq!(parsed_commit.author.name.as_str(), "Grace Hopper");
    assert_eq!(parsed_commit.author.email.as_str(), "grace@example.com");
    let root_obj = decoded.get(parsed_commit.tree).expect("pushed root tree");
    let parsed_root = decode_tree(&root_obj.body).expect("parse pushed root tree");
    assert!(parsed_root.iter().any(|entry| entry.name.as_str() == "assets"));

    server.respond(&mut rig, Service::ReceivePack.result_content_type(), &report(&format!("ok {MAIN}")))?;

    assert_pushed(&mut rig, asked, GitOid::ZERO, &oracle)
}
