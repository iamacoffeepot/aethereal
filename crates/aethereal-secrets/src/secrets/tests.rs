//! The root on a bare engine whose jobs run inline over an in-memory store, or over none: the outside asks what anyone
//! may, and a test's native writer asks what only an admin may (ADR-0036).

use super::*;
use crate::{MemorySecretStore, SecretInput, SecretMeta, SecretName, SecretPolicy, SecretRetention, SecretScope};
use crate::{SecretSource, SecretStore, SecretVersion};
use aethereal_actor::{ActorRef, Bytes, Declared, Held, Root, Services, Table, Unanswered, path};
use aethereal_data::{ActorPath, Bound, PathSegment, Str};
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use core::num::NonZeroUsize;
use std::sync::Arc;

/// What a test tells its writer to ask the root.
#[derive(Debug, Bound)]
#[kind(name = "aether.test.secrets.order")]
enum Order {
    /// Put the blob `bytes` as the secret `name`, allowed in `scopes`.
    Put { name: SecretName, bytes: Bytes, scopes: Vec<SecretScope>, retention: SecretRetention },
    /// Govern `name` by a policy allowing `scopes`.
    UpdatePolicy { name: SecretName, scopes: Vec<SecretScope> },
    /// Forget `name`.
    Delete { name: SecretName },
}

/// What a writer heard back from the root.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.secrets.heard")]
enum Heard {
    Written(SecretWritten),
    Deleted(SecretDeleted),
    /// The root did not answer: it refused the mail, as from an actor it does not list.
    Unanswered(Unanswered),
}

/// What a writer keeps for a write it asked: the test's order it answers with what it heard.
#[derive(Debug, Bound)]
#[kind(name = "aether.test.secrets.asking")]
struct Asking {
    held: Held<Heard>,
}

/// What a writer is made from: nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.secrets.writer_config")]
struct WriterConfig;

/// A native actor that asks the root what the test orders, and answers the order with what it heard back.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.secrets.writer")]
struct Writer;

#[actor(key = u64, depends(Secrets))]
impl Writer {
    fn begin(_: WriterConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn order(&mut self, order: Order, turn: &mut Turn<'_, Self>) -> Result<Later<Heard>, Fault> {
        let (held, later) = turn.hold();
        let asking = Asking { held };
        match order {
            Order::Put { name, bytes, scopes, retention } => {
                let bytes = turn.read(&bytes).to_vec();
                let input = match SecretInput::new(bytes) {
                    Ok(input) => input,
                    Err(why) => return Err(Fault::new(&why)?),
                };
                let input = turn.keep(input)?;
                let input = turn.give(input)?;
                let put = PutSecret { name, input, policy: allowing(scopes), retention };
                turn.to(path::<Secrets>(())).ask(&put, &asking)?;
            }
            Order::UpdatePolicy { name, scopes } => {
                let update = UpdateSecretPolicy { name, policy: allowing(scopes) };
                turn.to(path::<Secrets>(())).ask(&update, &asking)?;
            }
            Order::Delete { name } => {
                turn.to(path::<Secrets>(())).ask(&DeleteSecret { name }, &asking)?;
            }
        }

        Ok(later)
    }

    #[answer]
    fn written(
        &mut self,
        (answered, Asking { held }): (Answered<SecretWritten>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let heard = match answered {
            Answered::Yes(written) => Heard::Written(written),
            Answered::No(why) => Heard::Unanswered(why),
        };
        turn.answer(held, &heard)?;

        Ok(())
    }

    #[answer]
    fn deleted(
        &mut self,
        (answered, Asking { held }): (Answered<SecretDeleted>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let heard = match answered {
            Answered::Yes(deleted) => Heard::Deleted(deleted),
            Answered::No(why) => Heard::Unanswered(why),
        };
        turn.answer(held, &heard)?;

        Ok(())
    }
}

/// A native actor type no test lists as an admin but one that lists it in the writer's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.secrets.bystander")]
struct Bystander;

#[actor]
impl Bystander {
    fn begin(bystander: Self) -> Result<Self, Fault> {
        Ok(bystander)
    }
}

/// A policy allowing `scopes`, described as the tests describe every secret.
fn allowing(scopes: Vec<SecretScope>) -> SecretPolicy {
    SecretPolicy { allowed_scopes: scopes, description: Str::from_static("a test's secret") }
}

/// The name `text` spells.
fn name(text: &str) -> SecretName {
    let Ok(name) = SecretName::new(text) else {
        panic!("`{text}` is a name");
    };

    name
}

/// The scope `text` spells.
fn scope(text: &str) -> SecretScope {
    let Ok(scope) = SecretScope::new(text) else {
        panic!("`{text}` is a scope");
    };

    scope
}

const API: &str = "https:api.anthropic.com";
const KEY: &str = "anthropic/api-key";
const BYTES: &[u8] = b"sk-ant-0123456789";

/// The root, made from `config`, over a host that serves `store` to its jobs, or no store, and a writer keyed 0.
struct Rig {
    harness: Harness<Bench>,
    secrets: ActorRef<Secrets>,
    writer: ActorRef<Writer>,
}

impl Rig {
    fn new(config: SecretsConfig, store: Option<MemorySecretStore>) -> Result<Self, Unheard> {
        let serve = |store: MemorySecretStore| Services::none().with::<dyn SecretStore>(Arc::new(store));
        let services = store.map_or_else(Services::none, serve);
        let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 24, 0).with_jobs(jobs).ready();
        let mut harness = Harness::bare(engine)?;
        harness.add_root::<Secrets>(&(), config)?;
        harness.add_root::<Writer>(&0, WriterConfig)?;
        let secrets = harness.root::<Secrets>();
        let writer = keyed(&mut harness, 0);

        Ok(Self { harness, secrets, writer })
    }

    /// The rig over an empty store, its writer listed as the one admin.
    fn admitted() -> Result<Self, Unheard> {
        Self::new(SecretsConfig::default().with_admin::<Writer>(), Some(MemorySecretStore::new()))
    }

    /// What the writer heard back from the root once it has carried out `order`.
    fn order(&mut self, order: &Order) -> Result<Heard, Unheard> {
        let asked = self.harness.ask(self.writer, order)?;
        let Answered::Yes(heard) = self.harness.answer(asked)? else {
            panic!("the writer answers every order");
        };

        Ok(heard)
    }

    /// What the root answers the outside's list.
    fn list(&mut self) -> Result<SecretsListed, Unheard> {
        let asked = self.harness.ask(self.secrets, &ListSecrets)?;
        let Answered::Yes(listed) = self.harness.answer(asked)? else {
            panic!("the root answers any list");
        };

        Ok(listed)
    }

    /// What the root answers the outside's description of `name`.
    fn describe(&mut self, name: SecretName) -> Result<SecretDescribed, Unheard> {
        let asked = self.harness.ask(self.secrets, &DescribeSecret { name })?;
        let Answered::Yes(described) = self.harness.answer(asked)? else {
            panic!("the root answers any description");
        };

        Ok(described)
    }
}

/// The root of type `T` keyed `key`.
fn keyed<T: Actor<Key = u64> + Root>(harness: &mut Harness<Bench>, key: u64) -> ActorRef<T> {
    let path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let Some(seated) = Steps::engine(harness.host()).table().found(&path, Declared::of::<T>().key()) else {
        panic!("the root {} keyed {key} stands", T::NAME);
    };

    ActorRef::found(seated)
}

impl Rig {
    /// The writer's order to put [`BYTES`] as [`KEY`], allowed at [`API`], the bytes put as a blob.
    fn put_key(&mut self) -> Result<Order, Unheard> {
        let bytes = self.harness.put(BYTES.to_vec())?;

        Ok(Order::Put { name: name(KEY), bytes, scopes: vec![scope(API)], retention: SecretRetention::Persistent })
    }
}

#[test]
fn anyone_lists_and_describes_what_the_store_knows_without_bytes() -> Result<(), Unheard> {
    // Catches a list or description guarded as a write is, so a program could not check the secrets its graph needs,
    // and one answered from anything but the store.
    let store = MemorySecretStore::new();
    let input = SecretInput::new(BYTES.to_vec()).map_err(|_| Unheard::NoMail)?;
    let _ = store.put(name(KEY), input, allowing(vec![scope(API)]), SecretRetention::Ephemeral);
    let mut rig = Rig::new(SecretsConfig::default(), Some(store))?;
    let meta = SecretMeta {
        name: name(KEY),
        version: SecretVersion(1),
        policy: allowing(vec![scope(API)]),
        source: SecretSource::Ephemeral,
    };

    assert_eq!(rig.list()?, SecretsListed(Ok(vec![meta.clone()])));
    assert_eq!(rig.describe(name(KEY))?, SecretDescribed(Ok(Some(meta))));
    assert_eq!(rig.describe(name("github/pat"))?, SecretDescribed(Ok(None)));

    Ok(())
}

#[test]
fn a_listed_admin_puts_updates_and_deletes_a_secret() -> Result<(), Unheard> {
    // Catches a write whose input the root fails to pass on to its job, a policy update or delete that never reaches
    // the store, and answers that drift from what the store did.
    let mut rig = Rig::admitted()?;

    let put_key = rig.put_key()?;
    let put = rig.order(&put_key)?;
    let updated = rig.order(&Order::UpdatePolicy { name: name(KEY), scopes: vec![scope("https:api.example")] })?;
    let listed = rig.list()?;
    let deleted = rig.order(&Order::Delete { name: name(KEY) })?;

    assert_eq!(put, Heard::Written(SecretWritten(Ok(SecretVersion(1)))));
    assert_eq!(updated, Heard::Written(SecretWritten(Ok(SecretVersion(2)))));
    let SecretsListed(Ok(metas)) = listed else {
        panic!("the store lists");
    };
    assert_eq!(
        metas.iter().map(|meta| meta.policy.clone()).collect::<Vec<_>>(),
        [allowing(vec![scope("https:api.example")])]
    );
    assert_eq!(metas.iter().map(|meta| meta.source).collect::<Vec<_>>(), [SecretSource::Vault]);
    assert_eq!(deleted, Heard::Deleted(SecretDeleted(Ok(true))));
    assert_eq!(rig.list()?, SecretsListed(Ok(Vec::new())));

    Ok(())
}

#[test]
fn writes_from_a_native_actor_not_listed_are_refused_and_change_nothing() -> Result<(), Unheard> {
    // Catches a guard that admits any native actor, or any when it lists none, so an actor the host did not list could
    // replace a key, widen its scopes toward a host of its choosing, or delete it.
    for config in [SecretsConfig::default(), SecretsConfig::default().with_admin::<Bystander>()] {
        let store = MemorySecretStore::new();
        let input = SecretInput::new(b"sk-ant-original-key".to_vec()).map_err(|_| Unheard::NoMail)?;
        let _ = store.put(name(KEY), input, allowing(vec![scope(API)]), SecretRetention::Persistent);
        let mut rig = Rig::new(config, Some(store))?;
        let before = rig.list()?;

        let put_key = rig.put_key()?;
        let put = rig.order(&put_key)?;
        let widened = rig.order(&Order::UpdatePolicy { name: name(KEY), scopes: vec![scope("https:evil.example")] })?;
        let deleted = rig.order(&Order::Delete { name: name(KEY) })?;

        assert_eq!(put, Heard::Unanswered(Unanswered::Unreadable));
        assert_eq!(widened, Heard::Unanswered(Unanswered::Unreadable));
        assert_eq!(deleted, Heard::Unanswered(Unanswered::Unreadable));
        assert_eq!(rig.list()?, before);
        assert_eq!(rig.harness.resources(rig.secrets), 0, "the refused input is dropped, not kept");
    }

    Ok(())
}

#[test]
fn a_host_that_serves_no_store_answers_every_request_unavailable() -> Result<(), Unheard> {
    // Catches a job that faults, or answers as an empty store would, when the host serves none: a program would read
    // its secrets as missing rather than the host as unprovisioned.
    let mut rig = Rig::new(SecretsConfig::default().with_admin::<Writer>(), None)?;

    assert_eq!(rig.list()?, SecretsListed(Err(SecretError::Unavailable)));
    assert_eq!(rig.describe(name(KEY))?, SecretDescribed(Err(SecretError::Unavailable)));
    let put_key = rig.put_key()?;
    assert_eq!(rig.order(&put_key)?, Heard::Written(SecretWritten(Err(SecretError::Unavailable))));
    assert_eq!(
        rig.order(&Order::Delete { name: name(KEY) })?,
        Heard::Deleted(SecretDeleted(Err(SecretError::Unavailable)))
    );

    Ok(())
}
