//! End-to-end integration tests for [`GitBridge`] over real `GitRemote`, `Http`, `Tls` (`ScriptedConnector`),
//! `Secrets` (`MemorySecretStore`), `Journal` (`Memory`), `Reactors` (`GitView`), and `Tools` — zero external `git`
//! binary, zero `StageBus`, and zero external network.

use super::{GitBridge, GitBridgeConfig};
use aethereal_actor::{ARENA_BYTES, ActorRef, Answered, Beginning, Fault, Services, Turn, actor, path};
use aethereal_bloomery_git::{
    ConfigureGitRemote, GitAction, GitActivitySnapshot, GitAnswer, GitPhase, GitPullOutcome, GitPushOutcome, GitQuery,
    GitRemoteConfig, GitRemoteRecord, GitRemoteRemoved, GitRemoteStatus, GitSyncDirection, GitSynced, PullGitRemote,
    PushGitRemote, RemoveGitRemote, SubscribeGitActivity, SyncedNames, UnsubscribeGitActivity,
};
use aethereal_bloomery_journal::harness::{artifact, commit as commit_batch, log};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, GetHead, Head, HeadIs, Journal, JournalConfig, Ref, Symbol, Vault,
};
use aethereal_bloomery_reactor::harness::ReplayedViews;
use aethereal_bloomery_reactor::section::view::{self, DeclaredView};
use aethereal_bloomery_reactor::{
    QueryView, ReactorBundleCode, ReactorCompiler, ReactorExecutor, ReactorSet, ReactorSettings, Reactors,
    VIEW_SECTION_NAME, View as _, ViewBundleCode, ViewCompiler, ViewExecutor, ViewQueried, ViewRef, ViewUpdated,
    ViewWatched, WatchTicket, Watched, from_bare, to_bare,
};
use aethereal_bloomery_tree::git::pack::{
    DecodedPack, GitExportOptions, GitLinkPolicy, PackLimits, PackObject, decode_pack, encode_pack,
    export_pack_range_with_options,
};
use aethereal_bloomery_tree::git::remote::{FetchedGit, GitRemote, GitRemoteConfig as RemoteActorConfig};
use aethereal_bloomery_tree::git::scripted::{Request, advertisement, pkt_lines, response, side_band};
use aethereal_bloomery_tree::git::wire::{Service, write_flush, write_pkt_line};
use aethereal_bloomery_tree::git::{
    GitCommit, GitIdentity, GitOid, NamedCommit, ObjectKind, decode_commit, decode_tree, encode_commit,
};
use aethereal_bloomery_tree::{
    BlobWrite, BranchLink, Commit, CommitWrite, LinkTarget, MemoryStore, Name, Node, Tree, TreeWrite,
    land_tree_and_commits,
};
use aethereal_bloomery_views::{ACTIVE_REACTORS, GitView};
use aethereal_data::{Bound, Budget, Digest, Ephemeral, Plain, Str, bounded, from_bytes, to_bytes};
use aethereal_http::{Http, HttpSettings};
use aethereal_secrets::{
    MemorySecretStore, SecretInput, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretStore,
};
use aethereal_substrate::harness::{Asked, Bench, Harness, Jobbed, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, InlineBlocking, Jobs};
use aethereal_tcp::{Tcp, TcpConfig};
use aethereal_tls::scripted::{Carrying, Record, ScriptedConnector, Served};
use aethereal_tls::{Tls, TlsConfig, TlsConnector, TlsSettings};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Tools, ToolsSettings};
use core::num::NonZeroUsize;
use std::collections::BTreeMap;
use std::sync::Arc;

const HOST: &str = "example.test";
const REPO_URL: &str = "https://example.test/owner/ichor.git";
const MAIN_REF: &str = "refs/heads/main";
const SECRET_NAME: &str = "git/ichor";
const SECRET_VALUE: &[u8] = b"ghp_ichor_secret_token_987654";
const UPLOAD_CAPS: &str = "side-band-64k ofs-delta no-progress shallow agent=git/2";
const RECEIVE_CAPS: &str = "report-status delete-refs side-band-64k ofs-delta agent=git/2";
const RECORDED_AT_MILLIS: u64 = 1_700_000_000_000;

fn name(text: &str) -> Name {
    Name::parse(text).expect("valid tree entry name")
}

fn secret_store() -> MemorySecretStore {
    let store = MemorySecretStore::new();
    let secret_name = SecretName::new(SECRET_NAME).expect("valid secret name");
    let scope = SecretScope::new("https:example.test").expect("valid secret scope");
    let policy = SecretPolicy { allowed_scopes: vec![scope], description: Str::empty() };
    let input = SecretInput::new(SECRET_VALUE.to_vec()).expect("valid secret bytes");
    assert!(store.put(secret_name, input, policy, SecretRetention::Ephemeral).is_ok());
    store
}

const GIT_VIEWS: &[&DeclaredView] = &[&DeclaredView::of::<GitView>()];
const GIT_VIEW_ROOM: usize = view::room(GIT_VIEWS);
const GIT_VIEW_LEN: usize = view::len::<GIT_VIEW_ROOM>(GIT_VIEWS);
const GIT_VIEW_MANIFEST: [u8; GIT_VIEW_LEN] = view::bytes::<GIT_VIEW_LEN, GIT_VIEW_ROOM>(GIT_VIEWS);

fn leb_u32(mut value: u32) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

fn git_view_bundle_wasm() -> Vec<u8> {
    let name = VIEW_SECTION_NAME.as_bytes();
    let name_len = u8::try_from(name.len()).expect("section name fits in u8");
    let contents = [vec![name_len], name.to_vec(), GIT_VIEW_MANIFEST.to_vec()].concat();
    let size = u32::try_from(contents.len()).expect("section fits in u32");
    [b"\0asm\x01\0\0\0".to_vec(), vec![0], leb_u32(size), contents].concat()
}

struct ReplayedGitViews;

impl ViewExecutor for ReplayedGitViews {
    fn compile(&self, _: Digest, _: &[u8]) -> Result<ViewBundleCode, Str> {
        Ok(ViewBundleCode::new(ReplayedViews(GIT_VIEWS)))
    }
}

impl ReactorExecutor for ReplayedGitViews {
    fn compile(&self, _: Digest, _: &[u8]) -> Result<ReactorBundleCode, Str> {
        Err(Str::from_static("no reactors in git test bundle"))
    }
}

struct GitRig {
    harness: Harness<Bench>,
    vault: Arc<Memory>,
    tools: ActorRef<Tools>,
    reactors: ActorRef<Reactors>,
    bridge: ActorRef<GitBridge>,
    wires: u64,
}

impl GitRig {
    fn new() -> Result<Self, Unheard> {
        Self::with_vault(Arc::new(Memory::default()))
    }

    fn with_vault(vault: Arc<Memory>) -> Result<Self, Unheard> {
        Self::with(vault, 1 << 20)
    }

    /// A rig over `vault` whose actors read at most `read_limit` bytes into a piece of mail.
    fn with(vault: Arc<Memory>, read_limit: usize) -> Result<Self, Unheard> {
        let secrets: Arc<dyn SecretStore> = Arc::new(secret_store());
        let vault_dyn: Arc<dyn Vault> = vault.clone();
        let connector: Arc<dyn TlsConnector> = Arc::new(ScriptedConnector::new());
        let services = Services::none()
            .with::<dyn SecretStore>(secrets)
            .with::<dyn Vault>(vault_dyn)
            .with::<dyn TlsConnector>(connector);
        let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
        let tcp = TcpConfig {
            interface: bounded!("127.0.0.1"),
            most_listeners: 1,
            most_connections: 8,
            most_unsent_bytes: 1 << 20,
        };
        let setup = Engine::new(NonZeroUsize::MIN, read_limit, 0, 1 << 26, 0)
            .with_jobs(jobs)
            .add_root::<Tcp>(&(), tcp)
            .and_then(|s| s.add_root::<Http>(&(), HttpSettings::default()))
            .and_then(|s| s.add_root::<Tools>(&(), ToolsSettings::default()))
            .expect("core roots register");
        let mut harness = Harness::bare(setup.ready())?;
        Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
        harness.add_root::<Tls>(&(), TlsConfig::carried(TlsSettings::default(), harness.protocol::<Carrying>()))?;
        let journal = JournalConfig { most_artifact_bytes: 1 << 20, most_batch_events: 64, most_read_entries: 256 };
        harness.add_root::<Journal>(&(), journal)?;
        let views = Steps::engine(harness.host()).hand(ViewCompiler::new(Arc::new(ReplayedGitViews)));
        let reactors_compiler = Steps::engine(harness.host()).hand(ReactorCompiler::new(Arc::new(ReplayedGitViews)));
        let reactor_cfg = ReactorSettings::default()
            .config()
            .expect("default reactor settings")
            .with_compilers(views, reactors_compiler);
        harness.add_root::<Reactors>(&(), reactor_cfg)?;
        harness.add_root::<GitRemote>(&(), RemoteActorConfig::default())?;
        harness.add_root::<GitBridge>(&(), GitBridgeConfig)?;
        Steps::engine(harness.host()).record_jobs();

        let tools = harness.root::<Tools>();
        let reactors = harness.root::<Reactors>();
        let bridge = harness.root::<GitBridge>();
        let mut rig = Self { harness, vault, tools, reactors, bridge, wires: 0 };
        rig.settle();

        if log(&mut rig.harness)?.is_empty() {
            let mut setup_batch = Batch::new();
            let bundle = setup_batch.stage(&Blob(git_view_bundle_wasm())).expect("stage view bundle");
            let mut set = ReactorSet::default();
            set.views.insert(GitView::NAME, ViewRef { bundle, name: GitView::NAME });
            let set_ref = setup_batch.stage(&set).expect("stage ReactorSet");
            setup_batch.event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed).expect("stage head");
            commit_batch(&mut rig.harness, &setup_batch)?;
            rig.settle();
        }
        Ok(rig)
    }

    fn settle(&mut self) {
        loop {
            self.harness.settle_blocking();
            if !self.jobs_started() {
                return;
            }
        }
    }

    fn jobs_started(&mut self) -> bool {
        Steps::engine(self.harness.host())
            .take_jobbed()
            .into_iter()
            .any(|jobbed| matches!(jobbed, Jobbed::Started { .. }))
    }

    fn tools_revision(&mut self) -> Result<u64, Unheard> {
        let asked = self.harness.ask(self.tools, &ListTools)?;
        self.settle();
        let Answered::Yes(Sheets { revision, .. }) = self.harness.answer(asked)? else {
            panic!("Tools did not answer ListTools");
        };
        Ok(revision)
    }

    fn ask_tool<T: ToolSpec<Input = T> + Plain>(&mut self, input: &T) -> Result<Asked<Called>, Unheard> {
        let revision = self.tools_revision()?;
        let payload = self.harness.put(to_bytes(input).expect("tool input encodes"))?;
        self.harness.ask(
            self.tools,
            &CallTool { tool: Str::from_static(T::NAME), revision, input: payload, caller: Caller::Owner },
        )
    }

    fn call_tool<T: ToolSpec<Input = T> + Plain>(&mut self, input: &T) -> Result<Result<T::Output, Str>, Unheard>
    where
        T::Output: Plain,
    {
        let asked = self.ask_tool(input)?;
        self.settle();
        self.decode_tool_answer::<T>(asked)
    }

    fn decode_tool_answer<T: ToolSpec>(&mut self, asked: Asked<Called>) -> Result<Result<T::Output, Str>, Unheard>
    where
        T::Output: Plain,
    {
        match self.harness.answer(asked)? {
            Answered::Yes(Called::Output(blob)) => {
                let bytes = self.harness.read(&blob).map(<[u8]>::to_vec).unwrap_or_default();
                let decoded =
                    from_bytes::<T::Output>(&bytes, &mut Budget::new(bytes.len().saturating_mul(8).max(4096)))
                        .expect("tool output decodes");
                Ok(Ok(decoded))
            }
            Answered::Yes(Called::Refused(reason)) => Ok(Err(reason)),
            other => panic!("unexpected tool answer: {other:?}"),
        }
    }

    fn git_view_all(&mut self) -> Result<Vec<GitRemoteRecord>, Unheard> {
        let query = self.harness.put(to_bare(&GitQuery::All).expect("encode GitQuery"))?;
        let asked = self.harness.ask(self.reactors, &QueryView { view: GitView::NAME, query })?;
        self.settle();
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = self.harness.answer(asked)? else {
            panic!("GitView did not answer GitQuery::All");
        };
        let bytes = self.harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        let GitAnswer::All { remotes } = from_bare::<GitAnswer>(&bytes).expect("decode GitAnswer") else {
            panic!("expected GitAnswer::All");
        };
        Ok(remotes)
    }

    fn accept(&mut self) -> Result<ScriptedServer, Unheard> {
        self.settle();
        let (served, dial) = Served::accept(&mut self.harness, self.wires)?;
        assert_eq!((dial.host.as_str(), dial.port), (HOST, 443));
        self.wires += 1;
        self.settle();
        served.shake(&mut self.harness)?;
        self.settle();
        Ok(ScriptedServer(served))
    }
}

/// The Smart HTTP server the test plays on one wire.
struct ScriptedServer(Served);

impl ScriptedServer {
    fn deliver(&mut self, rig: &mut GitRig, records: &[Record]) -> Result<(), Unheard> {
        self.hand(rig, records)?;
        rig.settle();
        Ok(())
    }

    /// Hands the engine `records` and runs nothing, so a test may meet what they set going on its way.
    fn hand(&mut self, rig: &mut GitRig, records: &[Record]) -> Result<(), Unheard> {
        self.0.deliver(&mut rig.harness, records)
    }

    fn written(&mut self, rig: &mut GitRig) -> Result<Vec<u8>, Unheard> {
        rig.settle();
        self.0.plaintext(&mut rig.harness)
    }

    fn request(&mut self, rig: &mut GitRig) -> Result<Request, Unheard> {
        Ok(Request::read(&self.written(rig)?))
    }

    fn respond(&mut self, rig: &mut GitRig, content_type: &str, body: &[u8]) -> Result<(), Unheard> {
        self.deliver(rig, &Record::data(&response(content_type, body)))
    }
}

fn upload_pack_body(pack: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    write_pkt_line(&mut out, b"NAK\n").expect("NAK pkt-line");
    out.extend_from_slice(&side_band(pack));
    out
}

fn receive_report(ref_line: &str) -> Vec<u8> {
    let mut inner = Vec::new();
    write_pkt_line(&mut inner, b"unpack ok\n").expect("unpack ok");
    write_pkt_line(&mut inner, format!("{ref_line}\n").as_bytes()).expect("ref status");
    write_flush(&mut inner);
    side_band(&inner)
}

fn serve_upload(rig: &mut GitRig, ref_name: &str, tip_oid: GitOid, pack: &[u8]) -> Result<(), Unheard> {
    let mut server = serve_upload_request(rig, ref_name, tip_oid)?;
    server.respond(rig, Service::UploadPack.result_content_type(), &upload_pack_body(pack))
}

/// Serves a fetch as far as its `git-upload-pack` request, whose answer the remote still owes.
fn serve_upload_request(rig: &mut GitRig, ref_name: &str, tip_oid: GitOid) -> Result<ScriptedServer, Unheard> {
    let mut server = rig.accept()?;
    let get = server.request(rig)?;
    assert_eq!(get.line, "GET /owner/ichor.git/info/refs?service=git-upload-pack HTTP/1.1");
    assert_eq!(get.header("authorization"), Some("Bearer ghp_ichor_secret_token_987654"));
    let adv = advertisement(Service::UploadPack, &[(tip_oid, ref_name)], UPLOAD_CAPS);
    server.respond(rig, Service::UploadPack.advertisement_content_type(), &adv)?;

    let post = server.request(rig)?;
    assert_eq!(post.line, "POST /owner/ichor.git/git-upload-pack HTTP/1.1");
    assert_eq!(post.header("authorization"), Some("Bearer ghp_ichor_secret_token_987654"));
    Ok(server)
}

fn serve_receive(rig: &mut GitRig, ref_name: &str, existing_oid: Option<GitOid>) -> Result<(String, Vec<u8>), Unheard> {
    let mut server = rig.accept()?;
    let get = server.request(rig)?;
    assert_eq!(get.line, "GET /owner/ichor.git/info/refs?service=git-receive-pack HTTP/1.1");
    assert_eq!(get.header("authorization"), Some("Bearer ghp_ichor_secret_token_987654"));
    let refs: Vec<(GitOid, &str)> = existing_oid.map(|oid| (oid, ref_name)).into_iter().collect();
    let adv = advertisement(Service::ReceivePack, &refs, RECEIVE_CAPS);
    server.respond(rig, Service::ReceivePack.advertisement_content_type(), &adv)?;

    let post = server.request(rig)?;
    assert_eq!(post.line, "POST /owner/ichor.git/git-receive-pack HTTP/1.1");
    assert_eq!(post.header("authorization"), Some("Bearer ghp_ichor_secret_token_987654"));
    let (lines, pack) = pkt_lines(&post.body);
    let update = String::from_utf8(lines[0].clone()).expect("UTF-8 update command");
    let pack = pack.to_vec();
    server.respond(rig, Service::ReceivePack.result_content_type(), &receive_report(&format!("ok {ref_name}")))?;
    Ok((update, pack))
}

fn make_single_commit_pack(
    files: &[(&str, &[u8])],
    message: &'static str,
) -> (MemoryStore, Ref<Commit>, GitOid, Vec<u8>) {
    let mut store = MemoryStore::new();
    let mut entries = BTreeMap::new();
    for (file_name, bytes) in files {
        let blob = store.write_blob(&Blob(bytes.to_vec())).expect("blob");
        entries.insert(name(file_name), Node::File(blob));
    }
    let tree = store.write_tree(&Tree::new(entries)).expect("tree");
    let commit = store
        .write_commit(&Commit {
            tree,
            parents: Vec::new(),
            message: Str::from_static(message),
            author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
        })
        .expect("commit");
    let exported =
        export_pack_range_with_options(None, commit, None, RECORDED_AT_MILLIS, &store, &GitExportOptions::default())
            .expect("pack exports");
    (store, commit, exported.tip_oid, exported.pack)
}

#[test]
fn configure_git_remote_rejects_embedded_credentials_plaintext_secret_and_unattributed_author() -> Result<(), Unheard> {
    // Catches validation regressions that could persist embedded URL tokens, allow plaintext secret auth, or emit
    // unattributed hub session identities on pushed Git commits.
    let mut rig = GitRig::new()?;

    let embedded_cred = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/ichor"),
        url: Str::from_static("https://user:ghp_leaked@example.test/owner/ichor.git"),
        remote_branch: Str::from_static("main"),
        secret_name: None,
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    assert!(embedded_cred.is_err(), "embedded credentials must be refused");

    let unattributed_author = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/ichor"),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("session 42"),
        author_email: Str::from_static("session-42@aethereal.invalid"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    assert!(unattributed_author.is_err(), "unattributed session identity must be refused");

    let plaintext_secret = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/ichor"),
        url: Str::from_static("http://example.test/owner/ichor.git"),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    assert!(plaintext_secret.is_err(), "plaintext http with secret must be refused");

    let deployed_head = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("engine/deployed"),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: None,
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    assert!(deployed_head.is_err(), "engine/deployed must not bind to a Git remote");

    let ok = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/ichor"),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    let outcome = ok.expect("valid remote configures cleanly");
    let status = outcome.remote().expect("remote status returned");
    assert_eq!(status.remote_branch.as_str(), MAIN_REF);
    assert!(status.has_secret());
    assert_eq!(status.secret_name(), Some(SECRET_NAME));

    let view_remotes = rig.git_view_all()?;
    let encoded_view = to_bytes(&view_remotes).expect("view remotes encode");
    assert!(
        !encoded_view.windows(SECRET_VALUE.len()).any(|window| window == SECRET_VALUE),
        "raw secret bytes must never appear in GitView snapshot"
    );

    Ok(())
}

fn commit_linked_ichor_edit(rig: &mut GitRig, initial_commit: Ref<Commit>) -> Result<Ref<Commit>, Unheard> {
    let pulled_commit_obj = artifact::<Commit>(&mut rig.harness, initial_commit)?;
    let mut edited_tree = artifact::<Tree>(&mut rig.harness, pulled_commit_obj.tree)?;
    let mut batch = Batch::new();
    let readme_v2 = batch.stage(&Blob(b"ichor v2 with linked asset\n".to_vec())).expect("stage readme");
    let sculpt_blob = batch.stage(&Blob(b"mesh-bytes-v1".to_vec())).expect("stage sculpt");
    let linked_subtree = batch
        .stage(&Tree::new(BTreeMap::from([(name("hero.sculpt"), Node::File(sculpt_blob))])))
        .expect("stage linked tree");
    let branch_link = BranchLink {
        target: LinkTarget::Tree(linked_subtree),
        head: Symbol::new("project/atelier"),
        source_path: None,
        follow: true,
    };
    edited_tree.entries.insert(name("README.md"), Node::File(readme_v2));
    edited_tree.entries.insert(name("assets"), Node::Link(branch_link));
    let edited_tree_ref = batch.stage(&edited_tree).expect("stage edited tree");
    let local_commit = batch
        .stage(&Commit {
            tree: edited_tree_ref,
            parents: vec![initial_commit],
            message: Str::from_static("Add linked character sculpt\n"),
            author: None,
        })
        .expect("stage local commit");
    batch
        .event(&Head::<Commit>::new(Symbol::new("project/ichor")).move_to(local_commit).into_event(), Cause::Seed)
        .expect("stage head move");
    commit_batch(&mut rig.harness, &batch)?;
    Ok(local_commit)
}

fn verify_refetch_and_restart_fold(
    rig: &mut GitRig,
    pushed_oid: GitOid,
    local_commit: Ref<Commit>,
) -> Result<(), Unheard> {
    let mut combined_store = MemoryStore::new();
    let b_readme = combined_store.write_blob(&Blob(b"ichor v2 with linked asset\n".to_vec())).expect("blob");
    let b_lib = combined_store.write_blob(&Blob(b"pub fn ichor() {}\n".to_vec())).expect("blob");
    let b_sculpt = combined_store.write_blob(&Blob(b"mesh-bytes-v1".to_vec())).expect("blob");
    let t_assets = combined_store
        .write_tree(&Tree::new(BTreeMap::from([(name("hero.sculpt"), Node::File(b_sculpt))])))
        .expect("t");
    let t_root = combined_store
        .write_tree(&Tree::new(BTreeMap::from([
            (name("README.md"), Node::File(b_readme)),
            (name("assets"), Node::Directory(t_assets)),
            (name("lib.rs"), Node::File(b_lib)),
        ])))
        .expect("root");
    let c_verify = combined_store
        .write_commit(&Commit {
            tree: t_root,
            parents: Vec::new(),
            message: Str::from_static("Add linked character sculpt\n"),
            author: Some(Str::from_static("Grace Hopper <grace@example.com>")),
        })
        .expect("commit");
    let verify_pack = export_pack_range_with_options(
        None,
        c_verify,
        None,
        RECORDED_AT_MILLIS,
        &combined_store,
        &GitExportOptions::default(),
    )
    .expect("pack");

    let _ = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/ichor-verify"),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Grace Hopper"),
        author_email: Str::from_static("grace@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    let refetch_ask =
        rig.ask_tool(&PullGitRemote { head: Str::from_static("project/ichor-verify"), fast_forward_only: true })?;
    serve_upload(rig, MAIN_REF, verify_pack.tip_oid, &verify_pack.pack)?;
    rig.settle();
    let refetched = rig.decode_tool_answer::<PullGitRemote>(refetch_ask)?.expect("refetch succeeds");
    let refetched_commit = artifact::<Commit>(&mut rig.harness, refetched.bloomery_commit)?;
    assert_eq!(refetched_commit.author.as_deref(), Some("Grace Hopper <grace@example.com>"));
    let refetched_root = artifact::<Tree>(&mut rig.harness, refetched_commit.tree)?;
    let Node::Directory(assets_dir_ref) = refetched_root.entries[&name("assets")] else {
        panic!("materialized assets directory expected");
    };
    let assets_dir = artifact::<Tree>(&mut rig.harness, assets_dir_ref)?;
    let Node::File(hero_blob_ref) = assets_dir.entries[&name("hero.sculpt")] else {
        panic!("hero.sculpt file expected");
    };
    assert_eq!(artifact::<Blob>(&mut rig.harness, hero_blob_ref)?.0, b"mesh-bytes-v1");

    for entry in &log(&mut rig.harness)? {
        assert!(
            !entry.payload.windows(SECRET_VALUE.len()).any(|window| window == SECRET_VALUE),
            "raw secret token must never be persisted in Journal entry seq={:?}",
            entry.seq
        );
    }

    let restarted = &mut GitRig::with_vault(rig.vault.clone())?;
    let status_out = restarted
        .call_tool(&GitRemoteStatus { head: Str::from_static("project/ichor") })?
        .expect("status after restart succeeds");
    let restored = status_out.remote().expect("remote config restored from Journal");
    assert_eq!(restored.url.as_str(), REPO_URL);
    assert_eq!(restored.remote_branch.as_str(), MAIN_REF);
    assert_eq!(restored.link_policy, GitLinkPolicy::Materialize);
    assert!(restored.has_secret());
    assert_eq!(restored.secret_name(), Some(SECRET_NAME));
    assert_eq!(restored.last_direction(), Some(GitSyncDirection::Push));
    assert_eq!(restored.last_remote_oid(), Some(pushed_oid));
    assert_eq!(restored.last_bloomery_commit(), Some(local_commit));
    assert_eq!(restored.phase, GitPhase::Idle);
    Ok(())
}

#[test]
fn end_to_end_pull_link_policy_push_refetch_and_restart_fold() -> Result<(), Unheard> {
    // Catches broken Smart HTTP pull/push integration, failure to enforce `GitLinkPolicy::Refuse` vs.
    // `GitLinkPolicy::Materialize` on `Node::Link(BranchLink)`, loss of explicit author attribution, secret leakage
    // into Journal entries, or inability to fold remote config and sync state across a restart.
    let mut rig = GitRig::new()?;
    let (_, initial_commit, initial_oid, initial_pack) =
        make_single_commit_pack(&[("README.md", b"ichor v1\n"), ("lib.rs", b"pub fn ichor() {}\n")], "Initial ichor\n");

    let configured = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/ichor"),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Grace Hopper"),
        author_email: Str::from_static("grace@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    assert!(configured.is_ok());

    let pull_ask = rig.ask_tool(&PullGitRemote { head: Str::from_static("project/ichor"), fast_forward_only: true })?;
    serve_upload(&mut rig, MAIN_REF, initial_oid, &initial_pack)?;
    rig.settle();
    let pulled: GitPullOutcome = rig.decode_tool_answer::<PullGitRemote>(pull_ask)?.expect("initial pull succeeds");
    assert_eq!(
        (pulled.head, pulled.remote_oid, pulled.bloomery_commit),
        (Symbol::new("project/ichor"), initial_oid, initial_commit)
    );
    assert!(pulled.updated && !pulled.merged);

    let local_commit = commit_linked_ichor_edit(&mut rig, initial_commit)?;

    let refused_push = rig.call_tool(&PushGitRemote { head: Str::from_static("project/ichor"), force: false })?;
    assert!(refused_push.is_err(), "push with Refuse link policy must refuse Node::Link");

    let reconfigured = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/ichor"),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Grace Hopper"),
        author_email: Str::from_static("grace@example.com"),
        link_policy: GitLinkPolicy::Materialize,
    })?;
    assert!(reconfigured.is_ok());

    let push_ask = rig.ask_tool(&PushGitRemote { head: Str::from_static("project/ichor"), force: false })?;
    let (update_line, pushed_pack) = serve_receive(&mut rig, MAIN_REF, Some(initial_oid))?;
    rig.settle();
    let pushed: GitPushOutcome =
        rig.decode_tool_answer::<PushGitRemote>(push_ask)?.expect("materialized push succeeds");
    assert_eq!((pushed.old_oid, pushed.bloomery_commit), (initial_oid, local_commit));
    assert_ne!(pushed.new_oid, initial_oid);
    assert!(pushed.updated && update_line.starts_with(&format!("{initial_oid} {} {MAIN_REF}", pushed.new_oid)));

    let decoded_pack = decode_pack(&pushed_pack, &PackLimits::default()).expect("pushed pack decodes");
    let git_commit_obj = decoded_pack.get(pushed.new_oid).expect("pushed commit in pack");
    assert_eq!(git_commit_obj.kind, ObjectKind::Commit);
    let parsed_git_commit = decode_commit(&git_commit_obj.body).expect("parse pushed commit");
    assert_eq!(
        (parsed_git_commit.author.name.as_str(), parsed_git_commit.author.email.as_str()),
        ("Grace Hopper", "grace@example.com")
    );
    assert_eq!(parsed_git_commit.parents, vec![initial_oid]);
    let root_tree = decode_tree(&decoded_pack.get(parsed_git_commit.tree).expect("root tree").body).expect("root");
    assert!(root_tree.iter().any(|entry| entry.name.as_str() == "assets"));

    verify_refetch_and_restart_fold(&mut rig, pushed.new_oid, local_commit)
}

struct MergeFixture {
    store: MemoryStore,
    base_commit: Ref<Commit>,
    base_shared: Ref<Blob>,
    remote_file: Ref<Blob>,
    remote_clean_commit: Ref<Commit>,
    base_pack: (GitOid, Vec<u8>),
    remote_clean_pack: (GitOid, Vec<u8>),
}

fn build_merge_fixture() -> MergeFixture {
    let mut store = MemoryStore::new();
    let base_shared = store.write_blob(&Blob(b"base\n".to_vec())).expect("blob");
    let base_tree =
        store.write_tree(&Tree::new(BTreeMap::from([(name("shared.txt"), Node::File(base_shared))]))).expect("t");
    let base_commit = store
        .write_commit(&Commit {
            tree: base_tree,
            parents: Vec::new(),
            message: Str::from_static("Base\n"),
            author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
        })
        .expect("base commit");
    let base_pack = export_pack_range_with_options(
        None,
        base_commit,
        None,
        RECORDED_AT_MILLIS,
        &store,
        &GitExportOptions::default(),
    )
    .expect("base pack");

    let remote_file = store.write_blob(&Blob(b"from remote\n".to_vec())).expect("blob");
    let remote_clean_tree = store
        .write_tree(&Tree::new(BTreeMap::from([
            (name("remote.txt"), Node::File(remote_file)),
            (name("shared.txt"), Node::File(base_shared)),
        ])))
        .expect("remote tree");
    let remote_clean_commit = store
        .write_commit(&Commit {
            tree: remote_clean_tree,
            parents: vec![base_commit],
            message: Str::from_static("Remote adds remote.txt\n"),
            author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
        })
        .expect("remote commit");
    let remote_clean_pack = export_pack_range_with_options(
        None,
        remote_clean_commit,
        None,
        RECORDED_AT_MILLIS,
        &store,
        &GitExportOptions::default(),
    )
    .expect("remote clean pack");
    MergeFixture {
        store,
        base_commit,
        base_shared,
        remote_file,
        remote_clean_commit,
        base_pack: (base_pack.tip_oid, base_pack.pack),
        remote_clean_pack: (remote_clean_pack.tip_oid, remote_clean_pack.pack),
    }
}

fn verify_conflicting_pull_refused(
    rig: &mut GitRig,
    fixture: &mut MergeFixture,
    merged_commit: Ref<Commit>,
    local_blob: Ref<Blob>,
) -> Result<(), Unheard> {
    let mut conflict_batch = Batch::new();
    let local_conflict_blob = conflict_batch.stage(&Blob(b"ours\n".to_vec())).expect("ours blob");
    let local_conflict_tree = conflict_batch
        .stage(&Tree::new(BTreeMap::from([
            (name("local.txt"), Node::File(local_blob)),
            (name("remote.txt"), Node::File(fixture.remote_file)),
            (name("shared.txt"), Node::File(local_conflict_blob)),
        ])))
        .expect("local conflict tree");
    let local_conflict_commit = conflict_batch
        .stage(&Commit {
            tree: local_conflict_tree,
            parents: vec![merged_commit],
            message: Str::from_static("Local edits shared.txt\n"),
            author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
        })
        .expect("local conflict commit");
    conflict_batch
        .event(
            &Head::<Commit>::new(Symbol::new("project/merge-test")).move_to(local_conflict_commit).into_event(),
            Cause::Seed,
        )
        .expect("head move");
    commit_batch(&mut rig.harness, &conflict_batch)?;

    let remote_conflict_blob = fixture.store.write_blob(&Blob(b"theirs\n".to_vec())).expect("theirs blob");
    let remote_conflict_tree = fixture
        .store
        .write_tree(&Tree::new(BTreeMap::from([
            (name("remote.txt"), Node::File(fixture.remote_file)),
            (name("shared.txt"), Node::File(remote_conflict_blob)),
        ])))
        .expect("remote conflict tree");
    let remote_conflict_commit = fixture
        .store
        .write_commit(&Commit {
            tree: remote_conflict_tree,
            parents: vec![fixture.remote_clean_commit],
            message: Str::from_static("Remote edits shared.txt\n"),
            author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
        })
        .expect("remote conflict commit");
    let conflict_pack = export_pack_range_with_options(
        None,
        remote_conflict_commit,
        None,
        RECORDED_AT_MILLIS,
        &fixture.store,
        &GitExportOptions::default(),
    )
    .expect("pack");

    let conflict_ask =
        rig.ask_tool(&PullGitRemote { head: Str::from_static("project/merge-test"), fast_forward_only: false })?;
    serve_upload(rig, MAIN_REF, conflict_pack.tip_oid, &conflict_pack.pack)?;
    rig.settle();
    let conflict_err = rig
        .decode_tool_answer::<PullGitRemote>(conflict_ask)?
        .expect_err("conflicting three-way merge must refuse cleanly");
    assert!(conflict_err.as_str().contains("shared.txt"), "conflict error must name shared.txt: {conflict_err}");
    Ok(())
}

#[test]
fn pull_supports_three_way_merge_and_refuses_conflicts_or_non_ff() -> Result<(), Unheard> {
    // Catches pulls that clobber local commits on divergence, fail to run three-way merge when `fast_forward_only` is
    // false, or silently overwrite conflicting edits instead of naming conflicting paths.
    let mut rig = GitRig::new()?;
    let mut fixture = build_merge_fixture();

    let _ = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static("project/merge-test"),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;

    let pull_base =
        rig.ask_tool(&PullGitRemote { head: Str::from_static("project/merge-test"), fast_forward_only: true })?;
    serve_upload(&mut rig, MAIN_REF, fixture.base_pack.0, &fixture.base_pack.1)?;
    rig.settle();
    let _ = rig.decode_tool_answer::<PullGitRemote>(pull_base)?.expect("base pull");

    let mut batch = Batch::new();
    let local_blob = batch.stage(&Blob(b"from local\n".to_vec())).expect("local blob");
    let local_tree = batch
        .stage(&Tree::new(BTreeMap::from([
            (name("local.txt"), Node::File(local_blob)),
            (name("shared.txt"), Node::File(fixture.base_shared)),
        ])))
        .expect("local tree");
    let local_commit = batch
        .stage(&Commit {
            tree: local_tree,
            parents: vec![fixture.base_commit],
            message: Str::from_static("Local adds local.txt\n"),
            author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
        })
        .expect("local commit");
    batch
        .event(&Head::<Commit>::new(Symbol::new("project/merge-test")).move_to(local_commit).into_event(), Cause::Seed)
        .expect("head move");
    commit_batch(&mut rig.harness, &batch)?;

    let ff_only =
        rig.ask_tool(&PullGitRemote { head: Str::from_static("project/merge-test"), fast_forward_only: true })?;
    serve_upload(&mut rig, MAIN_REF, fixture.remote_clean_pack.0, &fixture.remote_clean_pack.1)?;
    rig.settle();
    assert!(rig.decode_tool_answer::<PullGitRemote>(ff_only)?.is_err(), "ff-only must refuse diverged pull");

    let merged_ask =
        rig.ask_tool(&PullGitRemote { head: Str::from_static("project/merge-test"), fast_forward_only: false })?;
    serve_upload(&mut rig, MAIN_REF, fixture.remote_clean_pack.0, &fixture.remote_clean_pack.1)?;
    rig.settle();
    let merged = rig.decode_tool_answer::<PullGitRemote>(merged_ask)?.expect("three-way merge succeeds");
    assert!(merged.updated && merged.merged);
    let merge_commit_obj = artifact::<Commit>(&mut rig.harness, merged.bloomery_commit)?;
    assert_eq!(merge_commit_obj.parents.len(), 2);
    let merged_tree_obj = artifact::<Tree>(&mut rig.harness, merge_commit_obj.tree)?;
    assert!(merged_tree_obj.entries.contains_key(&name("local.txt")));
    assert!(merged_tree_obj.entries.contains_key(&name("remote.txt")));

    verify_conflicting_pull_refused(&mut rig, &mut fixture, merged.bloomery_commit, local_blob)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_test.observer_config")]
struct GitObserverConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_test.observer_watch")]
struct ObserverWatch(WatchTicket);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_test.observer_unsubscribe")]
struct ObserverUnsubscribe;

#[derive(Bound)]
#[kind(name = "bloomery.git_test.observer")]
struct GitObserver {
    watch: Ephemeral<Watched<GitView>>,
    activity: GitActivitySnapshot,
    activity_pushes: u32,
}

#[actor(depends(Reactors, GitBridge))]
impl GitObserver {
    fn begin(_: GitObserverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut watch = Watched::<GitView>::new();
        let _ = watch.watch(GitQuery::All, turn, ObserverWatch)?;
        turn.to(path::<GitBridge>(())).send(&SubscribeGitActivity)?;
        Ok(Self { watch: Ephemeral::new(watch), activity: GitActivitySnapshot::default(), activity_pushes: 0 })
    }

    #[answer]
    fn watched(
        &mut self,
        (answered, ObserverWatch(ticket)): (Answered<ViewWatched>, ObserverWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let _ = self.watch.on_watched(ticket, answered, turn)?;
        Ok(())
    }

    #[tell]
    fn updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) {
        let _ = self.watch.on_updated(&updated, turn);
    }

    #[tell]
    fn activity(&mut self, snapshot: GitActivitySnapshot) {
        self.activity = snapshot;
        self.activity_pushes = self.activity_pushes.saturating_add(1);
    }

    #[tell]
    fn unsubscribe(&mut self, _: ObserverUnsubscribe, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<GitBridge>(())).send(&UnsubscribeGitActivity)?;
        Ok(())
    }
}

#[test]
fn direct_git_actions_watched_view_and_activity_subscription_flow() -> Result<(), Unheard> {
    // Catches broken direct `GitAction` -> `GitBridge` -> `GitView` -> `Watched<GitView>` reactive flow or broken
    // `SubscribeGitActivity` / `UnsubscribeGitActivity` live activity pushing without `StageBus`.
    let mut rig = GitRig::new()?;
    rig.harness.add_root::<GitObserver>(&(), GitObserverConfig)?;
    let observer = rig.harness.root::<GitObserver>();
    rig.settle();

    let head = Symbol::new("project/direct-flow");
    let config = GitRemoteConfig {
        head,
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Skip,
    };

    rig.harness.tell(rig.bridge, &GitAction::Configure(config))?;
    rig.settle();

    let Some(GitAnswer::All { remotes }) = rig.harness.state(observer)?.watch.value().cloned() else {
        panic!("observer Watched<GitView> must hold Ready GitAnswer::All");
    };
    let remote =
        remotes.iter().find(|item| item.config.head == head).expect("Watched<GitView> reflects configured remote");
    assert_eq!(remote.config.link_policy, GitLinkPolicy::Skip);
    assert_eq!(remote.config.remote_branch.as_str(), MAIN_REF);

    // Pushing an empty head surfaces transient error directly through `GitActivitySnapshot` (not `GitView`).
    rig.harness.tell(rig.bridge, &GitAction::Push { head, force: false })?;
    rig.settle();
    let live_error = rig
        .harness
        .state(observer)?
        .activity
        .get(head)
        .and_then(|entry| entry.error.message().map(str::to_owned))
        .expect("GitBridge pushes transient failure to activity subscriber");
    assert!(live_error.contains("no commits to push"), "unexpected error: {live_error}");

    rig.harness.tell(rig.bridge, &GitAction::Remove { head })?;
    rig.settle();
    let Some(GitAnswer::All { remotes: after_remove }) = rig.harness.state(observer)?.watch.value().cloned() else {
        panic!("observer Watched<GitView> must remain Ready after removal");
    };
    assert!(after_remove.iter().all(|item| item.config.head != head), "Watched<GitView> reflects remote removal");
    assert!(rig.harness.state(observer)?.activity.get(head).is_none(), "removal clears head activity");

    // Unsubscribing stops further activity broadcasts.
    let pushes_before = rig.harness.state(observer)?.activity_pushes;
    rig.harness.tell(observer, &ObserverUnsubscribe)?;
    rig.settle();
    rig.harness.tell(
        rig.bridge,
        &GitAction::Configure(GitRemoteConfig {
            head,
            url: Str::from_static("https://user:bad@example.test/org/repo.git"),
            remote_branch: Str::from_static("main"),
            secret_name: None,
            author_name: Str::from_static("Ada Lovelace"),
            author_email: Str::from_static("ada@example.com"),
            link_policy: GitLinkPolicy::Refuse,
        }),
    )?;
    rig.settle();
    assert_eq!(
        rig.harness.state(observer)?.activity_pushes,
        pushes_before,
        "unsubscribed observer receives no more pushes"
    );

    let removed_tool = rig.call_tool(&RemoveGitRemote { head: Str::from_static("project/direct-flow") })?.expect("ok");
    assert!(!removed_tool.removed);

    Ok(())
}

/// `GitRemoteConfigured` as a journal may hold it from before a field was dropped: the same kind under another layout.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git.remote_configured")]
struct RemoteConfiguredV1 {
    config: GitRemoteConfig,
    configured_at_millis: u64,
}

fn prior_configured(head: Symbol) -> RemoteConfiguredV1 {
    let config = GitRemoteConfig {
        head,
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static(MAIN_REF),
        secret_name: None,
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    };
    RemoteConfiguredV1 { config, configured_at_millis: RECORDED_AT_MILLIS }
}

#[test]
fn entries_after_one_waiting_on_its_schema_fold_behind_it() -> Result<(), Unheard> {
    // Catches later entries folded while one written under a prior layout waits on its schema: a removal folded ahead
    // of its configuration leaves the removed remote standing, and a sync folded ahead of it is lost.
    let mut rig = GitRig::new()?;
    let removed = Symbol::new("project/removed");
    let synced = Symbol::new("project/synced");

    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::new(BTreeMap::new())).expect("tree");
    let commit = Commit { tree, parents: Vec::new(), message: Str::from_static("Synced\n"), author: None };
    let commit = batch.stage(&commit).expect("commit");
    let sync = GitSynced {
        direction: GitSyncDirection::Push,
        head: synced,
        remote_oid: GitOid::ZERO,
        bloomery_commit: commit,
        updated: true,
        names: SyncedNames::Known,
    };
    batch.event(&prior_configured(removed), Cause::Seed).expect("prior configuration");
    batch.event(&prior_configured(synced), Cause::Seed).expect("prior configuration");
    batch.event(&GitRemoteRemoved { head: removed }, Cause::Seed).expect("removal");
    batch.event(&sync, Cause::Seed).expect("sync");
    commit_batch(&mut rig.harness, &batch)?;

    let after_removal = rig.call_tool(&GitRemoteStatus { head: Str::from_static("project/removed") })?;
    assert_eq!(after_removal.expect("status answers").remote(), None, "the removed remote is gone");
    let after_sync = rig.call_tool(&GitRemoteStatus { head: Str::from_static("project/synced") })?;
    let synced_status = after_sync.expect("status answers");
    let remote = synced_status.remote().expect("the configured remote stands");
    assert_eq!(remote.last_bloomery_commit(), Some(commit), "the sync is folded");

    Ok(())
}

/// The head the tests below pull and push.
const SYNCED_HEAD: &str = "project/synced";

/// A rig whose [`SYNCED_HEAD`] follows the remote's `main`, pushing as Ada Lovelace.
fn synced_rig() -> Result<GitRig, Unheard> {
    follow_remote(GitRig::new()?)
}

/// `rig`, its [`SYNCED_HEAD`] made to follow the remote's `main`, pushing as Ada Lovelace.
fn follow_remote(mut rig: GitRig) -> Result<GitRig, Unheard> {
    let configured = rig.call_tool(&ConfigureGitRemote {
        head: Str::from_static(SYNCED_HEAD),
        url: Str::from_static(REPO_URL),
        remote_branch: Str::from_static("main"),
        secret_name: Some(Str::from_static(SECRET_NAME)),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    })?;
    assert!(configured.is_ok(), "{configured:?}");

    Ok(rig)
}

/// Pulls [`SYNCED_HEAD`], whose remote serves `pack` at `tip_oid`.
fn pull(
    rig: &mut GitRig,
    tip_oid: GitOid,
    pack: &[u8],
    fast_forward_only: bool,
) -> Result<Result<GitPullOutcome, Str>, Unheard> {
    let asked = rig.ask_tool(&PullGitRemote { head: Str::from_static(SYNCED_HEAD), fast_forward_only })?;
    serve_upload(rig, MAIN_REF, tip_oid, pack)?;
    rig.settle();

    rig.decode_tool_answer::<PullGitRemote>(asked)
}

/// Pushes [`SYNCED_HEAD`] to a remote at `existing_oid`, if it has any: what it came to, and the pack it sent.
fn push(rig: &mut GitRig, existing_oid: Option<GitOid>) -> Result<(GitPushOutcome, DecodedPack), Unheard> {
    let asked = rig.ask_tool(&PushGitRemote { head: Str::from_static(SYNCED_HEAD), force: false })?;
    let (_, pack) = serve_receive(rig, MAIN_REF, existing_oid)?;
    rig.settle();
    let pushed = rig.decode_tool_answer::<PushGitRemote>(asked)?.expect("the push lands");

    Ok((pushed, decode_pack(&pack, &PackLimits::default()).expect("the pushed pack decodes")))
}

/// Stages into `batch` a commit by `author` after `parents`, of the one file `file`.
fn stage_commit(batch: &mut Batch, file: &str, parents: Vec<Ref<Commit>>, author: Option<&'static str>) -> Ref<Commit> {
    let blob = batch.stage(&Blob(file.as_bytes().to_vec())).expect("blob");
    let tree = batch.stage(&Tree::new(BTreeMap::from([(name(file), Node::File(blob))]))).expect("tree");
    let commit =
        Commit { tree, parents, message: Str::from_static("A change\n"), author: author.map(Str::from_static) };

    batch.stage(&commit).expect("commit")
}

/// Commits `batch`, and [`SYNCED_HEAD`]'s move to `tip` with it.
fn land(rig: &mut GitRig, mut batch: Batch, tip: Ref<Commit>) -> Result<(), Unheard> {
    let moved = Head::<Commit>::new(Symbol::new(SYNCED_HEAD)).move_to(tip).into_event();
    batch.event(&moved, Cause::Seed).expect("head move");
    commit_batch(&mut rig.harness, &batch)?;

    Ok(())
}

/// A commit by Ada after `parents`, of the one file `file`, in the remote's `store`.
fn remote_commit(store: &mut MemoryStore, file: &str, parents: Vec<Ref<Commit>>) -> Ref<Commit> {
    let blob = store.write_blob(&Blob(file.as_bytes().to_vec())).expect("blob");
    let tree = store.write_tree(&Tree::new(BTreeMap::from([(name(file), Node::File(blob))]))).expect("tree");
    let author = Some(Str::from_static("Ada Lovelace <ada@example.com>"));
    let commit = Commit { tree, parents, message: Str::from_static("Another's\n"), author };

    store.write_commit(&commit).expect("commit")
}

/// The Git parents of the commit `oid` of `pack`.
fn parents_in(pack: &DecodedPack, oid: GitOid) -> Vec<GitOid> {
    decode_commit(&pack.get(oid).expect("the pack holds the commit").body).expect("a commit").parents
}

/// What the head last synced with the remote as, as the bridge tells it: the commit, and its Git name.
fn last_synced(rig: &mut GitRig) -> Result<(Option<Ref<Commit>>, Option<GitOid>), Unheard> {
    let status = rig.call_tool(&GitRemoteStatus { head: Str::from_static(SYNCED_HEAD) })?.expect("status answers");
    let remote = status.remote().expect("the remote is configured");

    Ok((remote.last_bloomery_commit(), remote.last_remote_oid()))
}

#[test]
fn a_commit_that_lands_while_a_pull_walks_stays_in_the_head() -> Result<(), Unheard> {
    // Catches a pull appended over a commit that landed after it read the head, dropping it from the head's history.
    let mut rig = synced_rig()?;
    let (mut store, base, base_oid, base_pack) = make_single_commit_pack(&[("a.txt", b"a")], "Base\n");
    assert!(pull(&mut rig, base_oid, &base_pack, true)?.expect("the base is pulled").updated);
    let mut batch = Batch::new();
    let local = (0..32).fold(base, |parent, _| stage_commit(&mut batch, "b.txt", vec![parent], None));
    land(&mut rig, batch, local)?;
    let remote = remote_commit(&mut store, "r.txt", vec![base]);
    let remote_pack =
        export_pack_range_with_options(None, remote, None, RECORDED_AT_MILLIS, &store, &GitExportOptions::default())
            .expect("pack");

    let pulling = rig.ask_tool(&PullGitRemote { head: Str::from_static(SYNCED_HEAD), fast_forward_only: false })?;
    let mut server = serve_upload_request(&mut rig, MAIN_REF, remote_pack.tip_oid)?;
    let body = upload_pack_body(&remote_pack.pack);
    server.hand(&mut rig, &Record::data(&response(Service::UploadPack.result_content_type(), &body)))?;
    Steps::engine(rig.harness.host()).record_turns();
    rig.harness.wait_until(|harness| {
        harness.pump_one_blocking();
        let is_fetched = harness.step_turns().iter().any(|turn| turn.read::<FetchedGit>().is_ok());

        Ok(is_fetched.then_some(()))
    })?;
    let mut batch = Batch::new();
    let landing = stage_commit(&mut batch, "l.txt", vec![local], None);
    let moved = Head::<Commit>::new(Symbol::new(SYNCED_HEAD)).move_to(landing).into_event();
    batch.event(&moved, Cause::Seed).expect("head move");
    let journal = rig.harness.root::<Journal>();
    let heading = rig.harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = rig.harness.answer(heading)? else {
        panic!("the journal answers its head");
    };
    let batch = rig.harness.put(to_bytes(&batch).expect("batch encodes"))?;
    let appending = rig.harness.ask(journal, &Append { expect_head: head, batch })?;
    let appended = rig.harness.answer(appending)?;
    assert!(matches!(appended, Answered::Yes(Appended::Committed { .. })), "{appended:?}");
    assert!(!rig.harness.is_answered(&pulling), "the pull is still walking");
    rig.settle();

    let pulled = rig.decode_tool_answer::<PullGitRemote>(pulling)?.expect("the pull lands");
    let merge = artifact::<Commit>(&mut rig.harness, pulled.bloomery_commit)?;
    assert_eq!(merge.parents, [landing, remote], "the pull merges into the commit that landed");

    Ok(())
}

#[test]
fn a_pull_that_finds_nothing_new_leaves_local_commits_to_push() -> Result<(), Unheard> {
    // Catches a no-op pull that records the local tip as what the remote holds, so its push has nothing to send and is
    // answered as done.
    let mut rig = synced_rig()?;
    let (_, base, base_oid, base_pack) = make_single_commit_pack(&[("a.txt", b"a")], "Base\n");
    assert!(pull(&mut rig, base_oid, &base_pack, true)?.expect("the base is pulled").updated);
    let mut batch = Batch::new();
    let local = stage_commit(&mut batch, "b.txt", vec![base], None);
    land(&mut rig, batch, local)?;

    let again = pull(&mut rig, base_oid, &base_pack, true)?.expect("nothing is new");
    assert_eq!((again.updated, again.bloomery_commit), (false, local));
    assert_eq!(last_synced(&mut rig)?, (Some(base), Some(base_oid)));

    let (pushed, pack) = push(&mut rig, Some(base_oid))?;
    assert_eq!(parents_in(&pack, pushed.new_oid), [base_oid], "the local commit is sent");

    Ok(())
}

#[test]
fn a_push_after_a_pull_that_merged_sends_the_merge_and_what_it_merged() -> Result<(), Unheard> {
    // Catches a merging pull that records its merge as the remote's commit, so its push has nothing to send; and, the
    // remote's commit recorded, a local commit that forked before it with no Git name for its parent.
    let mut rig = synced_rig()?;
    let (mut store, base, base_oid, base_pack) = make_single_commit_pack(&[("a.txt", b"a")], "Base\n");
    assert!(pull(&mut rig, base_oid, &base_pack, true)?.expect("the base is pulled").updated);
    let mut batch = Batch::new();
    let local = stage_commit(&mut batch, "b.txt", vec![base], None);
    land(&mut rig, batch, local)?;
    let remote = remote_commit(&mut store, "r.txt", vec![base]);
    let remote_pack =
        export_pack_range_with_options(None, remote, None, RECORDED_AT_MILLIS, &store, &GitExportOptions::default())
            .expect("pack");
    let remote_oid = remote_pack.tip_oid;
    assert!(pull(&mut rig, remote_oid, &remote_pack.pack, false)?.expect("the remote is merged").merged);

    let (pushed, pack) = push(&mut rig, Some(remote_oid))?;
    let [local_oid, merged_oid] = parents_in(&pack, pushed.new_oid)[..] else {
        panic!("the merge is sent, its two parents named");
    };
    assert_eq!(merged_oid, remote_oid);
    assert_eq!(parents_in(&pack, local_oid), [base_oid], "the local commit is sent beneath it");

    Ok(())
}

#[test]
fn a_journal_that_named_the_heads_own_commit_as_the_remotes_still_pushes_it() -> Result<(), Unheard> {
    // Catches a fold that believes the events a journal may hold: of a pull that found nothing new and named the local
    // tip by the remote's commit, and of the push after it, which sent nothing and named it so again.
    let mut rig = synced_rig()?;
    let (_, base, base_oid, base_pack) = make_single_commit_pack(&[("a.txt", b"a")], "Base\n");
    assert!(pull(&mut rig, base_oid, &base_pack, true)?.expect("the base is pulled").updated);
    let mut batch = Batch::new();
    let local = stage_commit(&mut batch, "b.txt", vec![base], None);
    for direction in [GitSyncDirection::Pull, GitSyncDirection::Push] {
        let head = Symbol::new(SYNCED_HEAD);
        let names = SyncedNames::Untold;
        let told = GitSynced { direction, head, remote_oid: base_oid, bloomery_commit: local, updated: false, names };
        batch.event(&told, Cause::Seed).expect("the sync is told");
    }
    land(&mut rig, batch, local)?;
    assert_eq!(last_synced(&mut rig)?, (Some(base), Some(base_oid)));

    let (pushed, pack) = push(&mut rig, Some(base_oid))?;
    assert_eq!(parents_in(&pack, pushed.new_oid), [base_oid], "the local commit is sent");

    Ok(())
}

/// The pack of a remote that holds every object of `packs` and one commit more by Grace, over the commit `over` and of its
/// tree: that commit's name, and the pack.
fn with_one_more(packs: &[&DecodedPack], over: GitOid) -> (GitOid, Vec<u8>) {
    let mut objects: Vec<PackObject> =
        packs.iter().flat_map(|pack| pack.iter()).map(|(_, object)| object.clone()).collect();
    let commit = packs.iter().find_map(|pack| pack.get(over)).expect("a pack holds the commit");
    let commit = decode_commit(&commit.body).expect("a commit");
    let next = GitCommit { parents: vec![over], message: Str::from_static("One more\n"), ..commit };
    let next = PackObject { kind: ObjectKind::Commit, body: encode_commit(&next) };
    let oid = next.oid();
    objects.push(next);

    (oid, encode_pack(&objects).expect("the remote's pack"))
}

#[test]
fn a_commit_over_a_pushed_one_is_fast_forwarded_to() -> Result<(), Unheard> {
    // Catches a pushed commit, written with the configured identity, read back as another commit, so a remote strictly
    // ahead is refused as diverged, and one begun by a push shares no commit with its own head at all.
    let mut rig = synced_rig()?;
    let mut batch = Batch::new();
    let first = stage_commit(&mut batch, "a.txt", Vec::new(), Some("bloomery"));
    let second = stage_commit(&mut batch, "b.txt", vec![first], Some("bloomery"));
    land(&mut rig, batch, second)?;
    let (pushed, pack) = push(&mut rig, None)?;
    let (ahead_oid, ahead) = with_one_more(&[&pack], pushed.new_oid);

    let pulled = pull(&mut rig, ahead_oid, &ahead, true)?.expect("the remote is ahead");

    assert!(pulled.updated && !pulled.merged);
    assert_eq!(artifact::<Commit>(&mut rig.harness, pulled.bloomery_commit)?.parents, [second]);

    Ok(())
}

#[test]
fn a_merge_of_a_branch_that_forked_before_the_last_sync_is_pushed_after_a_restart() -> Result<(), Unheard> {
    // Catches a push that knows the Git names of the commits its syncs ended at alone, so a branch forked from one pushed
    // beneath another is refused or sent from its root; and names kept in memory and not read back from the journal.
    let mut rig = synced_rig()?;
    let (_, base, base_oid, base_pack) = make_single_commit_pack(&[("a.txt", b"a")], "Base\n");
    assert!(pull(&mut rig, base_oid, &base_pack, true)?.expect("the base is pulled").updated);
    let mut batch = Batch::new();
    let first = stage_commit(&mut batch, "b.txt", vec![base], Some("bloomery"));
    let second = stage_commit(&mut batch, "c.txt", vec![first], Some("bloomery"));
    land(&mut rig, batch, second)?;
    let (pushed, pack) = push(&mut rig, Some(base_oid))?;
    let first_oid = parents_in(&pack, pushed.new_oid);

    let mut rig = GitRig::with_vault(rig.vault)?;
    let mut batch = Batch::new();
    let side = stage_commit(&mut batch, "x.txt", vec![first], Some("bloomery"));
    let merge = stage_commit(&mut batch, "m.txt", vec![second, side], Some("bloomery"));
    land(&mut rig, batch, merge)?;
    let (merged, pack) = push(&mut rig, Some(pushed.new_oid))?;

    let [main_oid, side_oid] = parents_in(&pack, merged.new_oid)[..] else {
        panic!("the merge names both its parents");
    };
    assert_eq!(main_oid, pushed.new_oid);
    assert_eq!(parents_in(&pack, side_oid), first_oid, "the side is sent over the commit it forked from");
    assert!(pack.get(first_oid[0]).is_none(), "which is not sent again");

    Ok(())
}

#[test]
fn a_remote_whose_history_was_rewritten_is_merged_and_sent_what_it_dropped() -> Result<(), Unheard> {
    // Catches a push that takes a commit the remote once held for one it still holds: the merge then names a parent the
    // rewritten remote does not have, and is refused.
    let mut rig = synced_rig()?;
    let (mut store, base, base_oid, base_pack) = make_single_commit_pack(&[("a.txt", b"a")], "Base\n");
    assert!(pull(&mut rig, base_oid, &base_pack, true)?.expect("the base is pulled").updated);
    let mut batch = Batch::new();
    let dropped = stage_commit(&mut batch, "b.txt", vec![base], Some("bloomery"));
    land(&mut rig, batch, dropped)?;
    push(&mut rig, Some(base_oid))?;

    let rewritten = remote_commit(&mut store, "r.txt", vec![base]);
    let rewritten =
        export_pack_range_with_options(None, rewritten, None, RECORDED_AT_MILLIS, &store, &GitExportOptions::default())
            .expect("pack");
    assert!(pull(&mut rig, rewritten.tip_oid, &rewritten.pack, true)?.is_err(), "the histories have diverged");
    assert!(pull(&mut rig, rewritten.tip_oid, &rewritten.pack, false)?.expect("they merge").merged);

    let (pushed, pack) = push(&mut rig, Some(rewritten.tip_oid))?;
    let [dropped_oid, rewritten_oid] = parents_in(&pack, pushed.new_oid)[..] else {
        panic!("the merge names both its parents");
    };
    assert_eq!(rewritten_oid, rewritten.tip_oid);
    assert_eq!(parents_in(&pack, dropped_oid), [base_oid], "the commit dropped is sent again");

    Ok(())
}

#[test]
fn a_history_synced_before_names_were_kept_is_named_by_its_next_pull() -> Result<(), Unheard> {
    // Catches a journal from before names were kept whose push is refused for good, or sends the remote a second copy of
    // its own history, when a branch forked from a commit no sync ended at is merged.
    let mut rig = synced_rig()?;
    let (mut store, mut batch) = (MemoryStore::new(), Batch::new());
    let root = remote_commit(&mut store, "a.txt", Vec::new());
    let pulled = remote_commit(&mut store, "b.txt", vec![root]);
    let pulled_pack =
        export_pack_range_with_options(None, pulled, None, RECORDED_AT_MILLIS, &store, &GitExportOptions::default())
            .expect("pack");
    let root_oid =
        parents_in(&decode_pack(&pulled_pack.pack, &PackLimits::default()).expect("pack"), pulled_pack.tip_oid);
    land_tree_and_commits(&store, pulled, &mut batch).expect("the history pulled is staged");
    for file in ["a.txt", "b.txt"] {
        batch.stage(&Blob(file.as_bytes().to_vec())).expect("blob");
    }
    let sent = stage_commit(&mut batch, "c.txt", vec![pulled], Some("bloomery"));
    let pushed = stage_commit(&mut batch, "d.txt", vec![sent], Some("bloomery"));
    for (file, parent) in [("c.txt", pulled), ("d.txt", sent)] {
        let blob = store.write_blob(&Blob(file.as_bytes().to_vec())).expect("blob");
        let tree = store.write_tree(&Tree::new(BTreeMap::from([(name(file), Node::File(blob))]))).expect("tree");
        let author = Some(Str::from_static("bloomery"));
        store
            .write_commit(&Commit { tree, parents: vec![parent], message: Str::from_static("A change\n"), author })
            .expect("commit");
    }
    let identity = GitIdentity { name: Str::from_static("Ada Lovelace"), email: Str::from_static("ada@example.com") };
    let options = GitExportOptions { identity_override: Some(identity), ..GitExportOptions::default() };
    let (from, oid) = (Some(pulled), Some(pulled_pack.tip_oid));
    let pushed_pack = export_pack_range_with_options(from, pushed, oid, RECORDED_AT_MILLIS, &store, &options)
        .expect("the pack pushed");

    // What the journal holds of that pull and that push, as they were told then.
    let tracking = Head::<Commit>::new(Symbol::new("git/remote/project/synced"));
    batch.event(&tracking.move_to(pulled).into_event(), Cause::Seed).expect("the fetch is told");
    let syncs =
        [(GitSyncDirection::Pull, pulled_pack.tip_oid, pulled), (GitSyncDirection::Push, pushed_pack.tip_oid, pushed)];
    for (direction, remote_oid, bloomery_commit) in syncs {
        let (head, names) = (Symbol::new(SYNCED_HEAD), SyncedNames::Untold);
        let told = GitSynced { direction, head, remote_oid, bloomery_commit, updated: true, names };
        batch.event(&told, Cause::Seed).expect("the sync is told");
    }
    let side = stage_commit(&mut batch, "x.txt", vec![root], None);
    let merge = stage_commit(&mut batch, "m.txt", vec![pushed, side], None);
    land(&mut rig, batch, merge)?;

    let refused = rig.call_tool(&PushGitRemote { head: Str::from_static(SYNCED_HEAD), force: false })?;
    assert!(refused.as_ref().is_err_and(|why| why.contains("pull first")), "{refused:?}");

    let limits = PackLimits::default();
    let packs = [&pulled_pack.pack, &pushed_pack.pack].map(|pack| decode_pack(pack, &limits).expect("pack"));
    let objects: Vec<PackObject> =
        packs.iter().flat_map(|pack| pack.iter()).map(|(_, object)| object.clone()).collect();
    let whole = encode_pack(&objects).expect("the remote's pack");
    assert!(!pull(&mut rig, pushed_pack.tip_oid, &whole, true)?.expect("nothing is new").updated);

    let (merged, pack) = push(&mut rig, Some(pushed_pack.tip_oid))?;
    let [main_oid, side_oid] = parents_in(&pack, merged.new_oid)[..] else {
        panic!("the merge names both its parents");
    };
    assert_eq!(main_oid, pushed_pack.tip_oid);
    assert_eq!(parents_in(&pack, side_oid), root_oid, "the side is sent over the commit it forked from");

    Ok(())
}

#[test]
fn a_history_whose_names_outgrow_a_piece_of_mail_is_pushed_and_pulled() -> Result<(), Unheard> {
    // Catches the Git names of a history sent as a list in mail, which an engine reads no more than so many bytes of: a
    // push that names more commits than that is never answered, and every pull after it, or of as long a history, fails.
    const COMMITS: usize = 1_400;
    let small = || GitRig::with(Arc::new(Memory::default()), ARENA_BYTES).and_then(follow_remote);
    assert!(COMMITS * size_of::<NamedCommit>() > ARENA_BYTES, "the names outgrow a piece of mail");

    let mut rig = small()?;
    let mut batch = Batch::new();
    let root = stage_commit(&mut batch, "a.txt", Vec::new(), Some("bloomery"));
    let tip = (1..COMMITS).fold(root, |parent, _| stage_commit(&mut batch, "a.txt", vec![parent], Some("bloomery")));
    land(&mut rig, batch, tip)?;
    let (pushed, pack) = push(&mut rig, None)?;
    let (ahead_oid, ahead) = with_one_more(&[&pack], pushed.new_oid);
    let pulled = pull(&mut rig, ahead_oid, &ahead, true)?.expect("the remote is ahead");
    assert_eq!(artifact::<Commit>(&mut rig.harness, pulled.bloomery_commit)?.parents, [tip]);

    let mut rig = small()?;
    assert!(pull(&mut rig, ahead_oid, &ahead, true)?.expect("the whole history is pulled").updated);
    assert!(!pull(&mut rig, ahead_oid, &ahead, true)?.expect("nothing is new").updated);

    Ok(())
}
