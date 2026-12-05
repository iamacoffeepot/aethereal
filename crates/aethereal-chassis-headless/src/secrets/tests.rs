//! The native store of secrets, its vault on disk and its tiers asked as the secrets root's jobs ask them, and the root
//! bootstrapped on the headless host over it (ADR-0067).
#![allow(
    clippy::disallowed_methods,
    reason = "a test makes, reads, and tampers with its own files, outside the engine"
)]

use super::*;
use crate::Headless;
use aethereal_actor::{Answered, Tick, Unanswered};
use aethereal_data::Str;
use aethereal_secrets::{DeleteSecret, DescribeSecret, ListSecrets, SecretDescribed, Secrets, SecretsListed};
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Harness, Unheard};
use std::path::PathBuf;
use std::{env, fs, process};

/// A directory named for `test`, removed when dropped: where a test keeps its vault, its keys, and its credentials.
pub(in crate::secrets) struct Dir(PathBuf);

impl Dir {
    /// An empty directory for `test`.
    pub(in crate::secrets) fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-secrets-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);
        assert!(fs::create_dir_all(&root).is_ok(), "the test's directory is made");

        Self(root)
    }

    /// The path of `name` within it.
    pub(in crate::secrets) fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The path of `name` within it, as settings name a path.
    pub(in crate::secrets) fn named(&self, name: &str) -> String {
        self.path(name).display().to_string()
    }

    /// Writes `bytes` as the file `name` within it, its mode `mode` where the host keeps modes, and answers its path.
    fn file(&self, name: &str, bytes: &[u8], mode: u32) -> PathBuf {
        let path = self.path(name);
        assert!(fs::write(&path, bytes).is_ok(), "the test's file `{name}` is written");
        set_mode(&path, mode);

        path
    }

    /// Writes the master key `byte` repeated as the keyfile `name`, `0600`, and answers its path as settings name it.
    fn keyfile(&self, name: &str, byte: u8) -> String {
        self.file(name, &[byte; 32], 0o600).display().to_string()
    }

    /// Settings keeping the vault `vault.bin` within it, its master key the keyfile `name`.
    fn vaulted(&self, keyfile: &str) -> SecretsBootSettings {
        SecretsBootSettings {
            vault_path: Some(self.named("vault.bin")),
            kek_file: Some(keyfile.to_owned()),
            ..SecretsBootSettings::default()
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Sets the mode of the file at `path` to `mode`.
#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;

    assert!(fs::set_permissions(path, fs::Permissions::from_mode(mode)).is_ok(), "the test's file's mode is set");
}

/// A host with no Unix modes keeps none to set.
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) {}

/// The name `text` spells.
pub(in crate::secrets) fn name(text: &str) -> SecretName {
    let Ok(name) = SecretName::new(text) else {
        panic!("`{text}` is a name");
    };

    name
}

/// The scope `text` spells.
pub(in crate::secrets) fn scope(text: &str) -> SecretScope {
    let Ok(scope) = SecretScope::new(text) else {
        panic!("`{text}` is a scope");
    };

    scope
}

/// A policy allowing `scopes`, described as the tests describe every secret.
fn allowing(scopes: &[&str]) -> SecretPolicy {
    SecretPolicy {
        allowed_scopes: scopes.iter().map(|text| scope(text)).collect(),
        description: Str::from_static("a test's secret"),
    }
}

/// `bytes` as an input.
fn input(bytes: &[u8]) -> SecretInput {
    let Ok(input) = SecretInput::new(bytes.to_vec()) else {
        panic!("a test's secret is not empty");
    };

    input
}

/// The master key `byte` repeated.
fn key(byte: u8) -> MasterKey {
    let Some(key) = MasterKey::parse(&[byte; 32]) else {
        panic!("32 bytes are a key");
    };

    key
}

/// The store `settings` describe, which opens.
pub(in crate::secrets) fn opened(settings: &SecretsBootSettings) -> NativeSecretStore {
    match NativeSecretStore::open(settings) {
        Ok(store) => store,
        Err(why) => panic!("the store opens: {why}"),
    }
}

/// What `store` lends of the secret `name` for a use in `scope`: a copy of the bytes the closure saw, the test's own.
#[allow(clippy::disallowed_methods, reason = "a test reads back the secret it kept")]
pub(in crate::secrets) fn used(
    store: &NativeSecretStore,
    name: &SecretName,
    scope: &SecretScope,
) -> Result<Vec<u8>, SecretError> {
    let mut seen = None;
    store.use_secret(name, scope, &mut |bytes| seen = Some(bytes.to_vec()))?;
    let Some(seen) = seen else {
        panic!("a use that succeeds calls its closure");
    };

    Ok(seen)
}

/// Whether a use of `name` in `scope` failed as `why` without calling its closure.
#[allow(clippy::disallowed_methods, reason = "a test checks that a refused use lends nothing")]
fn refused(store: &NativeSecretStore, name: &SecretName, scope: &SecretScope, why: SecretError) -> bool {
    let mut called = false;
    let result = store.use_secret(name, scope, &mut |_| called = true);

    result == Err(why) && !called
}

/// The store's put of `bytes` as `name`, allowed in `scopes`, kept as `retention`.
fn put(
    store: &NativeSecretStore,
    text: &str,
    bytes: &[u8],
    scopes: &[&str],
    retention: SecretRetention,
) -> Result<SecretVersion, SecretError> {
    store.put(name(text), input(bytes), allowing(scopes), retention)
}

/// The bytes of the file at `path`.
pub(in crate::secrets) fn bytes_of(path: &Path) -> Vec<u8> {
    let Ok(bytes) = fs::read(path) else {
        panic!("{} is read", path.display());
    };

    bytes
}

/// Where `needle` is in `haystack`, which holds it once.
fn place(haystack: &[u8], needle: &[u8]) -> usize {
    let mut found = haystack.windows(needle.len()).enumerate().filter(|(_, window)| *window == needle);
    let (Some((at, _)), None) = (found.next(), found.next()) else {
        panic!("the file holds what is tampered with once");
    };

    at
}

/// `bytes` with the run `from`, found once, replaced by the equally long `to`.
fn replaced(mut bytes: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = place(&bytes, from);
    bytes[at..at + from.len()].copy_from_slice(to);

    bytes
}

/// `bytes` with the equally long runs `one` and `other`, each found once, in each other's place.
fn swapped(bytes: Vec<u8>, one: &[u8], other: &[u8]) -> Vec<u8> {
    let at_other = place(&bytes, other);
    let mut bytes = replaced(bytes, one, other);
    bytes[at_other..at_other + other.len()].copy_from_slice(one);

    bytes
}

const API: &str = "https:api.example.com";
const KEY: &str = "example/api-key";
const BYTES: &[u8] = b"sk-test-0123456789";

#[test]
fn a_master_key_is_read_as_its_bytes_or_its_hexadecimal_digits_alone() {
    // Catches a key read from hexadecimal digits with its line end kept or one nibble off, raw bytes read as digits,
    // and a file that is neither, such as a key a byte short or with a stray character, taken as a key.
    let raw: Vec<u8> = (0..32).collect();
    let hex = String::from("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
    let Some(from_raw) = MasterKey::parse(&raw) else {
        panic!("32 bytes are a key");
    };
    for spelled in [hex.clone(), format!("{hex}\n"), format!("{hex}\r\n"), hex.to_uppercase()] {
        let Some(from_hex) = MasterKey::parse(spelled.as_bytes()) else {
            panic!("`{spelled:?}` is a key");
        };
        assert_eq!(from_hex.bytes(), from_raw.bytes(), "`{spelled:?}`");
    }

    let short = &raw[..31];
    let odd = format!("{}g", &hex[..63]);
    let two_ends = format!("{hex}\n\n");
    let spaced = format!(" {hex}");
    for bad in [short, &hex.as_bytes()[..62], odd.as_bytes(), two_ends.as_bytes(), spaced.as_bytes(), b""] {
        assert!(MasterKey::parse(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn a_new_master_key_is_its_owners_alone_never_replaced_unforced_and_reads_back() {
    // Catches a new key written with the umask's mode, readable to every user of the machine; one written over a key
    // already there without leave, losing the only key a vault opens with; a forced write that keeps the old key; a
    // key spelled other than `MasterKey::read` reads it; and a key's directory not made.
    let dir = Dir::new("new-key");
    let path = dir.path("keys/master.key");
    let made = MasterKey::write_new(&path, false);
    let first = bytes_of(&path);
    let unforced = MasterKey::write_new(&path, false);
    let kept = bytes_of(&path);
    let forced = MasterKey::write_new(&path, true);
    let second = bytes_of(&path);

    assert!(made.is_ok(), "{made:?}");
    assert!(matches!(unforced, Err(SecretsUnopened::Occupied { .. })), "{unforced:?}");
    assert!(forced.is_ok(), "{forced:?}");
    assert_eq!(kept, first, "a refused write leaves the key there as it was");
    assert_ne!(second, first, "a forced write makes a new key");
    for spelled in [&first, &second] {
        let lowercase_digits = spelled[..64].iter().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        assert!(spelled.len() == 65 && lowercase_digits && spelled[64] == b'\n', "{spelled:?}");
    }
    let read = MasterKey::read(&path);
    assert!(
        read.as_ref().is_ok_and(|key| MasterKey::parse(&second).is_some_and(|parsed| parsed.bytes() == key.bytes()))
    );
    assert!(!dir.path("keys/master.key.tmp").exists(), "a forced write leaves no sibling behind");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let key_mode = fs::metadata(&path).map(|metadata| metadata.permissions().mode() & 0o777).ok();
        assert_eq!(key_mode, Some(0o600));
    }
}

#[test]
fn a_persistent_secret_outlives_its_store() {
    // Catches a vault that keeps a write in memory alone, writes metadata it does not read back as written, or seals
    // bytes that do not open after a restart.
    let dir = Dir::new("round-trip");
    let settings = dir.vaulted(&dir.keyfile("master.key", 1));
    let store = opened(&settings);
    let version = put(&store, KEY, BYTES, &[API], SecretRetention::Persistent);
    let listed = store.list();
    drop(store);

    let store = opened(&settings);
    let meta = SecretMeta {
        name: name(KEY),
        version: SecretVersion(1),
        policy: allowing(&[API]),
        source: SecretSource::Vault,
    };

    assert_eq!(version, Ok(SecretVersion(1)));
    assert_eq!(listed, Ok(vec![meta.clone()]));
    assert_eq!(store.list(), Ok(vec![meta.clone()]));
    assert_eq!(store.describe(&name(KEY)), Ok(Some(meta)));
    assert_eq!(used(&store, &name(KEY), &scope(API)), Ok(BYTES.to_vec()));
}

#[test]
fn a_vault_does_not_open_with_another_master_key() {
    // Catches a data key whose wrapping is not authenticated, so a vault opened with the wrong key reads its entries
    // as garbage, or makes a fresh data key over them.
    let dir = Dir::new("wrong-key");
    let path = dir.path("vault.bin");
    let made = FileVault::open(&path, &key(1)).map(|vault| vault.next_version());
    let other = FileVault::open(&path, &key(2)).map(|vault| vault.next_version());
    let again = FileVault::open(&path, &key(1)).map(|vault| vault.next_version());

    assert!(made.is_ok());
    assert!(matches!(other, Err(SecretsUnopened::WrongKey { .. })), "{other:?}");
    assert!(again.is_ok(), "the vault is left as it was");
}

#[test]
fn a_policy_widened_on_disk_does_not_open() {
    // Catches a policy kept beside an entry and not bound into its seal, so one who can write the vault file, and has
    // no key, could widen a secret's scopes toward a host of their choosing.
    let dir = Dir::new("policy-tamper");
    let settings = dir.vaulted(&dir.keyfile("master.key", 1));
    let store = opened(&settings);
    let _ = put(&store, KEY, BYTES, &["https:good.example"], SecretRetention::Persistent);
    drop(store);

    let vault = dir.path("vault.bin");
    let tampered = replaced(bytes_of(&vault), b"https:good.example", b"https:evil.example");
    assert!(fs::write(&vault, tampered).is_ok());
    let store = opened(&settings);

    assert_eq!(
        store.describe(&name(KEY)).map(|meta| meta.map(|meta| meta.policy)),
        Ok(Some(allowing(&["https:evil.example"])))
    );
    assert!(refused(&store, &name(KEY), &scope("https:evil.example"), SecretError::Io));
    assert!(refused(&store, &name(KEY), &scope("https:good.example"), SecretError::ScopeDenied));
}

#[test]
fn sealed_bytes_swapped_between_entries_do_not_open() {
    // Catches a seal that binds no name, so the bytes of one secret moved on disk into another's entry open as that
    // one, and are sent wherever its policy allows.
    let dir = Dir::new("swap");
    let path = dir.path("vault.bin");
    let Ok(mut vault) = FileVault::open(&path, &key(1)) else {
        panic!("the vault opens");
    };
    let put_a = vault.put(name("a"), b"secret-of-a-0001", allowing(&[API]), SecretVersion(1));
    let put_b = vault.put(name("b"), b"secret-of-b-0002", allowing(&[API]), SecretVersion(2));
    let (Some(a), Some(b)) = (vault.sealed(&name("a")).cloned(), vault.sealed(&name("b")).cloned()) else {
        panic!("both are sealed");
    };
    drop(vault);
    assert_eq!((put_a, put_b), (Ok(()), Ok(())));

    let tampered = swapped(swapped(bytes_of(&path), &a.ciphertext, &b.ciphertext), &a.nonce, &b.nonce);
    assert!(fs::write(&path, tampered).is_ok());
    let Ok(vault) = FileVault::open(&path, &key(1)) else {
        panic!("the vault opens");
    };

    assert_eq!(vault.opened(&name("a"), &scope(API)).map(|bytes| bytes.to_vec()), Err(SecretError::Io));
    assert_eq!(vault.opened(&name("b"), &scope(API)).map(|bytes| bytes.to_vec()), Err(SecretError::Io));
}

#[test]
fn a_secret_deleted_and_written_again_takes_a_later_version_across_restarts() {
    // Catches a version counted per name, or reset by a delete or a restart, so a secret written again under its name
    // repeats a version, and with it the authenticated data of a seal it once had.
    let dir = Dir::new("versions");
    let settings = dir.vaulted(&dir.keyfile("master.key", 1));
    let store = opened(&settings);
    let first = put(&store, KEY, BYTES, &[API], SecretRetention::Persistent);
    let deleted = store.delete(&name(KEY));
    let again = put(&store, KEY, BYTES, &[API], SecretRetention::Persistent);
    drop(store);

    let store = opened(&settings);
    let other = put(&store, "example/other", BYTES, &[API], SecretRetention::Persistent);
    let ephemeral = put(&store, "example/run", BYTES, &[API], SecretRetention::Ephemeral);

    assert_eq!(deleted, Ok(true));
    assert_eq!(
        [first, again, other, ephemeral],
        [SecretVersion(1), SecretVersion(2), SecretVersion(3), SecretVersion(4)].map(Ok)
    );
}

#[test]
fn a_policy_update_reseals_the_secret_under_its_new_policy() {
    // Catches an update that changes the policy kept in the clear and not the seal, so the secret no longer opens, or
    // one that keeps its version, so the old policy's seal and the new one's share authenticated data.
    let dir = Dir::new("update-policy");
    let settings = dir.vaulted(&dir.keyfile("master.key", 1));
    let store = opened(&settings);
    let _ = put(&store, KEY, BYTES, &["https:old.example"], SecretRetention::Persistent);
    let updated = store.update_policy(&name(KEY), allowing(&["https:new.example"]));
    let missing = store.update_policy(&name("example/none"), allowing(&[API]));
    drop(store);

    let store = opened(&settings);

    assert_eq!(updated, Ok(SecretVersion(2)));
    assert_eq!(missing, Err(SecretError::NotFound));
    assert_eq!(store.describe(&name(KEY)).map(|meta| meta.map(|meta| meta.version)), Ok(Some(SecretVersion(2))));
    assert!(refused(&store, &name(KEY), &scope("https:old.example"), SecretError::ScopeDenied));
    assert_eq!(used(&store, &name(KEY), &scope("https:new.example")), Ok(BYTES.to_vec()));
}

#[test]
fn a_new_master_key_rewraps_the_data_key_and_touches_no_entry() {
    // Catches a rotation that leaves the old key opening the vault, writes nothing, re-seals the entries under new
    // versions, or loses one.
    let dir = Dir::new("rotate");
    let settings = dir.vaulted(&dir.keyfile("old.key", 1));
    let store = opened(&settings);
    let _ = put(&store, "example/a", b"secret-of-a-0001", &[API], SecretRetention::Persistent);
    let _ = put(&store, "example/b", b"secret-of-b-0002", &[API], SecretRetention::Persistent);
    let before = store.list();
    let rotated = store.rotate_kek(&key(2));
    drop(store);

    let old = NativeSecretStore::open(&settings).map(|_| ());
    let store = opened(&dir.vaulted(&dir.keyfile("new.key", 2)));

    assert_eq!(rotated, Ok(()));
    assert!(matches!(old, Err(SecretsUnopened::WrongKey { .. })), "{old:?}");
    assert_eq!(store.list(), before);
    assert_eq!(used(&store, &name("example/a"), &scope(API)), Ok(b"secret-of-a-0001".to_vec()));
    assert_eq!(used(&store, &name("example/b"), &scope(API)), Ok(b"secret-of-b-0002".to_vec()));
}

#[test]
fn a_vault_open_in_one_store_is_refused_to_another_across_its_writes() {
    // Catches a lock taken on the vault file itself, which the first write's rename leaves on a file no longer there,
    // so a second store opens the vault and the two overwrite each other; and a lock not let go as the store drops.
    let dir = Dir::new("lock");
    let settings = dir.vaulted(&dir.keyfile("master.key", 1));
    let store = opened(&settings);
    let before = NativeSecretStore::open(&settings).map(|_| ());
    let written = put(&store, KEY, BYTES, &[API], SecretRetention::Persistent);
    let after = NativeSecretStore::open(&settings).map(|_| ());
    drop(store);
    let reopened = NativeSecretStore::open(&settings).map(|store| store.list());

    assert!(matches!(before, Err(SecretsUnopened::Held { .. })), "{before:?}");
    assert_eq!(written, Ok(SecretVersion(1)));
    assert!(matches!(after, Err(SecretsUnopened::Held { .. })), "{after:?}");
    assert!(matches!(reopened, Ok(Ok(ref metas)) if metas.len() == 1), "{reopened:?}");
}

#[cfg(unix)]
#[test]
fn a_vault_or_key_readable_beyond_its_owner_is_refused_and_what_is_made_is_the_owners_alone() {
    // Catches a vault or key a group or others may read taken in place of refused, and a vault or lock written with the
    // umask's mode, which leaves the sealed vault readable to every user of the machine.
    use std::os::unix::fs::PermissionsExt;

    let dir = Dir::new("modes");
    let keyfile = dir.keyfile("master.key", 1);
    let settings = dir.vaulted(&keyfile);
    let store = opened(&settings);
    let _ = put(&store, KEY, BYTES, &[API], SecretRetention::Persistent);
    drop(store);
    let mode = |name: &str| fs::metadata(dir.path(name)).map(|metadata| metadata.permissions().mode() & 0o777).ok();
    let modes = (mode("vault.bin"), mode("vault.bin.lock"));

    set_mode(&dir.path("vault.bin"), 0o644);
    let exposed_vault = NativeSecretStore::open(&settings).map(|_| ());
    set_mode(&dir.path("vault.bin"), 0o600);
    set_mode(&dir.path("master.key"), 0o644);
    let exposed_key = NativeSecretStore::open(&settings).map(|_| ());
    set_mode(&dir.path("master.key"), 0o400);
    let read_only_key = NativeSecretStore::open(&settings).map(|_| ());

    assert_eq!(modes, (Some(0o600), Some(0o600)));
    assert!(matches!(exposed_vault, Err(SecretsUnopened::Exposed { mode: 0o644, .. })), "{exposed_vault:?}");
    assert!(matches!(exposed_key, Err(SecretsUnopened::Exposed { mode: 0o644, .. })), "{exposed_key:?}");
    assert!(read_only_key.is_ok(), "{read_only_key:?}");
}

#[test]
fn a_store_without_a_master_key_keeps_secrets_in_memory_and_refuses_persistent_ones() {
    // Catches a keyless host that does not start, so a program with no vault cannot use the credentials it is handed,
    // and one that takes a persistent write and keeps it in memory, as if it would be there after a restart.
    let dir = Dir::new("keyless");
    dir.file("token", b"external-token-0001", 0o400);
    let settings = SecretsBootSettings {
        credentials_dir: Some(dir.0.display().to_string()),
        external: vec![ExternalSecretSettings {
            name: String::from("example/external"),
            credential: Some(String::from("token")),
            allowed_scopes: vec![String::from(API)],
            ..ExternalSecretSettings::default()
        }],
        ..SecretsBootSettings::default()
    };
    let store = opened(&settings);

    let ephemeral = put(&store, KEY, BYTES, &[API], SecretRetention::Ephemeral);
    let persistent = put(&store, "example/kept", BYTES, &[API], SecretRetention::Persistent);

    assert_eq!(ephemeral, Ok(SecretVersion(2)), "after the external secret's version");
    assert_eq!(persistent, Err(SecretError::Locked));
    assert_eq!(store.rotate_kek(&key(1)), Err(SecretError::Locked));
    assert_eq!(used(&store, &name(KEY), &scope(API)), Ok(BYTES.to_vec()));
    assert_eq!(used(&store, &name("example/external"), &scope(API)), Ok(b"external-token-0001".to_vec()));
    assert_eq!(
        store.list().map(|metas| metas.iter().map(|meta| meta.source).collect::<Vec<_>>()),
        Ok(vec![SecretSource::Ephemeral, SecretSource::External])
    );
}

#[test]
fn a_vault_named_without_a_key_or_a_key_without_a_vault_is_refused() {
    // Catches a host that opens keyless when its vault's key is missing, so its persistent secrets silently vanish and
    // every write of one is refused, rather than refusing to start.
    let dir = Dir::new("incomplete");
    let no_key = SecretsBootSettings { vault_path: Some(dir.named("vault.bin")), ..SecretsBootSettings::default() };
    let no_vault =
        SecretsBootSettings { kek_file: Some(dir.keyfile("master.key", 1)), ..SecretsBootSettings::default() };

    assert!(matches!(NativeSecretStore::open(&no_key).map(|_| ()), Err(SecretsUnopened::Incomplete)));
    assert!(matches!(NativeSecretStore::open(&no_vault).map(|_| ()), Err(SecretsUnopened::Incomplete)));
}

#[test]
fn a_credential_named_outside_its_directory_is_refused() {
    // Catches a credential's name joined to the directory as a path, so a setting could read any file the host can.
    let dir = Dir::new("credential-name");
    dir.file("master.key", &[1; 32], 0o600);
    for credential in ["../master.key", "a/b", "..", ""] {
        let settings = SecretsBootSettings {
            vault_path: Some(dir.named("vault.bin")),
            kek_credential: Some(credential.to_owned()),
            credentials_dir: Some(dir.named("credentials")),
            ..SecretsBootSettings::default()
        };

        let opened = NativeSecretStore::open(&settings).map(|_| ());
        assert!(matches!(opened, Err(SecretsUnopened::Uncredentialed { .. })), "`{credential}`: {opened:?}");
    }
}

#[test]
fn an_external_secret_is_used_within_its_scopes_and_never_changed() {
    // Catches an external secret the store overwrites, re-scopes, or forgets, which the host's provisioning owns, and
    // one served outside the scopes its settings give it, or with none given.
    let dir = Dir::new("external");
    let file = dir.file("token", b"external-token-0001", 0o600);
    let settings = SecretsBootSettings {
        external: vec![
            ExternalSecretSettings {
                name: String::from("example/external"),
                file: Some(file.display().to_string()),
                allowed_scopes: vec![String::from(API)],
                description: String::from("handed in"),
                ..ExternalSecretSettings::default()
            },
            ExternalSecretSettings {
                name: String::from("example/unscoped"),
                file: Some(file.display().to_string()),
                ..ExternalSecretSettings::default()
            },
        ],
        ..SecretsBootSettings::default()
    };
    let store = opened(&settings);
    let external = name("example/external");
    let mut buf = b"echo external-token-0001".to_vec();

    assert_eq!(used(&store, &external, &scope(API)), Ok(b"external-token-0001".to_vec()));
    assert!(refused(&store, &external, &scope("https:other.example"), SecretError::ScopeDenied));
    assert!(refused(&store, &name("example/unscoped"), &scope(API), SecretError::ScopeDenied));
    assert_eq!(store.scrub_secret(&external, &scope(API), &mut buf), Ok(1));
    assert_eq!(buf, b"echo [REDACTED]");
    assert_eq!(put(&store, "example/external", BYTES, &[API], SecretRetention::Ephemeral), Err(SecretError::ReadOnly));
    assert_eq!(store.update_policy(&external, allowing(&["https:evil.example"])), Err(SecretError::ReadOnly));
    assert_eq!(store.delete(&external), Err(SecretError::ReadOnly));
    assert_eq!(store.describe(&external).map(|meta| meta.map(|meta| meta.source)), Ok(Some(SecretSource::External)));
}

#[test]
fn a_secret_written_with_the_other_retention_moves_between_tiers() {
    // Catches a write that leaves the secret in the tier it was in as well, so it is listed twice and a use reads
    // whichever tier is asked first, old bytes included.
    let dir = Dir::new("move");
    let settings = dir.vaulted(&dir.keyfile("master.key", 1));
    let store = opened(&settings);
    let _ = put(&store, KEY, b"in-memory-bytes-1", &[API], SecretRetention::Ephemeral);
    let _ = put(&store, KEY, b"in-vault-bytes-2", &[API], SecretRetention::Persistent);
    let persisted = store.list().map(|metas| metas.iter().map(|meta| meta.source).collect::<Vec<_>>());
    let used_persisted = used(&store, &name(KEY), &scope(API));
    let _ = put(&store, KEY, b"in-memory-bytes-3", &[API], SecretRetention::Ephemeral);
    let back = store.list().map(|metas| metas.iter().map(|meta| meta.source).collect::<Vec<_>>());
    drop(store);
    let reopened = opened(&settings).list();

    assert_eq!(persisted, Ok(vec![SecretSource::Vault]));
    assert_eq!(used_persisted, Ok(b"in-vault-bytes-2".to_vec()));
    assert_eq!(back, Ok(vec![SecretSource::Ephemeral]));
    assert_eq!(reopened, Ok(Vec::new()), "the vault forgot it as it moved to memory");
}

#[test]
fn a_scrub_redacts_each_form_of_the_one_secret_and_a_scope_denied_leaves_the_buffer() {
    // Catches a scrub that opens the secret before checking its scope, and so redacts, and confirms, a secret the
    // caller may not use, and one that misses the encoded forms a service echoes.
    let store = opened(&SecretsBootSettings::default());
    let _ = put(&store, KEY, b"secret/key+1", &[API], SecretRetention::Ephemeral);
    let text = b"raw secret/key+1 b64 c2VjcmV0L2tleSsx url secret%2Fkey%2B1 near secret/key+2".to_vec();
    let mut buf = text.clone();
    let mut denied = text.clone();

    let scrubbed = store.scrub_secret(&name(KEY), &scope(API), &mut buf);
    let refused = store.scrub_secret(&name(KEY), &scope("https:other.example"), &mut denied);

    assert_eq!(scrubbed, Ok(3));
    assert_eq!(buf, b"raw [REDACTED] b64 [REDACTED] url [REDACTED] near secret/key+2");
    assert_eq!(refused, Err(SecretError::ScopeDenied));
    assert_eq!(denied, text);
}

#[test]
fn the_root_bootstrapped_on_the_headless_host_describes_the_vault_and_refuses_the_outside_s_writes()
-> Result<(), Unheard> {
    // Catches a bootstrap that serves no store, or another than its settings describe, so the root answers
    // `Unavailable` or an empty list; and one that begins the root with admins, so the outside could delete a secret.
    let dir = Dir::new("bootstrap");
    let settings = dir.vaulted(&dir.keyfile("master.key", 1));
    let store = opened(&settings);
    let _ = put(&store, KEY, BYTES, &[API], SecretRetention::Persistent);
    let before = store.list();
    drop(store);

    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Secrets>(settings.clone()))?;
    let secrets = harness.root::<Secrets>();
    let listed = harness.ask(secrets, &ListSecrets)?;
    let listed = harness.answer(listed)?;
    let described = harness.ask(secrets, &DescribeSecret { name: name(KEY) })?;
    let described = harness.answer(described)?;
    let deleted = harness.ask(secrets, &DeleteSecret { name: name(KEY) })?;
    let deleted = harness.answer(deleted)?;
    drop(harness);

    let Ok(metas) = before.clone() else {
        panic!("the store lists");
    };
    assert_eq!(listed, Answered::Yes(SecretsListed(before)));
    assert_eq!(described, Answered::Yes(SecretDescribed(Ok(metas.first().cloned()))));
    assert_eq!(deleted, Answered::No(Unanswered::Unreadable));
    assert_eq!(opened(&settings).list().map(|metas| metas.len()), Ok(1), "the secret is still kept");

    Ok(())
}
