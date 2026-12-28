//! The bare engine the handler's tests run on: `Tcp`, the HTTP root, and `Tls`, its connections carried by the
//! outside, its sessions made by a scripted connector, and a store that keeps the secret the tests send, as the HTTP
//! client's own tests run it (ADR-0036, ADR-0066, ADR-0067).

use aethereal_actor::{Actor, ActorRef, Declared, Root, Services, Table};
use aethereal_data::{ActorPath, PathSegment, Str, bounded};
use aethereal_http::{Http, HttpSettings};
use aethereal_secrets::{
    MemorySecretStore, SecretInput, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretStore,
};
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use aethereal_tcp::{SocketAddress, Tcp, TcpConfig};
use aethereal_tls::scripted::{Carrying, ScriptedConnector};
use aethereal_tls::{Tls, TlsConfig, TlsConnector, TlsSettings};
use core::num::NonZeroUsize;
use std::sync::Arc;

/// Where each test's wire reached.
pub const PEER: SocketAddress = SocketAddress::V4 { octets: [192, 0, 2, 7], port: 443 };

/// The secret the tests send: long enough to be scrubbed, and holding bytes a URL encodes.
pub const SECRET: &[u8] = b"sk-ant/test+key=42";

/// A bare engine running `Tcp`, the HTTP root, and `Tls`, whose host serves `services` and a scripted TLS connector.
pub fn harness(services: Services) -> Result<Harness<Bench>, Unheard> {
    let services = services.with::<dyn TlsConnector>(Arc::new(ScriptedConnector::new()));
    let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
    let tcp = TcpConfig {
        interface: bounded!("127.0.0.1"),
        most_listeners: 1,
        most_connections: 1,
        most_unsent_bytes: 1 << 20,
    };
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 26, 0)
        .with_jobs(jobs)
        .add_root::<Tcp>(&(), tcp)
        .and_then(|setup| setup.add_root::<Http>(&(), HttpSettings::default()));
    let Ok(setup) = setup else {
        panic!("the roots are made");
    };
    let mut harness = Harness::bare(setup.ready())?;
    harness.add_root::<Tls>(&(), TlsConfig::carried(TlsSettings::default(), harness.protocol::<Carrying>()))?;

    Ok(harness)
}

/// A store keeping `secret` as `anthropic/api-key`, allowed in `scopes`.
pub fn store(secret: &[u8], scopes: &[&str]) -> MemorySecretStore {
    let store = MemorySecretStore::new();
    let Ok(name) = SecretName::new("anthropic/api-key") else {
        panic!("the name conforms");
    };
    let Ok(input) = SecretInput::new(secret.to_vec()) else {
        panic!("a secret has bytes");
    };
    let allowed_scopes = scopes
        .iter()
        .map(|text| SecretScope::new(text).unwrap_or_else(|_| panic!("the scope {text} conforms")))
        .collect();
    let kept =
        store.put(name, input, SecretPolicy { allowed_scopes, description: Str::empty() }, SecretRetention::Ephemeral);
    assert!(kept.is_ok(), "the store keeps the secret");

    store
}

/// The root of type `T` keyed `key`, which stands.
pub fn keyed<T: Actor<Key = u64> + Root>(harness: &mut Harness<Bench>, key: u64) -> ActorRef<T> {
    let path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let Some(seated) = Steps::engine(harness.host()).table().found(&path, Declared::of::<T>().key()) else {
        panic!("the root {} keyed {key} stands", T::NAME);
    };

    ActorRef::found(seated)
}
