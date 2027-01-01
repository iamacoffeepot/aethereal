//! Guest ABI cache keying and WebAssembly `aethereal.abi` custom-section verification (ADR-0015).
//!
//! Ensures cached `.wasm` guest builds are keyed by the workspace host's [`GUEST_ABI_HASH`] and that any artifact
//! carrying an `aethereal.abi` section matches before reuse or embedding.

use aethereal_actor::{ABI_SECTION, GUEST_ABI_HASH, guest_abi_hash};
use std::fmt;
use std::fs;
use std::path::Path;

/// WebAssembly binary magic header (`\0asm`) plus version 1 (`0x01 0x00 0x00 0x00`).
pub const WASM_HEADER: [u8; 8] = *b"\0asm\x01\0\0\0";

/// WebAssembly custom section identifier byte.
const CUSTOM_SECTION_ID: u8 = 0;

/// Mismatch between a `.wasm` artifact's `aethereal.abi` custom section and the workspace host ABI hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiMismatch {
    /// Hash parsed from the module's `aethereal.abi` section, or `None` when the section was malformed.
    pub found: Option<u64>,
    /// Expected host [`GUEST_ABI_HASH`].
    pub expected: u64,
}

impl fmt::Display for AbiMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.found {
            Some(found) => write!(f, "guest ABI 0x{found:016x} does not match host ABI 0x{:016x}", self.expected,),
            None => write!(f, "malformed `{ABI_SECTION}` custom section (expected host ABI 0x{:016x})", self.expected,),
        }
    }
}

/// Returns the ABI-keyed shared guest target directory name (`<base>-abi-<16-hex>`).
///
/// Keying the shared target directory by [`GUEST_ABI_HASH`] keeps Cargo fingerprints warm across normal edits while
/// atomically isolating builds whenever the guest ABI changes.
#[must_use]
pub fn abi_target_subdir(base: &str, abi_hash: u64) -> String {
    format!("{base}-abi-{abi_hash:016x}")
}

/// Returns the payload bytes of the first WebAssembly custom section named `section_name`, or `None` if absent or not
/// a valid WebAssembly binary.
#[must_use]
pub fn find_custom_section<'a>(wasm: &'a [u8], section_name: &str) -> Option<&'a [u8]> {
    if wasm.len() < WASM_HEADER.len() || wasm[..WASM_HEADER.len()] != WASM_HEADER {
        return None;
    }

    let mut offset = WASM_HEADER.len();
    while offset < wasm.len() {
        let section_id = *wasm.get(offset)?;
        offset += 1;
        let section_bytes = read_var_u32(wasm, &mut offset)?;
        let section_end = offset.checked_add(section_bytes)?;
        let section_slice = wasm.get(offset..section_end)?;
        offset = section_end;

        if section_id != CUSTOM_SECTION_ID {
            continue;
        }
        let mut inner = 0_usize;
        let name_bytes = read_var_u32(section_slice, &mut inner)?;
        let name_end = inner.checked_add(name_bytes)?;
        let name_slice = section_slice.get(inner..name_end)?;
        if name_slice == section_name.as_bytes() {
            return section_slice.get(name_end..);
        }
    }

    None
}

/// Parses the [`GUEST_ABI_HASH`] embedded in `wasm`'s `aethereal.abi` custom section, if present and valid.
#[must_use]
pub fn read_wasm_abi_hash(wasm: &[u8]) -> Option<u64> {
    let payload = find_custom_section(wasm, ABI_SECTION)?;

    guest_abi_hash(Some(payload))
}

/// Verifies that `wasm`, if it declares an `aethereal.abi` custom section, matches `expected_abi`.
///
/// Non-actor WebAssembly modules without an `aethereal.abi` section are accepted unchanged.
///
/// # Errors
///
/// Returns [`AbiMismatch`] if `wasm` contains an `aethereal.abi` custom section whose hash is malformed or differs
/// from `expected_abi`.
pub fn verify_wasm_abi(wasm: &[u8], expected_abi: u64) -> Result<(), AbiMismatch> {
    let Some(payload) = find_custom_section(wasm, ABI_SECTION) else {
        return Ok(());
    };
    let found = guest_abi_hash(Some(payload));
    if found == Some(expected_abi) {
        return Ok(());
    }

    Err(AbiMismatch { found, expected: expected_abi })
}

/// Removes an existing cached `.wasm` at `wasm_path` when its `aethereal.abi` custom section does not match
/// `expected_abi`, returning `true` if a stale artifact was invalidated.
#[allow(clippy::disallowed_methods, reason = "build script inspects and removes stale cached guest wasm artifacts")]
pub fn invalidate_stale_cached_wasm(wasm_path: &Path, expected_abi: u64) -> bool {
    let Ok(bytes) = fs::read(wasm_path) else {
        return false;
    };
    if verify_wasm_abi(&bytes, expected_abi).is_ok() {
        return false;
    }
    let _ = fs::remove_file(wasm_path);

    true
}

/// Verifies the built `.wasm` artifact on disk against the current workspace [`GUEST_ABI_HASH`].
///
/// # Panics
///
/// Panics if the artifact cannot be read or carries a mismatched `aethereal.abi` custom section.
#[allow(clippy::disallowed_methods, reason = "build script reads built guest wasm artifact to verify ABI match")]
pub fn assert_built_wasm_matches_host_abi(wasm_path: &Path, label: &str) {
    let bytes = fs::read(wasm_path).unwrap_or_else(|error| {
        panic!("read built guest wasm `{}` for `{label}`: {error}", wasm_path.display());
    });
    if let Err(mismatch) = verify_wasm_abi(&bytes, GUEST_ABI_HASH) {
        panic!(
            "bundled guest `{label}` at `{}` failed ABI check: {mismatch}; clean the guest target cache and rebuild",
            wasm_path.display(),
        );
    }
}

fn read_var_u32(bytes: &[u8], offset: &mut usize) -> Option<usize> {
    let mut result: u32 = 0;
    let mut shift: u32 = 0;
    loop {
        let byte = *bytes.get(*offset)?;
        *offset += 1;
        let low = u32::from(byte & 0x7f);
        result |= low.checked_shl(shift)?;
        if (byte & 0x80) == 0 {
            return usize::try_from(result).ok();
        }
        shift += 7;
        if shift >= 35 {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::process;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn encode_var_u32(mut value: usize, out: &mut Vec<u8>) {
        loop {
            let mut byte = u8::try_from(value & 0x7f).expect("7-bit chunk fits in u8");
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn wasm_with_custom_section(name: &str, payload: &[u8]) -> Vec<u8> {
        let mut section_body = Vec::new();
        encode_var_u32(name.len(), &mut section_body);
        section_body.extend_from_slice(name.as_bytes());
        section_body.extend_from_slice(payload);

        let mut wasm = WASM_HEADER.to_vec();
        // Include a small dummy type section (id 1) before the custom section to verify section skipping.
        wasm.push(1);
        wasm.push(1);
        wasm.push(0);
        wasm.push(CUSTOM_SECTION_ID);
        encode_var_u32(section_body.len(), &mut wasm);
        wasm.extend_from_slice(&section_body);

        wasm
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason = "unit test fixture exercises cached wasm invalidation on disk")]
    fn rejects_and_invalidates_stale_abi_cached_wasm_while_accepting_matching_or_non_actor_modules() {
        // Catches stale cached `.wasm` binaries inside `guest-wasm*` being reused after `GUEST_ABI_HASH` changes.
        let stale_hash = GUEST_ABI_HASH ^ 0x0102_0304_0506_0708;
        let stale_wasm = wasm_with_custom_section(ABI_SECTION, &stale_hash.to_le_bytes());
        let fresh_wasm = wasm_with_custom_section(ABI_SECTION, &GUEST_ABI_HASH.to_le_bytes());
        let malformed_wasm = wasm_with_custom_section(ABI_SECTION, &[1, 2, 3]);
        let non_actor_wasm = wasm_with_custom_section("other.section", b"hello");

        assert_eq!(read_wasm_abi_hash(&stale_wasm), Some(stale_hash));
        assert_eq!(
            verify_wasm_abi(&stale_wasm, GUEST_ABI_HASH),
            Err(AbiMismatch { found: Some(stale_hash), expected: GUEST_ABI_HASH }),
        );
        assert_eq!(
            verify_wasm_abi(&malformed_wasm, GUEST_ABI_HASH),
            Err(AbiMismatch { found: None, expected: GUEST_ABI_HASH }),
        );
        assert_eq!(verify_wasm_abi(&fresh_wasm, GUEST_ABI_HASH), Ok(()));
        assert_eq!(verify_wasm_abi(&non_actor_wasm, GUEST_ABI_HASH), Ok(()));

        assert_ne!(
            abi_target_subdir("guest-wasm", stale_hash),
            abi_target_subdir("guest-wasm", GUEST_ABI_HASH),
            "guest target cache directory must change when GUEST_ABI_HASH changes",
        );

        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("aethereal-guest-build-abi-{}-{id}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp abi dir");
        let cached_path = dir.join("cached_guest.wasm");

        fs::write(&cached_path, &stale_wasm).expect("write stale cached wasm");
        assert!(
            invalidate_stale_cached_wasm(&cached_path, GUEST_ABI_HASH),
            "stale cached wasm with mismatched ABI must be invalidated and removed",
        );
        assert!(!cached_path.exists(), "invalidated stale cached wasm must be deleted from disk");

        fs::write(&cached_path, &fresh_wasm).expect("write fresh cached wasm");
        assert!(!invalidate_stale_cached_wasm(&cached_path, GUEST_ABI_HASH), "matching cached wasm must be retained",);
        assert!(cached_path.exists(), "matching cached wasm must stay on disk");

        let _ = fs::remove_dir_all(&dir);
    }
}
