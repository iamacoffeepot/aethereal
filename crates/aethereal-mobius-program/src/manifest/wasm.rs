//! A WebAssembly module's custom sections, read from its bytes as the binary format lays them out, with nothing
//! compiled (ADR-0064, §5).

use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// What a module's bytes begin with: its magic, then its version, 1.
const PREAMBLE: [u8; 8] = *b"\0asm\x01\0\0\0";

/// The id of a custom section.
const CUSTOM: u8 = 0;

/// The payload of the custom section named `name` in the module `wasm`, past its name: none when it has none.
///
/// # Errors
///
/// [`WasmError`] when the bytes are not a module of version 1, a section runs past them, or two sections bear the name.
pub fn read_wasm_section<'a>(wasm: &'a [u8], name: &str) -> Result<Option<&'a [u8]>, WasmError> {
    let mut rest = wasm.strip_prefix(&PREAMBLE).ok_or(WasmError::NotWasm)?;
    let mut found = Vec::new();
    while let Some((&id, after)) = rest.split_first() {
        let mut after = after;
        let size = leb128(&mut after)?;
        let (contents, next) = after.split_at_checked(size).ok_or(WasmError::Truncated)?;
        rest = next;
        if id != CUSTOM {
            continue;
        }

        let mut contents = contents;
        let length = leb128(&mut contents)?;
        let (named, payload) = contents.split_at_checked(length).ok_or(WasmError::Truncated)?;
        if named == name.as_bytes() {
            found.push(payload);
        }
    }

    match found.as_slice() {
        [] => Ok(None),
        [payload] => Ok(Some(payload)),
        _ => Err(WasmError::Repeated),
    }
}

/// Reads an unsigned LEB128 number of at most 32 bits, as a module writes sizes and lengths, from the front of
/// `input`.
fn leb128(input: &mut &[u8]) -> Result<usize, WasmError> {
    let mut value = 0_u32;
    for group in 0..5 {
        let (&byte, rest) = input.split_first().ok_or(WasmError::Truncated)?;
        *input = rest;
        let bits = u32::from(byte & 0x7f);

        // The fifth byte holds the last 4 of 32 bits: a bit past them is a number a `u32` does not hold.
        if group == 4 && bits > 0x0f {
            return Err(WasmError::Overlong);
        }

        value |= bits << (7 * group);
        if byte & 0x80 == 0 {
            return usize::try_from(value).map_err(|_| WasmError::Overlong);
        }
    }

    Err(WasmError::Overlong)
}

/// Why a module's sections do not read (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WasmError {
    /// The bytes do not begin as a module of version 1 does.
    NotWasm,
    /// A section, or a number in one, runs past the bytes.
    Truncated,
    /// A number is longer than 5 bytes, or past what 32 bits hold.
    Overlong,
    /// Two custom sections bear the name read.
    Repeated,
}

impl fmt::Display for WasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotWasm => "the bytes are not a WebAssembly module of version 1",
            Self::Truncated => "a section runs past the module's bytes",
            Self::Overlong => "a number in the module is past 32 bits",
            Self::Repeated => "two custom sections bear the name",
        })
    }
}

impl Error for WasmError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{custom, module, section};
    use alloc::vec;

    #[test]
    fn the_named_section_is_found_past_others() {
        // Catches a scanner that stops at the first section, takes a custom section by a prefix of its name, or reads
        // a size of more than one byte as its first byte alone.
        let large = vec![7; 300];
        let wasm = module(&[
            section(1, &[0x60, 0, 0], 1),
            custom("aethereal", b"prefix"),
            section(10, &large, 3),
            custom("aethereal.mobius.programs", &large),
        ]);
        assert_eq!(read_wasm_section(&wasm, "aethereal.mobius.programs"), Ok(Some(large.as_slice())));
        assert_eq!(read_wasm_section(&wasm, "aethereal.absent"), Ok(None));
    }

    #[test]
    fn bytes_that_are_not_a_whole_module_are_refused() {
        // Catches a scanner that reads past its bytes, takes another format's bytes, or picks one of two sections a
        // module bears under the name, so what it reads depends on which.
        let whole = module(&[custom("aethereal.mobius.programs", b"manifest")]);
        let cut = &whole[..whole.len() - 1];
        let twice = module(&[custom("aethereal.mobius.programs", b"one"), custom("aethereal.mobius.programs", b"two")]);
        let mut versioned = whole.clone();
        versioned[4] = 2;
        let overlong = [PREAMBLE.to_vec(), vec![CUSTOM, 0x80, 0x80, 0x80, 0x80, 0x10]].concat();
        assert_eq!(read_wasm_section(cut, "aethereal.mobius.programs"), Err(WasmError::Truncated));
        assert_eq!(read_wasm_section(&twice, "aethereal.mobius.programs"), Err(WasmError::Repeated));
        assert_eq!(read_wasm_section(&versioned, "aethereal.mobius.programs"), Err(WasmError::NotWasm));
        assert_eq!(read_wasm_section(&overlong, "aethereal.mobius.programs"), Err(WasmError::Overlong));
    }
}
