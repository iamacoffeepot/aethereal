//! The host's own administration of its secrets from a shell, the `aethereal-secrets` tool (ADR-0067, §4): a master
//! key made, and the vault's secrets written, listed, described, scoped, and deleted, and its master key rotated, each
//! through a [`NativeSecretStore`] opened on the vault as the host opens it.
//!
//! A secret's bytes enter only through standard input ([`SecretTyping`]), never as an argument, so they reach no
//! shell's history and no process listing; and nothing it prints holds a secret's bytes or a key's. What it prints is
//! one line for each thing it did or found: a status, where one is said, then `key=value` pairs, whose values stay one
//! token each (a description is quoted).
//!
//! The vault is held by one store at a time, so the tool refuses a vault a running host holds open.

mod reading;
#[cfg(test)]
mod tests;

pub use reading::SecretTyping;

use super::{MasterKey, NativeSecretStore, SecretsBootSettings, SecretsUnopened};
use aethereal_data::Str;
use aethereal_secrets::{
    SecretError, SecretInput, SecretMeta, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretSource,
    SecretStore,
};
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command, value_parser};
use core::error::Error;
use core::fmt::{self, Display, Formatter};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::mem;
use std::path::{Path, PathBuf};

/// The tool's name, as its usage names it.
const PROGRAM: &str = "aethereal-secrets";

/// The vault's file, each argument's id its long flag.
const VAULT: &str = "vault";
/// The master key's file.
const KEK: &str = "kek";
/// The master key's credential within the directory of credentials.
const KEK_CREDENTIAL: &str = "kek-credential";
/// The directory of credentials.
const CREDENTIALS_DIR: &str = "credentials-dir";
/// The new master key's file, for `rotate-kek`.
const NEW_KEK: &str = "new-kek";
/// The file `init-key` makes.
const OUT: &str = "out";
/// `init-key`'s leave to replace a file already there.
const FORCE: &str = "force";
/// A secret's name.
const NAME: &str = "name";
/// A scope a secret may be used in, given once for each.
const SCOPE: &str = "scope";
/// `scope`'s leave to leave a secret with no scope.
const CLEAR_SCOPES: &str = "clear-scopes";
/// What a secret is for.
const DESCRIPTION: &str = "description";
/// `set`'s leave to keep the secret's bytes exactly as read, line end and all.
const RAW: &str = "raw";

/// Why the tool stopped short: what it prints, and the code it exits with ([`Self::exit_code`]). None of it holds a
/// secret's bytes or a key's.
#[derive(Debug)]
pub enum SecretsAdminFailure {
    /// The command line asks for nothing the tool does, with the usage that says what it does: exits 2.
    Usage(String),
    /// The store or a master key did not open, or a new master key was not made.
    Unopened(SecretsUnopened),
    /// The store refused what was asked of the secret named.
    Refused { name: String, why: SecretError },
    /// The store refused what was asked of the vault as a whole.
    Unkept(SecretError),
    /// No secret has this name.
    Missing { name: SecretName },
    /// No vault is at this path: only `set` makes one.
    NoVault { path: PathBuf },
    /// The secret read was empty, which is no secret.
    Empty,
    /// The secret read was past the most bytes one holds.
    Oversized,
    /// The terminal's echo was not turned off, so the secret was not prompted for: it is piped instead.
    Echoing,
    /// Standard input, output, or error failed.
    Io(io::Error),
}

impl SecretsAdminFailure {
    /// The code the process exits with: 2 for a command line it does not read, 1 for anything else.
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) => 2,
            _ => 1,
        }
    }
}

impl Display for SecretsAdminFailure {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(usage) => f.write_str(usage.trim_end()),
            Self::Unopened(why) => write!(f, "refused: {why}"),
            Self::Refused { name, why } => write!(f, "refused name={name}: {}", refusal(*why)),
            Self::Unkept(why) => write!(f, "refused: {}", refusal(*why)),
            Self::Missing { name } => write!(f, "missing name={name}: no secret has that name"),
            Self::NoVault { path } => write!(f, "missing vault={}: only `set` makes a vault", path.display()),
            Self::Empty => write!(f, "refused: the secret read is empty, which is no secret"),
            Self::Oversized => write!(f, "refused: the secret read is past the most bytes one holds"),
            Self::Echoing => {
                write!(f, "refused: the terminal's echo was not turned off; pipe the secret on standard input instead")
            }
            Self::Io(why) => write!(f, "failed: standard input or output: {why}"),
        }
    }
}

impl Error for SecretsAdminFailure {}

impl From<io::Error> for SecretsAdminFailure {
    fn from(why: io::Error) -> Self {
        Self::Io(why)
    }
}

impl From<SecretsUnopened> for SecretsAdminFailure {
    fn from(why: SecretsUnopened) -> Self {
        Self::Unopened(why)
    }
}

/// Runs the tool on `args`, the program's own name first, as a shell runs it: a secret's bytes read from `stdin`, as
/// `typing` says it brings them, what it did printed to `stdout`, and a prompt, where it prompts, to `stderr`. Its help
/// is printed to `stdout` and is no failure.
///
/// # Errors
///
/// Why it stopped short, as [`SecretsAdminFailure`] says, for the caller to print and exit with.
pub fn run_secrets_admin<I, T>(
    args: I,
    stdin: &mut dyn Read,
    typing: SecretTyping,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), SecretsAdminFailure>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let matches = match command().try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) if error.kind() == ErrorKind::DisplayHelp => {
            return Ok(write!(stdout, "{}", error.render())?);
        }
        Err(error) => return Err(SecretsAdminFailure::Usage(error.render().to_string())),
    };
    let Some((subcommand, matches)) = matches.subcommand() else {
        return Err(SecretsAdminFailure::Usage(command().render_usage().to_string()));
    };

    match subcommand {
        "init-key" => init_key(matches, stdout),
        "set" => set(matches, stdin, typing, stdout, stderr),
        "list" => list(matches, stdout),
        "describe" => describe(matches, stdout),
        "scope" => scope(matches, stdout),
        "delete" => delete(matches, stdout),
        "rotate-kek" => rotate_kek(matches, stdout),
        _ => Err(SecretsAdminFailure::Usage(command().render_usage().to_string())),
    }
}

/// `init-key`: a new master key made as the file `--out` names.
fn init_key(matches: &ArgMatches, stdout: &mut dyn Write) -> Result<(), SecretsAdminFailure> {
    let out: PathBuf = required(matches, OUT)?;
    MasterKey::write_new(&out, matches.get_flag(FORCE))?;

    Ok(writeln!(stdout, "wrote key={}", out.display())?)
}

/// `set`: the secret named, its bytes read from standard input, kept in the vault under the policy given.
fn set(
    matches: &ArgMatches,
    stdin: &mut dyn Read,
    typing: SecretTyping,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), SecretsAdminFailure> {
    let store = opened(matches, Vault::Made)?;
    let name = required::<SecretName>(matches, NAME)?;
    let policy = SecretPolicy { allowed_scopes: scopes(matches), description: description(matches, Str::default()) };
    let mut bytes = reading::secret(stdin, typing, matches.get_flag(RAW), stderr)?;
    // Moved out of its wiped buffer into the input, which wipes it in turn: never copied.
    let input = SecretInput::new(mem::take(&mut *bytes)).map_err(|_| SecretsAdminFailure::Empty)?;
    let version = store
        .put(name.clone(), input, policy.clone(), SecretRetention::Persistent)
        .map_err(|why| refused(&name, why))?;

    let meta = SecretMeta { name, version, policy, source: SecretSource::Vault };
    Ok(writeln!(stdout, "stored {}", Shown(&meta))?)
}

/// `list`: every secret the store keeps, one a line, without its bytes.
fn list(matches: &ArgMatches, stdout: &mut dyn Write) -> Result<(), SecretsAdminFailure> {
    let store = opened(matches, Vault::Kept)?;
    let metas = store.list().map_err(SecretsAdminFailure::Unkept)?;
    for meta in &metas {
        writeln!(stdout, "{}", Shown(meta))?;
    }

    Ok(())
}

/// `describe`: the secret named, without its bytes.
fn describe(matches: &ArgMatches, stdout: &mut dyn Write) -> Result<(), SecretsAdminFailure> {
    let store = opened(matches, Vault::Kept)?;
    let meta = described(&store, &required::<SecretName>(matches, NAME)?)?;

    Ok(writeln!(stdout, "{}", Shown(&meta))?)
}

/// `scope`: the secret named given the scopes listed, in place of those it had, and its description kept unless one is
/// given. With no `--scope`, `--clear-scopes` must say the secret is to be left with none.
fn scope(matches: &ArgMatches, stdout: &mut dyn Write) -> Result<(), SecretsAdminFailure> {
    let store = opened(matches, Vault::Kept)?;
    let name = required::<SecretName>(matches, NAME)?;
    let had = described(&store, &name)?;
    let policy =
        SecretPolicy { allowed_scopes: scopes(matches), description: description(matches, had.policy.description) };
    let version = store.update_policy(&name, policy.clone()).map_err(|why| refused(&name, why))?;

    let meta = SecretMeta { name, version, policy, source: had.source };
    Ok(writeln!(stdout, "scoped {}", Shown(&meta))?)
}

/// `delete`: the secret named, forgotten; a name no secret has is a failure, so a mistyped name is not missed.
fn delete(matches: &ArgMatches, stdout: &mut dyn Write) -> Result<(), SecretsAdminFailure> {
    let store = opened(matches, Vault::Kept)?;
    let name = required::<SecretName>(matches, NAME)?;
    let deleted = store.delete(&name).map_err(|why| refused(&name, why))?;
    if !deleted {
        return Err(SecretsAdminFailure::Missing { name });
    }

    Ok(writeln!(stdout, "deleted name={name}")?)
}

/// `rotate-kek`: the vault's data key wrapped under the master key in `--new-kek`, in place of the one it opened with.
fn rotate_kek(matches: &ArgMatches, stdout: &mut dyn Write) -> Result<(), SecretsAdminFailure> {
    let new_kek_path: PathBuf = required(matches, NEW_KEK)?;
    let new_kek = MasterKey::read(&new_kek_path)?;
    let store = opened(matches, Vault::Kept)?;
    store.rotate_kek(&new_kek).map_err(SecretsAdminFailure::Unkept)?;

    let vault: String = required(matches, VAULT)?;
    Ok(writeln!(stdout, "rotated vault={vault} kek={}", new_kek_path.display())?)
}

/// Whether a command may make the vault it names, or needs it there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Vault {
    /// `set`: made where it is not there, with the master key given.
    Made,
    /// Every other command: one not there is a failure, so a mistyped path makes no empty vault.
    Kept,
}

/// The store on the vault and master key `matches` name, opened as the host opens it.
fn opened(matches: &ArgMatches, vault: Vault) -> Result<NativeSecretStore, SecretsAdminFailure> {
    let vault_path: String = required(matches, VAULT)?;
    let missing = !Path::new(&vault_path).exists();
    if vault == Vault::Kept && missing {
        return Err(SecretsAdminFailure::NoVault { path: PathBuf::from(vault_path) });
    }

    let settings = SecretsBootSettings {
        vault_path: Some(vault_path),
        kek_file: matches.get_one::<String>(KEK).cloned(),
        kek_credential: matches.get_one::<String>(KEK_CREDENTIAL).cloned(),
        credentials_dir: matches.get_one::<String>(CREDENTIALS_DIR).cloned(),
        external: Vec::new(),
    };
    Ok(NativeSecretStore::open(&settings)?)
}

/// What the store knows of the secret `name`.
fn described(store: &NativeSecretStore, name: &SecretName) -> Result<SecretMeta, SecretsAdminFailure> {
    store
        .describe(name)
        .map_err(|why| refused(name, why))?
        .ok_or_else(|| SecretsAdminFailure::Missing { name: name.clone() })
}

/// The store's refusal of what was asked of the secret `name`.
fn refused(name: &SecretName, why: SecretError) -> SecretsAdminFailure {
    SecretsAdminFailure::Refused { name: name.as_str().to_owned(), why }
}

/// What a store's refusal means, for the person who asked.
const fn refusal(why: SecretError) -> &'static str {
    match why {
        SecretError::NotFound => "no secret has that name",
        SecretError::ScopeDenied => "the secret's policy does not allow that scope",
        SecretError::ReadOnly => "the secret is loaded from outside the store, which does not change it",
        SecretError::Locked => "the store holds no master key to keep secrets with",
        SecretError::Invalid => "what was asked does not conform",
        SecretError::Io => "the vault was not written",
        SecretError::Unavailable => "no store is served",
    }
}

/// The value of the argument `id`, which clap requires: a usage failure, should clap have let it be left out.
fn required<T: Clone + Send + Sync + 'static>(matches: &ArgMatches, id: &str) -> Result<T, SecretsAdminFailure> {
    matches.get_one::<T>(id).cloned().ok_or_else(|| SecretsAdminFailure::Usage(format!("missing --{id}")))
}

/// The scopes `--scope` lists, none when it lists none.
fn scopes(matches: &ArgMatches) -> Vec<SecretScope> {
    matches.get_many::<SecretScope>(SCOPE).into_iter().flatten().cloned().collect()
}

/// The description `--description` gives, or `otherwise` when it gives none.
fn description(matches: &ArgMatches, otherwise: Str) -> Str {
    matches.get_one::<String>(DESCRIPTION).map_or(otherwise, |description| Str::copy_str(description))
}

/// A secret's name read from an argument.
fn parse_name(text: &str) -> Result<SecretName, &'static str> {
    SecretName::new(text).map_err(|_| {
        "a secret's name is 1 to 64 bytes of `/`-separated segments, each a lowercase letter or a digit, then lowercase \
         letters, digits, `_`, `-`, and `.`"
    })
}

/// A scope read from an argument.
fn parse_scope(text: &str) -> Result<SecretScope, &'static str> {
    SecretScope::new(text)
        .map_err(|_| "a secret's scope is 1 to 320 bytes of printable ASCII, with no space or control character")
}

/// What is known of a secret, printed on one line: `name=`, `version=`, `source=`, `scopes=` (comma-separated, empty
/// for none), and `description=`, quoted.
struct Shown<'meta>(&'meta SecretMeta);

impl Display for Shown<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let meta = self.0;
        let source = match meta.source {
            SecretSource::Vault => "vault",
            SecretSource::Ephemeral => "ephemeral",
            SecretSource::External => "external",
        };
        write!(f, "name={} version={} source={source} scopes=", meta.name, meta.version.0)?;
        for (index, scope) in meta.policy.allowed_scopes.iter().enumerate() {
            let separator = if index == 0 {
                ""
            } else {
                ","
            };
            write!(f, "{separator}{scope}")?;
        }

        write!(f, " description={:?}", meta.policy.description.as_str())
    }
}

/// The tool's command line: its commands, each with its arguments and their help.
fn command() -> Command {
    let init_key = Command::new("init-key")
        .about("Makes a new master key as a file its owner alone may read (0600); prints its path, never the key")
        .arg(
            Arg::new(OUT)
                .long(OUT)
                .value_name("PATH")
                .required(true)
                .value_parser(value_parser!(PathBuf))
                .help("The key's file, made with the directories above it"),
        )
        .arg(
            Arg::new(FORCE)
                .long(FORCE)
                .action(ArgAction::SetTrue)
                .help("Replaces a file already there; a vault its old key wrapped no longer opens with it"),
        );
    let set = keyed(Command::new("set"))
        .about("Keeps a secret in the vault, made if it is not there; its bytes are read from standard input alone")
        .arg(name())
        .arg(scope_arg().help("A scope the secret may be used in, given once for each; none denies every use"))
        .arg(description_arg().help("What the secret is for"))
        .arg(
            Arg::new(RAW)
                .long(RAW)
                .action(ArgAction::SetTrue)
                .help("Keeps the bytes exactly as read, with no line end trimmed"),
        );
    let list = keyed(Command::new("list")).about("Lists every secret: its name, version, source, scopes, description");
    let describe = keyed(Command::new("describe")).about("Describes one secret, never its bytes").arg(name());
    let scope = keyed(Command::new("scope"))
        .about("Replaces a secret's scopes, keeping its description unless one is given")
        .arg(name())
        .arg(scope_arg().help("A scope the secret may be used in, given once for each, in place of those it had"))
        .arg(
            Arg::new(CLEAR_SCOPES)
                .long(CLEAR_SCOPES)
                .action(ArgAction::SetTrue)
                .help("Leaves the secret with no scope, which denies every use"),
        )
        .arg(description_arg().help("What the secret is for, in place of what it said"))
        .group(ArgGroup::new("scopes").args([SCOPE, CLEAR_SCOPES]).required(true));
    let delete = keyed(Command::new("delete")).about("Deletes one secret").arg(name());
    let rotate_kek = keyed(Command::new("rotate-kek"))
        .about("Wraps the vault's data key under a new master key; from then on the vault opens with it alone")
        .arg(
            Arg::new(NEW_KEK)
                .long(NEW_KEK)
                .value_name("PATH")
                .required(true)
                .value_parser(value_parser!(PathBuf))
                .help("The new master key's file, its owner's alone, as `init-key` makes one"),
        );

    Command::new(PROGRAM)
        .about("Administers the host's secrets vault (ADR-0067): never takes a secret as an argument, never prints one")
        .disable_version_flag(true)
        .subcommand_required(true)
        .subcommands([init_key, set, list, describe, scope, delete, rotate_kek])
}

/// `command` with the vault and its master key: `--vault`, and `--kek` or `--kek-credential` with its directory.
fn keyed(command: Command) -> Command {
    command
        .arg(Arg::new(VAULT).long(VAULT).value_name("PATH").required(true).help("The vault's file"))
        .arg(Arg::new(KEK).long(KEK).value_name("PATH").help("The master key's file, its owner's alone (0400 or 0600)"))
        .arg(
            Arg::new(KEK_CREDENTIAL)
                .long(KEK_CREDENTIAL)
                .value_name("NAME")
                .help("The master key's credential within the directory of credentials"),
        )
        .arg(
            Arg::new(CREDENTIALS_DIR)
                .long(CREDENTIALS_DIR)
                .value_name("DIR")
                .requires(KEK_CREDENTIAL)
                .help("The directory of credentials; none takes the one `CREDENTIALS_DIRECTORY` names"),
        )
        .group(ArgGroup::new("master-key").args([KEK, KEK_CREDENTIAL]).required(true))
}

/// The secret's name, the one positional argument.
fn name() -> Arg {
    Arg::new(NAME).value_name("NAME").required(true).value_parser(parse_name).help("The secret's name, `github/pat`")
}

/// `--scope`, given once for each scope.
fn scope_arg() -> Arg {
    Arg::new(SCOPE).long(SCOPE).value_name("SCOPE").action(ArgAction::Append).value_parser(parse_scope)
}

/// `--description`.
fn description_arg() -> Arg {
    Arg::new(DESCRIPTION).long(DESCRIPTION).value_name("TEXT")
}
