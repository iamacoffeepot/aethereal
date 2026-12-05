//! Secrets loaded read-only from outside the store as the host starts: files its owner alone may read, or the service
//! manager's credentials, each with the policy the settings give it (ADR-0067, §4).

use super::kek::credential_path;
use super::{ExternalSecretSettings, Kept, SecretsUnopened, private};
use aethereal_data::Str;
use aethereal_secrets::{SecretName, SecretPolicy, SecretScope, SecretVersion};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// The most bytes an external secret's file holds.
const MOST_SECRET_BYTES: u64 = 64 << 10;

/// The secrets loaded from outside the store: read once as the host starts, and never changed after, so the store
/// reads them with no lock.
pub(super) struct External {
    secrets: BTreeMap<SecretName, Kept>,
}

impl External {
    /// The secrets `settings` name, each read from its file, or from its credential within `credentials`, the
    /// directory of credentials, which is asked only when a secret names a credential. Each takes the next version,
    /// from 1, in the order they are named.
    ///
    /// # Errors
    ///
    /// The first secret that does not load: one whose name or scope does not conform, that names no file or credential
    /// or both, whose file is not read, is readable beyond its owner, or is empty, or whose name is repeated.
    pub(super) fn load(
        settings: &[ExternalSecretSettings],
        credentials: &dyn Fn() -> Result<PathBuf, SecretsUnopened>,
    ) -> Result<Self, SecretsUnopened> {
        let mut secrets = BTreeMap::new();
        for (version, secret) in (1..).zip(settings) {
            let name =
                SecretName::new(&secret.name).map_err(|_| SecretsUnopened::Unnamed { name: secret.name.clone() })?;
            let path = match (&secret.file, &secret.credential) {
                (Some(file), None) => PathBuf::from(file),
                (None, Some(credential)) => credential_path(&credentials()?, credential)?,
                (None, None) | (Some(_), Some(_)) => {
                    return Err(SecretsUnopened::Unsourced { name: secret.name.clone() });
                }
            };
            let policy = policy(secret)?;
            let bytes = read(&path)?;
            let kept = Kept { version: SecretVersion(version), policy, bytes };
            if secrets.insert(name, kept).is_some() {
                return Err(SecretsUnopened::Repeated { name: secret.name.clone() });
            }
        }

        Ok(Self { secrets })
    }

    /// The secret `name`.
    pub(super) fn get(&self, name: &SecretName) -> Option<&Kept> {
        self.secrets.get(name)
    }

    /// Whether it loaded a secret of the name `name`.
    pub(super) fn contains(&self, name: &SecretName) -> bool {
        self.secrets.contains_key(name)
    }

    /// Each secret it loaded, by its name, in the order of their names.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&SecretName, &Kept)> {
        self.secrets.iter()
    }

    /// The version after the last it gave.
    pub(super) fn next_version(&self) -> u64 {
        self.secrets.values().map(|kept| kept.version.0 + 1).max().unwrap_or(1)
    }
}

/// The policy `secret` names: its scopes, each checked, and its description.
fn policy(secret: &ExternalSecretSettings) -> Result<SecretPolicy, SecretsUnopened> {
    let scope = |text: &String| SecretScope::new(text).map_err(|_| SecretsUnopened::Unscoped { scope: text.clone() });
    let allowed_scopes = secret.allowed_scopes.iter().map(scope).collect::<Result<_, _>>()?;

    Ok(SecretPolicy { allowed_scopes, description: Str::from_owned(secret.description.clone()) })
}

/// The bytes of the secret in the file at `path`, exactly as they are, a line end too: refused when it is empty.
fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>, SecretsUnopened> {
    let bytes = private::read(path, MOST_SECRET_BYTES)?;
    if bytes.is_empty() {
        return Err(SecretsUnopened::Empty { path: path.to_path_buf() });
    }

    Ok(bytes)
}
