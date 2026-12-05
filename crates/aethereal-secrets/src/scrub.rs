//! Redacting a secret from bytes about to leave the trusted side, such as an error body bound for a program or the
//! journal (ADR-0067, §2).

use core::{iter, mem};
use zeroize::Zeroizing;

/// What each form of a secret found is replaced with.
pub const REDACTED: &[u8] = b"[REDACTED]";

/// The fewest bytes a secret is scrubbed at: a shorter one would match ordinary text by chance.
pub const SCRUBBED_BYTES: usize = 8;

/// The digits of standard Base64 (RFC 4648, section 4).
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The digits of URL-safe Base64 (RFC 4648, section 5).
const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Replaces each occurrence in `buf` of `secret` with [`REDACTED`], as its raw bytes, in standard Base64 padded and
/// unpadded, in URL-safe Base64 unpadded, and percent-encoded with uppercase or lowercase digits, and answers how many
/// it replaced. A secret shorter than [`SCRUBBED_BYTES`] is left alone, and answers none.
///
/// `buf` is read once, from its start: at each place the longest form found there is replaced, and the scan goes on
/// after it, so a replacement is never matched again. The encoded forms are made in buffers wiped as they are dropped,
/// and when anything is replaced the bytes `buf` held are wiped too.
///
/// It does not decompress a body, catch other encodings (such as hexadecimal), or find a secret split across two
/// buffers: a caller scrubbing a stream keeps an overlap of its own.
pub fn scrub_bytes(secret: &[u8], buf: &mut Vec<u8>) -> usize {
    if secret.len() < SCRUBBED_BYTES {
        return 0;
    }

    let forms = forms(secret);
    let mut scrubbed: Vec<u8> = Vec::new();
    let mut count = 0;
    let mut copied = 0;
    let mut at = 0;
    while at < buf.len() {
        let rest = &buf[at..];
        let Some(form) = forms.iter().find(|form| rest.starts_with(form)) else {
            at += 1;
            continue;
        };
        scrubbed.extend_from_slice(&buf[copied..at]);
        scrubbed.extend_from_slice(REDACTED);
        count += 1;
        at += form.len();
        copied = at;
    }
    if count == 0 {
        return 0;
    }

    scrubbed.extend_from_slice(&buf[copied..]);
    drop(Zeroizing::new(mem::replace(buf, scrubbed)));

    count
}

/// The forms of `secret` scrubbed, each once, longest first: so at a place where a padded form is found, it is
/// replaced whole rather than the unpadded form within it. Forms that spell the same bytes, as a secret of unreserved
/// characters and its percent-encoding do, sort beside each other and are kept once.
fn forms(secret: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let padded = base64(secret, STANDARD, true);
    let unpadded = base64(secret, STANDARD, false);
    let url_safe = base64(secret, URL_SAFE, false);
    let upper = percent(secret, b"0123456789ABCDEF");
    let lower = percent(secret, b"0123456789abcdef");
    let mut forms = vec![Zeroizing::new(secret.to_vec()), padded, unpadded, url_safe, upper, lower];
    forms.sort_by(|one, other| other.len().cmp(&one.len()).then_with(|| one.as_slice().cmp(other.as_slice())));
    forms.dedup();

    forms
}

/// `bytes` in Base64 written with `digits`, padded with `=` to a multiple of four when `padded`.
fn base64(bytes: &[u8], digits: &[u8; 64], padded: bool) -> Zeroizing<Vec<u8>> {
    // Room for the whole form up front, so the buffer is never moved and leaves no copy behind.
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len().div_ceil(3) * 4));
    for group in bytes.chunks(3) {
        let bits = group.iter().fold(0_u32, |bits, &byte| bits << 8 | u32::from(byte)) << (8 * (3 - group.len()));
        for place in 0..=group.len() {
            // Six bits pick one of the 64 digits.
            let sextet = (bits >> (18 - 6 * place) & 0x3F) as usize;
            out.push(digits[sextet]);
        }
        if padded {
            out.extend(iter::repeat_n(b'=', 3 - group.len()));
        }
    }

    out
}

/// `bytes` percent-encoded (RFC 3986, section 2.1) with the hexadecimal `digits`: every byte but the unreserved
/// letters, digits, `-`, `.`, `_`, and `~` written as `%` and its two digits.
fn percent(bytes: &[u8], digits: &[u8; 16]) -> Zeroizing<Vec<u8>> {
    // Room for every byte encoded, so the buffer is never moved and leaves no copy behind.
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len() * 3));
    for &byte in bytes {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if unreserved {
            out.push(byte);
            continue;
        }
        out.extend_from_slice(&[b'%', digits[usize::from(byte >> 4)], digits[usize::from(byte & 0x0F)]]);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A secret whose Base64 forms differ, padded and not, standard and URL-safe, and whose percent-encoded forms
    /// differ from its raw bytes and from each other's case.
    const SECRET: &[u8] = b"k3y/with+odd?\xfa\xfb";

    /// `text` scrubbed of `secret`, and how many were replaced.
    fn scrubbed(secret: &[u8], text: &[u8]) -> (Vec<u8>, usize) {
        let mut buf = text.to_vec();
        let count = scrub_bytes(secret, &mut buf);

        (buf, count)
    }

    #[test]
    fn each_form_is_named_as_its_standard_writes_it() {
        // Tripwire: the forms are written by hand, so each is checked against what RFC 4648 and RFC 3986 spell for the
        // secret, padding and digits included; a wrong digit table or shift matches nothing a peer echoes.
        assert_eq!(&*base64(SECRET, STANDARD, true), b"azN5L3dpdGgrb2RkP/r7");
        assert_eq!(&*base64(b"secret-key", STANDARD, true), b"c2VjcmV0LWtleQ==");
        assert_eq!(&*base64(b"secret-key", STANDARD, false), b"c2VjcmV0LWtleQ");
        assert_eq!(&*base64(SECRET, URL_SAFE, false), b"azN5L3dpdGgrb2RkP_r7");
        assert_eq!(&*percent(SECRET, b"0123456789ABCDEF"), b"k3y%2Fwith%2Bodd%3F%FA%FB");
        assert_eq!(&*percent(SECRET, b"0123456789abcdef"), b"k3y%2fwith%2bodd%3f%fa%fb");
    }

    #[test]
    fn every_form_of_a_secret_is_redacted_and_counted() {
        // Catches a form left out, an unpadded match that leaves the padding of a padded one behind, and a count that
        // misses repeats.
        let text = b"raw k3y/with+odd?\xfa\xfb b64 c2VjcmV0LWtleQ== bare c2VjcmV0LWtleQ, again c2VjcmV0LWtleQ==";
        let (scrubbed_key, count) = scrubbed(b"secret-key", text);

        assert_eq!(scrubbed_key, b"raw k3y/with+odd?\xfa\xfb b64 [REDACTED] bare [REDACTED], again [REDACTED]");
        assert_eq!(count, 3);

        let text =
            b"a k3y/with+odd?\xfa\xfb b azN5L3dpdGgrb2RkP/r7 c azN5L3dpdGgrb2RkP_r7 d k3y%2Fwith%2Bodd%3F%FA%FB e \
                     k3y%2fwith%2bodd%3f%fa%fb";
        let (scrubbed_odd, count) = scrubbed(SECRET, text);

        assert_eq!(scrubbed_odd, b"a [REDACTED] b [REDACTED] c [REDACTED] d [REDACTED] e [REDACTED]");
        assert_eq!(count, 5);
    }

    #[test]
    fn a_secret_spelling_the_redaction_is_not_matched_again_in_it() {
        // Catches a scrub that runs each form over what earlier ones wrote, which matches a secret inside its own
        // replacement, nests the redaction, and counts it twice.
        let (scrubbed_text, count) = scrubbed(b"REDACTED", b"x REDACTED y");

        assert_eq!(scrubbed_text, b"x [REDACTED] y");
        assert_eq!(count, 1);
    }

    #[test]
    fn a_short_secret_and_a_buffer_without_one_are_left_alone() {
        // Catches a short secret scrubbed, which would redact ordinary text it happens to match, and a buffer rewritten
        // when nothing in it matched.
        assert_eq!(scrubbed(b"1234567", b"pin 1234567"), (b"pin 1234567".to_vec(), 0));
        assert_eq!(scrubbed(b"12345678", b"pin 1234567"), (b"pin 1234567".to_vec(), 0));
        assert_eq!(scrubbed(b"12345678", b"pin 12345678"), (b"pin [REDACTED]".to_vec(), 1));
    }
}
