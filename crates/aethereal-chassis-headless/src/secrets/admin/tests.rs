//! The tool run as a shell runs it, on a vault and keys of its own: what it keeps, what it prints, and what it refuses.
#![allow(clippy::disallowed_methods, reason = "a test makes and reads its own files, outside the engine")]

use super::*;
use crate::secrets::tests::{Dir, bytes_of, name, opened, scope, used};
use core::str;
use std::iter;

/// A secret that reads as nothing else the tool prints.
const SECRET: &[u8] = b"sk-test-cli-0123456789";

/// The scope the tests use their secret in.
const API: &str = "https:api.example";

/// What a run printed to standard output, and how it ended.
struct Ran {
    printed: String,
    result: Result<(), SecretsAdminFailure>,
}

impl Ran {
    /// What it printed, having succeeded.
    fn printed(self) -> String {
        if let Err(why) = self.result {
            panic!("the run succeeds: {why}");
        }

        self.printed
    }
}

/// A test's vault, `vault.bin`, and master key, `old.key`, within a directory of its own.
struct Kit {
    dir: Dir,
}

impl Kit {
    /// A kit for `test`, its master key not yet made.
    fn new(test: &str) -> Self {
        Self { dir: Dir::new(test) }
    }

    /// `command`, then the vault's arguments with the master key `key`, then `rest`.
    fn on_vault(&self, command: &str, key: &str, rest: &[&str]) -> Vec<String> {
        let head = [command.to_owned(), "--vault".to_owned(), self.dir.named("vault.bin"), "--kek".to_owned()];
        head.into_iter().chain([self.dir.named(key)]).chain(rest.iter().map(|arg| (*arg).to_owned())).collect()
    }

    /// `init-key` making the master key `key`, with `--force` added when `force`.
    fn init_key(&self, key: &str, force: bool) -> Ran {
        let mut args = vec!["init-key".to_owned(), "--out".to_owned(), self.dir.named(key)];
        if force {
            args.push("--force".to_owned());
        }

        ran(&args, b"")
    }

    /// The bytes the vault, opened with `key`, lends of the secret `text` for a use in [`API`].
    fn used(&self, key: &str, text: &str) -> Vec<u8> {
        let settings = SecretsBootSettings {
            vault_path: Some(self.dir.named("vault.bin")),
            kek_file: Some(self.dir.named(key)),
            ..SecretsBootSettings::default()
        };
        match used(&opened(&settings), &name(text), &scope(API)) {
            Ok(bytes) => bytes,
            Err(why) => panic!("the secret `{text}` is used: {why:?}"),
        }
    }
}

/// The tool run on `args`, after its name, with `stdin` piped in.
fn ran(args: &[String], stdin: &[u8]) -> Ran {
    let mut printed = Vec::new();
    let mut prompted = Vec::new();
    let args = iter::once(String::from(PROGRAM)).chain(args.iter().cloned());
    let result = run_secrets_admin(args, &mut &*stdin, SecretTyping::Piped, &mut printed, &mut prompted);
    assert!(prompted.is_empty(), "a piped secret is not prompted for");

    Ran { printed: String::from_utf8_lossy(&printed).into_owned(), result }
}

/// Whether `printed` holds no copy of [`SECRET`].
fn leaks_nothing(printed: &str) -> bool {
    !printed.contains(str::from_utf8(SECRET).unwrap_or_default())
}

#[test]
fn the_tool_keeps_lists_scopes_rotates_and_deletes_a_secret_without_printing_its_bytes() {
    // Catches the tool printing a secret's bytes anywhere; `init-key` writing over a key without `--force`; `scope`
    // wiping the description it was not given, or not bumping the version; `rotate-kek` leaving the vault opening with
    // its old key, or losing a secret; and `delete` leaving the secret listed.
    let kit = Kit::new("cli-flow");
    let made = kit.init_key("old.key", false);
    let again = kit.init_key("old.key", false);
    let piped = [SECRET, b"\n"].concat();
    let stored =
        ran(&kit.on_vault("set", "old.key", &["app/token", "--scope", API, "--description", "CI token"]), &piped);
    let listed = ran(&kit.on_vault("list", "old.key", &[]), b"").printed();
    let described = ran(&kit.on_vault("describe", "old.key", &["app/token"]), b"").printed();
    let other = "https:other.example";
    let scoped = ran(&kit.on_vault("scope", "old.key", &["app/token", "--scope", API, "--scope", other]), b"");
    let rescoped = ran(&kit.on_vault("describe", "old.key", &["app/token"]), b"").printed();

    assert!(made.printed().starts_with("wrote key="));
    assert!(matches!(again.result, Err(SecretsAdminFailure::Unopened(SecretsUnopened::Occupied { .. }))));
    let stored = stored.printed();
    let line = format!("name=app/token version=1 source=vault scopes={API} description=\"CI token\"\n");
    assert_eq!(stored, format!("stored {line}"));
    assert_eq!(listed, line);
    assert_eq!(described, line);
    let rescoped_line =
        format!("name=app/token version=2 source=vault scopes={API},{other} description=\"CI token\"\n");
    assert_eq!(scoped.printed(), format!("scoped {rescoped_line}"));
    assert_eq!(rescoped, rescoped_line);
    assert_eq!(kit.used("old.key", "app/token"), SECRET, "a piped secret is kept with its one line end trimmed");

    let new_made = kit.init_key("new.key", false);
    let rotated = ran(&kit.on_vault("rotate-kek", "old.key", &["--new-kek", &kit.dir.named("new.key")]), b"");
    let with_old = ran(&kit.on_vault("list", "old.key", &[]), b"");
    let with_new = ran(&kit.on_vault("list", "new.key", &[]), b"").printed();

    assert!(new_made.printed().starts_with("wrote key="));
    assert!(rotated.printed().starts_with("rotated vault="));
    assert!(matches!(with_old.result, Err(SecretsAdminFailure::Unopened(SecretsUnopened::WrongKey { .. }))));
    assert_eq!(with_new, rescoped_line);
    assert_eq!(kit.used("new.key", "app/token"), SECRET);

    let deleted = ran(&kit.on_vault("delete", "new.key", &["app/token"]), b"").printed();
    let deleted_again = ran(&kit.on_vault("delete", "new.key", &["app/token"]), b"");
    let emptied = ran(&kit.on_vault("list", "new.key", &[]), b"").printed();

    assert_eq!(deleted, "deleted name=app/token\n");
    assert!(matches!(deleted_again.result, Err(SecretsAdminFailure::Missing { .. })));
    assert_eq!(emptied, "");
    for printed in [&stored, &listed, &described, &rescoped, &with_new] {
        assert!(leaks_nothing(printed), "{printed}");
    }
    let vault = bytes_of(&kit.dir.path("vault.bin"));
    assert!(!vault.windows(SECRET.len()).any(|window| window == SECRET), "the vault keeps no plain secret");
}

/// A secret `set` as `name` with `flags`, `piped` in, and the bytes it is to keep.
struct Trimming {
    name: &'static str,
    flags: &'static [&'static str],
    piped: Vec<u8>,
    kept: Vec<u8>,
}

#[test]
fn set_trims_one_line_end_unless_raw_and_reads_a_secret_past_its_first_buffer() {
    // Catches every trailing line end trimmed in place of one, `--raw` trimming anyway, `\r\n` left half trimmed, and
    // a secret past the first buffer read losing or garbling the bytes copied as the buffer grows.
    let kit = Kit::new("cli-trim");
    let _ = kit.init_key("old.key", false).printed();
    let long: Vec<u8> = (0..100_000_u32).map(|index| b'a' + u8::try_from(index % 26).unwrap_or(0)).collect();
    let cases = [
        Trimming {
            name: "app/two-ends",
            flags: &[],
            piped: [SECRET, b"\n\n"].concat(),
            kept: [SECRET, b"\n"].concat(),
        },
        Trimming { name: "app/crlf", flags: &[], piped: [SECRET, b"\r\n"].concat(), kept: SECRET.to_vec() },
        Trimming {
            name: "app/raw",
            flags: &["--raw"],
            piped: [SECRET, b"\n"].concat(),
            kept: [SECRET, b"\n"].concat(),
        },
        Trimming { name: "app/long", flags: &[], piped: [long.as_slice(), b"\n"].concat(), kept: long.clone() },
    ];
    for case in &cases {
        let args = [case.name, "--scope", API].into_iter().chain(case.flags.iter().copied()).collect::<Vec<_>>();
        let _ = ran(&kit.on_vault("set", "old.key", &args), &case.piped).printed();
    }

    for case in &cases {
        assert_eq!(kit.used("old.key", case.name), case.kept, "`{}`", case.name);
    }
}

#[test]
fn the_tool_refuses_an_empty_secret_a_scope_wiped_by_omission_and_a_vault_not_there() {
    // Catches an empty pipe kept as a secret; `scope` with no `--scope` wiping every scope unasked, where
    // `--clear-scopes` says so; and a read of a mistyped vault making an empty one in place of refusing.
    let kit = Kit::new("cli-refusals");
    let _ = kit.init_key("old.key", false).printed();
    let unmade = ran(&kit.on_vault("list", "old.key", &[]), b"");
    let vault_made = kit.dir.path("vault.bin").exists();
    let empty = ran(&kit.on_vault("set", "old.key", &["app/token"]), b"\n");
    let _ = ran(&kit.on_vault("set", "old.key", &["app/token", "--scope", API]), SECRET).printed();
    let unscoped = ran(&kit.on_vault("scope", "old.key", &["app/token"]), b"");
    let cleared = ran(&kit.on_vault("scope", "old.key", &["app/token", "--clear-scopes"]), b"").printed();
    let keyless = ran(&["list".to_owned(), "--vault".to_owned(), kit.dir.named("vault.bin")], b"");

    assert!(matches!(unmade.result, Err(SecretsAdminFailure::NoVault { .. })));
    assert!(!vault_made, "a read of a vault not there makes none");
    assert!(matches!(empty.result, Err(SecretsAdminFailure::Empty)));
    assert!(matches!(&unscoped.result, Err(failure @ SecretsAdminFailure::Usage(_)) if failure.exit_code() == 2));
    assert_eq!(cleared, "scoped name=app/token version=2 source=vault scopes= description=\"\"\n");
    assert!(matches!(keyless.result, Err(SecretsAdminFailure::Usage(_))), "a vault is named with its master key");
}
