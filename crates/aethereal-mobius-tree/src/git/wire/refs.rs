//! The ref advertisement a Smart HTTP remote answers `GET info/refs?service=<service>` with (ADR-0068).
//!
//! ```text
//! # service=git-upload-pack\n
//! 0000
//! <oid> <ref>\0<capabilities>\n
//! <oid> <ref>\n
//! 0000
//! ```
//!
//! An empty repository advertises the one ref `capabilities^{}` under the zero name, to carry its capabilities.

use super::pkt_line::{PktLine, read_section_line, text_line};
use super::{Service, WireError};
use crate::git::{GitOid, HEX_LENGTH};
use aethereal_data::Str;
use alloc::vec::Vec;
use core::str::from_utf8;

/// The line that opens a Smart HTTP advertisement, before the service it names.
const SERVICE_PREFIX: &str = "# service=";
/// The name of the ref an empty repository advertises to carry its capabilities.
const CAPABILITIES_REF: &str = "capabilities^{}";
/// The capability naming where a symbolic ref points, `symref=<ref>:<target>`.
const SYMREF_PREFIX: &str = "symref=";

/// What a remote advertised: its refs and what it can do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RefAdvertisement {
    /// The refs in the order the remote sent them, peeled tags (`refs/tags/<tag>^{}`) among them.
    pub refs: Vec<AdvertisedRef>,
    /// The capabilities the first line carried.
    pub capabilities: Capabilities,
}

impl RefAdvertisement {
    /// The object the ref `ref_name` names: none when the remote does not advertise it.
    #[must_use]
    pub fn find(&self, ref_name: &str) -> Option<GitOid> {
        self.refs.iter().find(|advertised| advertised.name == ref_name).map(|advertised| advertised.oid)
    }

    /// The ref `HEAD` points to, as the remote's `symref` capability names it: none when it names none.
    #[must_use]
    pub fn head_target(&self) -> Option<&str> {
        self.capabilities.symref("HEAD")
    }
}

/// One advertised ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvertisedRef {
    /// The object it names.
    pub oid: GitOid,
    /// Its name, such as `HEAD` or `refs/heads/main`.
    pub name: Str,
}

/// The capabilities a remote advertised, each as it was sent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Capabilities {
    /// Every capability, in the order sent, `name` or `name=value`.
    pub raw: Vec<Str>,
    /// Each `symref=<ref>:<target>`, as its ref and target.
    pub symrefs: Vec<(Str, Str)>,
}

impl Capabilities {
    /// The capabilities of the space-separated list `text`.
    fn parse(text: &str) -> Result<Self, WireError> {
        let mut capabilities = Self::default();
        for word in text.split(' ').filter(|word| !word.is_empty()) {
            if let Some(symref) = word.strip_prefix(SYMREF_PREFIX) {
                let Some((name, target)) = symref.split_once(':') else {
                    return Err(WireError::MalformedLine { line: Str::copy_str(word) });
                };
                capabilities.symrefs.push((Str::copy_str(name), Str::copy_str(target)));
            }
            capabilities.raw.push(Str::copy_str(word));
        }
        Ok(capabilities)
    }

    /// Whether the remote advertised `name`, bare or with a value.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.raw
            .iter()
            .any(|word| word.as_str().split_once('=').map_or(word.as_str(), |(word_name, _)| word_name) == name)
    }

    /// Where the symbolic ref `name` points: none when the remote names no target for it.
    #[must_use]
    pub fn symref(&self, name: &str) -> Option<&str> {
        self.symrefs.iter().find(|(symref, _)| symref == name).map(|(_, target)| target.as_str())
    }

    /// Whether the remote multiplexes its response over `side-band-64k`.
    #[must_use]
    pub fn side_band_64k(&self) -> bool {
        self.has("side-band-64k")
    }

    /// Whether the remote multiplexes its response over the older 1000-byte `side-band`.
    #[must_use]
    pub fn side_band(&self) -> bool {
        self.has("side-band")
    }

    /// Whether the remote serves shallow fetches.
    #[must_use]
    pub fn shallow(&self) -> bool {
        self.has("shallow")
    }

    /// Whether the remote reads and writes `OFS_DELTA` entries.
    #[must_use]
    pub fn ofs_delta(&self) -> bool {
        self.has("ofs-delta")
    }

    /// Whether the remote reports each ref's status after a push.
    #[must_use]
    pub fn report_status(&self) -> bool {
        self.has("report-status")
    }

    /// Whether the remote moves a push's refs all or none.
    #[must_use]
    pub fn atomic(&self) -> bool {
        self.has("atomic")
    }

    /// Whether the remote deletes refs a push updates to the zero name.
    #[must_use]
    pub fn delete_refs(&self) -> bool {
        self.has("delete-refs")
    }
}

/// The advertisement of `expected` that `bytes`, the body of `GET info/refs?service=<expected>`, holds.
pub fn parse_ref_advertisement(bytes: &[u8], expected: Service) -> Result<RefAdvertisement, WireError> {
    let (header, rest) = read_section_line(bytes)?;
    let PktLine::Data(header) = header else {
        return Err(WireError::MissingServiceHeader);
    };
    let header = utf8(text_line(header))?;
    if let Some(message) = header.strip_prefix("ERR ") {
        return Err(WireError::RemoteError(Str::copy_str(message)));
    }
    let service = header.strip_prefix(SERVICE_PREFIX).ok_or(WireError::MissingServiceHeader)?;
    if service != expected.as_str() {
        return Err(WireError::WrongService { expected, actual: Str::copy_str(service) });
    }

    let (flush, mut rest) = read_section_line(rest)?;
    if flush != PktLine::Flush {
        return Err(WireError::MissingFlush);
    }

    let mut advertisement = RefAdvertisement::default();
    let mut first = true;
    loop {
        let (line, after) = read_section_line(rest)?;
        rest = after;
        let data = match line {
            PktLine::Data(data) => text_line(data),
            PktLine::Flush => break,
            PktLine::Delim | PktLine::ResponseEnd => return Err(WireError::UnexpectedPacket),
        };

        // Only the first line carries capabilities, after a NUL.
        let (line, capabilities) = match data.iter().position(|&byte| byte == 0) {
            Some(nul) if first => (&data[..nul], Some(&data[nul + 1..])),
            _ => (data, None),
        };
        if let Some(capabilities) = capabilities {
            advertisement.capabilities = Capabilities::parse(utf8(capabilities)?)?;
        }

        let (oid, name) = parse_ref_line(utf8(line)?)?;

        // An empty repository's placeholder only carries the capabilities; it is no ref.
        let placeholder = first && oid == GitOid::ZERO && name == CAPABILITIES_REF;
        first = false;
        if !placeholder {
            advertisement.refs.push(AdvertisedRef { oid, name: Str::copy_str(name) });
        }
    }

    if !rest.is_empty() {
        return Err(WireError::TrailingBytes { length_bytes: rest.len() });
    }
    Ok(advertisement)
}

/// The object and ref name of `<oid> <ref>`.
fn parse_ref_line(line: &str) -> Result<(GitOid, &str), WireError> {
    let malformed = || WireError::MalformedLine { line: Str::copy_str(line) };
    let (oid, name) = line.split_at_checked(HEX_LENGTH).ok_or_else(malformed)?;
    let name = name.strip_prefix(' ').ok_or_else(malformed)?;
    check_ref_name(name)?;
    Ok((GitOid::parse_hex(oid)?, name))
}

/// Refuses a ref name that is empty, or holds a NUL, whitespace, or control byte, which would break its line.
pub(super) fn check_ref_name(name: &str) -> Result<(), WireError> {
    let breaks_line = |byte: &u8| byte.is_ascii_whitespace() || byte.is_ascii_control();
    if name.is_empty() || name.as_bytes().iter().any(breaks_line) {
        return Err(WireError::InvalidRefName { ref_name: Str::copy_str(name) });
    }
    Ok(())
}

/// `bytes` as UTF-8 text.
pub(super) fn utf8(bytes: &[u8]) -> Result<&str, WireError> {
    from_utf8(bytes).map_err(|_| WireError::NonUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::wire::{write_flush, write_pkt_line};
    use alloc::string::ToString;
    use alloc::vec;

    const MAIN: &str = "19be2e873665155650daef409035f429b945cdfa";
    const TAG: &str = "0123456789abcdef00ff102030405060708090a0";

    fn oid(text: &str) -> GitOid {
        let Ok(oid) = GitOid::parse_hex(text) else {
            panic!("{text} is an object name");
        };
        oid
    }

    /// The pkt-lines of `lines`, the advertisement's flush closing them.
    fn advertisement(service: &str, lines: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        assert_eq!(write_pkt_line(&mut out, &[b"# service=", service.as_bytes(), b"\n"].concat()), Ok(()));
        write_flush(&mut out);
        for line in lines {
            assert_eq!(write_pkt_line(&mut out, line), Ok(()));
        }
        write_flush(&mut out);
        out
    }

    #[test]
    fn a_repository_advertises_its_refs_peeled_tags_and_capabilities() {
        // Catches the capabilities read into the first ref's name, a peeled tag refused or dropped, `HEAD`'s symref
        // lost, and a capability with a value not found by its name.
        let first = [
            MAIN.as_bytes(),
            b" HEAD\0multi_ack side-band-64k ofs-delta shallow symref=HEAD:refs/heads/main agent=git/2.47\n",
        ]
        .concat();
        let main = [MAIN, " refs/heads/main\n"].concat();
        let tag = [TAG, " refs/tags/v1\n"].concat();
        let peeled = [MAIN, " refs/tags/v1^{}\n"].concat();
        let bytes = advertisement("git-upload-pack", &[&first, main.as_bytes(), tag.as_bytes(), peeled.as_bytes()]);
        let Ok(advertised) = parse_ref_advertisement(&bytes, Service::UploadPack) else {
            panic!("the advertisement parses");
        };
        let names: Vec<&str> = advertised.refs.iter().map(|advertised| advertised.name.as_str()).collect();
        assert_eq!(names, ["HEAD", "refs/heads/main", "refs/tags/v1", "refs/tags/v1^{}"]);
        assert_eq!(advertised.find("refs/heads/main"), Some(oid(MAIN)));
        assert_eq!(advertised.find("refs/tags/v1"), Some(oid(TAG)));
        assert_eq!(advertised.find("refs/heads/other"), None);
        assert_eq!(advertised.head_target(), Some("refs/heads/main"));
        let capabilities = &advertised.capabilities;
        assert!(capabilities.side_band_64k() && capabilities.ofs_delta() && capabilities.shallow());
        assert!(capabilities.has("agent") && capabilities.has("multi_ack"));
        assert!(!capabilities.side_band() && !capabilities.report_status() && !capabilities.atomic());
    }

    #[test]
    fn an_empty_repository_advertises_capabilities_and_no_refs() {
        // Catches the empty repository's placeholder taken for a ref named `capabilities^{}`.
        let line =
            [GitOid::ZERO.to_string().as_bytes(), b" capabilities^{}\0report-status delete-refs atomic\n"].concat();
        let bytes = advertisement("git-receive-pack", &[&line]);
        let Ok(advertised) = parse_ref_advertisement(&bytes, Service::ReceivePack) else {
            panic!("the advertisement parses");
        };
        assert_eq!(advertised.refs, vec![]);
        assert!(advertised.capabilities.report_status() && advertised.capabilities.delete_refs());
        assert!(advertised.capabilities.atomic());
        assert_eq!(advertised.head_target(), None);
    }

    #[test]
    fn another_service_a_missing_flush_or_a_bad_line_is_refused() {
        // Catches a receive-pack advertisement read as upload-pack's, the flush after the header or after the refs
        // not required, and a ref line with a short name or a name that breaks its line accepted.
        let main = [MAIN, " refs/heads/main\n"].concat();
        let bytes = advertisement("git-receive-pack", &[main.as_bytes()]);
        assert_eq!(
            parse_ref_advertisement(&bytes, Service::UploadPack),
            Err(WireError::WrongService {
                expected: Service::UploadPack,
                actual: Str::from_static("git-receive-pack")
            })
        );
        assert_eq!(
            parse_ref_advertisement(&bytes[..bytes.len() - 4], Service::ReceivePack),
            Err(WireError::MissingFlush)
        );

        let mut unflushed = Vec::new();
        assert_eq!(write_pkt_line(&mut unflushed, b"# service=git-upload-pack\n"), Ok(()));
        assert_eq!(write_pkt_line(&mut unflushed, main.as_bytes()), Ok(()));
        assert_eq!(parse_ref_advertisement(&unflushed, Service::UploadPack), Err(WireError::MissingFlush));
        assert_eq!(parse_ref_advertisement(b"0000", Service::UploadPack), Err(WireError::MissingServiceHeader));

        let short = advertisement("git-upload-pack", &[b"abc refs/heads/main\n"]);
        assert!(matches!(parse_ref_advertisement(&short, Service::UploadPack), Err(WireError::MalformedLine { .. })));
        let spaced = [MAIN, " refs/heads/a b\n"].concat();
        let spaced = advertisement("git-upload-pack", &[spaced.as_bytes()]);
        assert_eq!(
            parse_ref_advertisement(&spaced, Service::UploadPack),
            Err(WireError::InvalidRefName { ref_name: Str::from_static("refs/heads/a b") })
        );
    }
}
