//! The secrets root on the native host: its section, `secrets`, and its bootstrap, which opens the store and serves it
//! (ADR-0028, ADR-0029, ADR-0034, ADR-0067).

use super::{MasterKey, NativeSecretStore, SecretsUnopened};
use crate::Headless;
use aethereal_actor::Service;
use aethereal_data::Plain;
use aethereal_secrets::{SecretStore, Secrets, SecretsConfig};
use aethereal_substrate::{Bootstrap, Bootstrapping, Serves, Unbuilt};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The environment variable a service manager (systemd) names its directory of credentials in. Only the directory's
/// path is read from it, never a key or a secret.
const CREDENTIALS_DIRECTORY: &str = "CREDENTIALS_DIRECTORY";

/// The secrets capability's section on the native host, `secrets`: where its vault is kept, where its master key is
/// read from, and the secrets it loads read-only from outside (ADR-0067, §4). It names paths and names alone, never a
/// key or a secret.
///
/// The vault opens when both it and a master key are named, and the store refuses to open when only one is. With
/// neither, the default, the store opens keyless: it keeps secrets in memory and serves those loaded from outside, and
/// refuses persistent ones [`SecretError::Locked`](aethereal_secrets::SecretError::Locked).
///
/// It names no admins: a type's id is a hash of its name and its state's layout (ADR-0006), so one kept in settings
/// would name nothing once the type changed.
#[derive(Plain, Debug, Clone, PartialEq, Eq, Default)]
#[kind(name = "aether.secrets.boot_settings")]
#[settings]
pub struct SecretsBootSettings {
    /// The vault's file, relative to where the program runs, or absolute; its lock is the file beside it named with
    /// `.lock` after. None keeps no vault.
    #[flag]
    pub vault_path: Option<String>,
    /// A file holding the master key, its owner's alone (`0400` or `0600`): 32 bytes, or 64 hexadecimal digits.
    #[flag]
    pub kek_file: Option<String>,
    /// The master key's credential within the directory of credentials, read in place of `kek_file` wherever that
    /// directory is known.
    #[flag]
    pub kek_credential: Option<String>,
    /// The directory of credentials; none takes the one the service manager names in `CREDENTIALS_DIRECTORY`.
    pub credentials_dir: Option<String>,
    /// The secrets loaded read-only from outside the store.
    pub external: Vec<ExternalSecretSettings>,
}

/// A secret loaded read-only from outside the store as the host starts: its file, or its credential within the
/// directory of credentials, read exactly as it is, and the policy it is used under.
#[derive(Plain, Debug, Clone, PartialEq, Eq, Default)]
#[kind(name = "aether.secrets.external_settings")]
#[settings]
pub struct ExternalSecretSettings {
    /// The secret's name.
    pub name: String,
    /// The file holding it, its owner's alone (`0400` or `0600`), when it is not a credential.
    pub file: Option<String>,
    /// Its credential within the directory of credentials, when it is not a file.
    pub credential: Option<String>,
    /// The scopes it may be used in; none denies every use.
    pub allowed_scopes: Vec<String>,
    /// What it is for, as a person reads it.
    pub description: String,
}

impl SecretsBootSettings {
    /// The directory of credentials: the one named here, or the one the service manager names.
    ///
    /// # Errors
    ///
    /// [`SecretsUnopened::NoCredentialsDirectory`] when neither names one.
    pub(super) fn credentials_directory(&self) -> Result<PathBuf, SecretsUnopened> {
        if let Some(directory) = &self.credentials_dir {
            return Ok(PathBuf::from(directory));
        }

        env::var_os(CREDENTIALS_DIRECTORY).map(PathBuf::from).ok_or(SecretsUnopened::NoCredentialsDirectory)
    }

    /// The master key named: its credential, wherever the directory of credentials is known, then its file. None when
    /// neither is named.
    ///
    /// # Errors
    ///
    /// Why the key named was not read, as [`MasterKey::read`] says, and [`SecretsUnopened::NoCredentialsDirectory`] when only
    /// a credential is named and no directory of credentials is known.
    pub(super) fn master_key(&self) -> Result<Option<MasterKey>, SecretsUnopened> {
        if let Some(credential) = &self.kek_credential {
            match self.credentials_directory() {
                Ok(directory) => return MasterKey::read_credential(&directory, credential).map(Some),
                Err(unknown) if self.kek_file.is_none() => return Err(unknown),
                Err(_) => {}
            }
        }
        let Some(file) = &self.kek_file else {
            return Ok(None);
        };

        MasterKey::read(Path::new(file)).map(Some)
    }
}

/// The secrets root on the headless host, as [`bootstrap_secrets`] stands it up on every native host (ADR-0067).
impl Bootstrap<Headless> for Secrets {
    const SECTION: &'static str = "secrets";
    type Settings = SecretsBootSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: SecretsBootSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_secrets(&settings, cx)
    }
}

/// The secrets root's bootstrap on a native host, whichever it is: the [`NativeSecretStore`] its settings describe,
/// opened as the host starts and served to the host's jobs as the [`SecretStore`] (ADR-0034), and the root begun at
/// `path::<Secrets>(())`. The headless host's bootstrap is this, and the desktop's.
///
/// It begins the root with [`SecretsConfig::default`], which lists no admins, so no actor changes a secret over mail:
/// the host provisions secrets itself, through its vault, its credentials, and its files. Admins are native actor
/// types a program lists in code, `SecretsConfig::default().with_admin::<Settings>()`, and settings cannot carry them;
/// a program that admits them begins the root with that config beside a store it serves from
/// [`NativeSecretStore::open`].
///
/// # Errors
///
/// [`Unbuilt::Unopened`] when the store does not open, as [`SecretsUnopened`] says, and [`Unbuilt::Refused`] when the
/// root was refused as it began.
pub fn bootstrap_secrets<H>(
    settings: &SecretsBootSettings,
    cx: &mut Bootstrapping<'_, H, Secrets>,
) -> Result<(), Unbuilt>
where
    H: Serves<Service<dyn SecretStore>>,
{
    let store = NativeSecretStore::open(settings).map_err(|why| Unbuilt::Unopened(Box::new(why)))?;
    cx.serve(Service::<dyn SecretStore>::of(Arc::new(store)));
    cx.begin(&(), SecretsConfig::default())?;

    Ok(())
}
