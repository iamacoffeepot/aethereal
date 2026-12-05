//! A secret's bytes read from standard input, never from an argument: typed at a terminal with its echo off, or
//! brought by a pipe, into buffers wiped as they are dropped.

use super::SecretsAdminFailure;
use std::io::{self, Read, Write};
use std::process::Command;
use zeroize::Zeroizing;

/// The bytes each read asks for at the least: as many as std's buffer before standard input holds, so a read of
/// standard input skips that buffer, which is never wiped, and the secret's bytes land in the wiped buffer alone.
const READ_BYTES: usize = 8 * 1024;

/// The most bytes a secret read holds: far past any key or token, and short of what a vault file holds.
const MOST_SECRET_BYTES: usize = 1 << 20;

/// What standard input is, and so how a secret's bytes are read from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretTyping {
    /// A terminal, where a person types the secret: prompted for on standard error, with the terminal's echo off while
    /// it is typed, and read to the end of its line.
    Terminal,
    /// A pipe or a file, which brings the secret: read to its end.
    Piped,
}

/// The secret on `stdin`, read as `typing` says, with one line end after it (`\n` or `\r\n`) trimmed unless `raw`.
///
/// # Errors
///
/// [`SecretsAdminFailure::Echoing`] when a terminal's echo is not turned off, [`SecretsAdminFailure::Oversized`] when
/// the secret is past the most bytes one holds, and [`SecretsAdminFailure::Io`] when standard input or error fails.
pub(super) fn secret(
    stdin: &mut dyn Read,
    typing: SecretTyping,
    raw: bool,
    stderr: &mut dyn Write,
) -> Result<Zeroizing<Vec<u8>>, SecretsAdminFailure> {
    let mut read = match typing {
        SecretTyping::Piped => wiped(stdin, typing)?,
        SecretTyping::Terminal => {
            write!(stderr, "Secret value: ")?;
            stderr.flush()?;
            let unechoed = Unechoed::begin()?;
            let read = wiped(stdin, typing);
            drop(unechoed);
            // The line end the person typed was not echoed, so the next output would follow the prompt on its line.
            writeln!(stderr)?;
            read?
        }
    };
    if !raw {
        trim_line_end(&mut read);
    }

    Ok(read)
}

/// The bytes `input` brings, to its end, or to the end of a line when `typing` is a terminal's, in a buffer wiped as
/// it is dropped. A buffer outgrown is copied into one twice its size and wiped as it is let go, so no copy of the
/// bytes is left unwiped behind it.
fn wiped(input: &mut dyn Read, typing: SecretTyping) -> Result<Zeroizing<Vec<u8>>, SecretsAdminFailure> {
    let mut read = Zeroizing::new(vec![0; 2 * READ_BYTES]);
    let mut filled = 0;
    loop {
        if read.len() - filled < READ_BYTES {
            let mut grown = Zeroizing::new(vec![0; 2 * read.len()]);
            grown[..filled].copy_from_slice(&read[..filled]);
            read = grown;
        }
        let count = match input.read(&mut read[filled..]) {
            Ok(count) => count,
            Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
            Err(why) => return Err(SecretsAdminFailure::Io(why)),
        };
        if count == 0 {
            break;
        }
        filled += count;
        if filled > MOST_SECRET_BYTES {
            return Err(SecretsAdminFailure::Oversized);
        }

        // A terminal hands over one line a read, so the line a person typed ends the secret.
        let typed = typing == SecretTyping::Terminal;
        let line_ended = read[filled - 1] == b'\n';
        if typed && line_ended {
            break;
        }
    }
    read.truncate(filled);

    Ok(read)
}

/// Trims one line end, `\r\n` or `\n`, from the end of `read`: what `echo` or a typed line adds after a secret. The
/// bytes trimmed stay in the buffer's spare room, which is wiped with it.
fn trim_line_end(read: &mut Zeroizing<Vec<u8>>) {
    let ends = if read.ends_with(b"\r\n") {
        2
    } else {
        usize::from(read.ends_with(b"\n"))
    };
    let kept = read.len() - ends;
    read.truncate(kept);
}

/// The terminal's echo, off for as long as this lives and back on as it drops, unwinding or not: through `stty`, which
/// works on the terminal it inherits as its standard input. A process killed while it lives leaves the echo off, which
/// `stty echo` turns back on.
struct Unechoed;

impl Unechoed {
    /// Turns the terminal's echo off.
    ///
    /// # Errors
    ///
    /// [`SecretsAdminFailure::Echoing`] when `stty` does not run or does not succeed.
    #[cfg(unix)]
    fn begin() -> Result<Self, SecretsAdminFailure> {
        let turned_off = Command::new("stty").arg("-echo").status().is_ok_and(|status| status.success());
        if !turned_off {
            return Err(SecretsAdminFailure::Echoing);
        }

        Ok(Self)
    }

    /// A host with no `stty` keeps its terminal's echo on, so a secret is not typed there, only piped.
    ///
    /// # Errors
    ///
    /// [`SecretsAdminFailure::Echoing`], always.
    #[cfg(not(unix))]
    const fn begin() -> Result<Self, SecretsAdminFailure> {
        Err(SecretsAdminFailure::Echoing)
    }
}

impl Drop for Unechoed {
    fn drop(&mut self) {
        // Nothing more can be done for a terminal whose echo does not come back on than the failure's own message.
        let _ = Command::new("stty").arg("echo").status();
    }
}
