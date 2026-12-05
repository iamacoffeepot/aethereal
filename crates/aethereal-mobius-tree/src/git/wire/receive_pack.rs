//! `git-receive-pack`: the request a push `POST`s, naming the refs it moves and carrying the pack, and the
//! `report-status` the remote answers with (ADR-0068).
//!
//! ```text
//! <old> <new> <ref>\0report-status side-band-64k atomic\n
//! <old> <new> <ref>\n
//! 0000
//! <pack>
//! ```
//!
//! The report opens with `unpack ok` or `unpack <error>`, then `ok <ref>` or `ng <ref> <reason>` for each ref, closed
//! by a flush-pkt: as pkt-lines of its own, or carried on band 1 of `side-band-64k` when the request asked for it.

use super::WireError;
use super::pkt_line::{PktLine, read_section_line, text_line, write_flush, write_pkt_line};
use super::refs::{check_ref_name, utf8};
use super::side_band::{demux, lossy};
use crate::git::GitOid;
use aethereal_data::Str;
use alloc::format;
use alloc::vec::Vec;

/// One ref a push moves: from the object the client last saw it name to the one it is to name.
///
/// The zero name as `old_oid` creates the ref, and as `new_oid` deletes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefUpdate {
    /// The object the ref is to name now, for the remote to check it still does.
    pub old_oid: GitOid,
    /// The object it is to name.
    pub new_oid: GitOid,
    /// The ref, such as `refs/heads/main`.
    pub ref_name: Str,
}

/// What a push asks `git-receive-pack` to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivePackRequest {
    /// The refs to move; at least one.
    pub updates: Vec<RefUpdate>,
    /// The pack holding the objects the new refs reach that the remote lacks; empty when the push only deletes.
    pub pack: Vec<u8>,
    /// Multiplex the report over `side-band-64k`.
    pub side_band_64k: bool,
    /// Move all the refs or none.
    pub atomic: bool,
}

/// The body of the `POST` of `request` to `git-receive-pack`; refuses a request that moves no ref, or names one that
/// is empty or holds a NUL, whitespace, or control byte.
pub fn encode_receive_pack_request(request: &ReceivePackRequest) -> Result<Vec<u8>, WireError> {
    let Some((first, rest)) = request.updates.split_first() else {
        return Err(WireError::EmptyUpdates);
    };
    for update in &request.updates {
        check_ref_name(&update.ref_name)?;
    }

    let mut capabilities = Vec::from(["report-status"]);
    if request.side_band_64k {
        capabilities.push("side-band-64k");
    }
    if request.atomic {
        capabilities.push("atomic");
    }

    let mut out = Vec::new();
    let RefUpdate { old_oid, new_oid, ref_name } = first;
    let capabilities = capabilities.join(" ");
    write_pkt_line(&mut out, format!("{old_oid} {new_oid} {ref_name}\0{capabilities}\n").as_bytes())?;
    for RefUpdate { old_oid, new_oid, ref_name } in rest {
        write_pkt_line(&mut out, format!("{old_oid} {new_oid} {ref_name}\n").as_bytes())?;
    }
    write_flush(&mut out);
    out.extend_from_slice(&request.pack);
    Ok(out)
}

/// Whether the remote unpacked the pushed pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnpackStatus {
    /// `unpack ok`.
    Ok,
    /// `unpack <error>`: the pack could not be unpacked, and no ref moved.
    Failed(Str),
}

/// Whether the remote moved one ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefStatus {
    /// `ok <ref>`: the ref moved.
    Accepted {
        /// The ref.
        ref_name: Str,
    },
    /// `ng <ref> <reason>`: the ref did not move.
    Rejected {
        /// The ref.
        ref_name: Str,
        /// Why, as the remote says.
        reason: Str,
    },
}

impl RefStatus {
    /// The ref the status is of.
    #[must_use]
    pub fn ref_name(&self) -> &str {
        match self {
            Self::Accepted { ref_name } | Self::Rejected { ref_name, .. } => ref_name,
        }
    }

    /// Whether the ref moved.
    #[must_use]
    pub const fn is_ok(&self) -> bool {
        matches!(self, Self::Accepted { .. })
    }
}

/// What `git-receive-pack` reported of a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportStatus {
    /// Whether the pack was unpacked.
    pub unpack: UnpackStatus,
    /// Each ref's status, in the order the remote sent them.
    pub refs: Vec<RefStatus>,
    /// Each progress message of band 2.
    pub progress: Vec<Str>,
}

impl ReportStatus {
    /// Whether the pack was unpacked and every ref moved.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.unpack == UnpackStatus::Ok && self.refs.iter().all(RefStatus::is_ok)
    }
}

/// The report that `bytes`, the body of `git-receive-pack`'s answer, holds; `side_band` is whether the request asked
/// for `side-band-64k`.
pub fn parse_receive_pack_response(bytes: &[u8], side_band: bool) -> Result<ReportStatus, WireError> {
    if !side_band {
        return parse_report(bytes, Vec::new());
    }

    let demuxed = demux(bytes)?;
    parse_report(&demuxed.data, demuxed.progress)
}

/// The report-status pkt-lines of `bytes`, which must end with the flush-pkt that closes them.
fn parse_report(bytes: &[u8], progress: Vec<Str>) -> Result<ReportStatus, WireError> {
    let (line, mut rest) = read_section_line(bytes)?;
    let PktLine::Data(data) = line else {
        return Err(WireError::MissingUnpackStatus);
    };
    let unpack = match utf8(text_line(data))?.strip_prefix("unpack ") {
        Some("ok") => UnpackStatus::Ok,
        Some(error) => UnpackStatus::Failed(Str::copy_str(error)),
        None => return Err(WireError::MissingUnpackStatus),
    };

    let mut refs = Vec::new();
    loop {
        let (line, after) = read_section_line(rest)?;
        rest = after;
        let data = match line {
            PktLine::Data(data) => text_line(data),
            PktLine::Flush => break,
            PktLine::Delim | PktLine::ResponseEnd => return Err(WireError::UnexpectedPacket),
        };
        refs.push(parse_ref_status(data)?);
    }

    if !rest.is_empty() {
        return Err(WireError::TrailingBytes { length_bytes: rest.len() });
    }
    Ok(ReportStatus { unpack, refs, progress })
}

/// The status `ok <ref>` or `ng <ref> <reason>` names.
fn parse_ref_status(line: &[u8]) -> Result<RefStatus, WireError> {
    let text = utf8(line)?;
    if let Some(ref_name) = text.strip_prefix("ok ") {
        check_ref_name(ref_name)?;
        return Ok(RefStatus::Accepted { ref_name: Str::copy_str(ref_name) });
    }

    let Some((ref_name, reason)) = text.strip_prefix("ng ").and_then(|rejected| rejected.split_once(' ')) else {
        return Err(WireError::MalformedLine { line: lossy(line) });
    };
    check_ref_name(ref_name)?;
    Ok(RefStatus::Rejected { ref_name: Str::copy_str(ref_name), reason: Str::copy_str(reason) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::pack::fixture::OFS_PACK;
    use crate::git::wire::side_band::tests::write_band;
    use alloc::vec;

    const FIRST: &str = "db6746b4f60d5aae026e6725dc9e5fae06dd9431";
    const SECOND: &str = "19be2e873665155650daef409035f429b945cdfa";

    fn oid(text: &str) -> GitOid {
        let Ok(oid) = GitOid::parse_hex(text) else {
            panic!("{text} is an object name");
        };
        oid
    }

    /// The report-status pkt-lines of `lines`, closed by a flush-pkt.
    fn report(lines: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            assert_eq!(write_pkt_line(&mut out, line), Ok(()));
        }
        write_flush(&mut out);
        out
    }

    #[test]
    fn a_push_of_several_refs_is_framed_as_git_frames_one() {
        // Tripwire: the bytes `git push --atomic` posts to move `main` and create `topic`. Catches capabilities on a
        // later update or missing from the first, the old and new names swapped, no flush before the pack, or the
        // pack framed as pkt-lines.
        let request = ReceivePackRequest {
            updates: vec![
                RefUpdate { old_oid: oid(FIRST), new_oid: oid(SECOND), ref_name: Str::from_static("refs/heads/main") },
                RefUpdate {
                    old_oid: GitOid::ZERO,
                    new_oid: oid(SECOND),
                    ref_name: Str::from_static("refs/heads/topic"),
                },
            ],
            pack: OFS_PACK.to_vec(),
            side_band_64k: true,
            atomic: true,
        };
        let Ok(bytes) = encode_receive_pack_request(&request) else {
            panic!("the request is framed");
        };
        let expected = [
            "0089db6746b4f60d5aae026e6725dc9e5fae06dd9431 19be2e873665155650daef409035f429b945cdfa refs/heads/main",
            "\0report-status side-band-64k atomic\n",
            "00670000000000000000000000000000000000000000 19be2e873665155650daef409035f429b945cdfa refs/heads/topic\n",
            "0000",
        ]
        .concat();
        assert_eq!(bytes[..expected.len()], *expected.as_bytes());
        assert_eq!(bytes[expected.len()..], OFS_PACK);

        let plain = ReceivePackRequest { side_band_64k: false, atomic: false, pack: vec![], ..request };
        let Ok(bytes) = encode_receive_pack_request(&plain) else {
            panic!("the request is framed");
        };
        assert!(bytes.starts_with(b"0074db6746b4f60d5aae026e6725dc9e5fae06dd9431 "));
        assert!(bytes.windows(15).any(|window| window == b"\0report-status\n"));
    }

    #[test]
    fn a_push_of_nothing_or_of_a_ref_name_that_breaks_its_line_is_refused() {
        // Catches an empty push sent, and a ref name with a space or newline smuggling another update into the line.
        let empty = ReceivePackRequest { updates: vec![], pack: vec![], side_band_64k: false, atomic: false };
        assert_eq!(encode_receive_pack_request(&empty), Err(WireError::EmptyUpdates));
        for name in ["", "refs/heads/a b", "refs/heads/a\n", "refs/heads/a\0b"] {
            let update = RefUpdate { old_oid: GitOid::ZERO, new_oid: oid(FIRST), ref_name: Str::copy_str(name) };
            let request = ReceivePackRequest { updates: vec![update], ..empty.clone() };
            assert_eq!(
                encode_receive_pack_request(&request),
                Err(WireError::InvalidRefName { ref_name: Str::copy_str(name) })
            );
        }
    }

    #[test]
    fn a_plain_report_names_each_ref_accepted_or_rejected() {
        // Catches a rejection's reason cut at its first space, a rejected ref counted as moved, and a failed unpack
        // read as ok.
        let bytes =
            report(&[b"unpack ok\n", b"ok refs/heads/main\n", b"ng refs/heads/topic non-fast-forward or stale\n"]);
        let Ok(status) = parse_receive_pack_response(&bytes, false) else {
            panic!("the report parses");
        };
        assert_eq!(status.unpack, UnpackStatus::Ok);
        assert_eq!(
            status.refs,
            [
                RefStatus::Accepted { ref_name: Str::from_static("refs/heads/main") },
                RefStatus::Rejected {
                    ref_name: Str::from_static("refs/heads/topic"),
                    reason: Str::from_static("non-fast-forward or stale"),
                },
            ]
        );
        assert_eq!(status.refs[1].ref_name(), "refs/heads/topic");
        assert!(!status.is_ok());

        let bytes = report(&[b"unpack index-pack abnormal exit\n", b"ng refs/heads/main unpacker error\n"]);
        let Ok(status) = parse_receive_pack_response(&bytes, false) else {
            panic!("the report parses");
        };
        assert_eq!(status.unpack, UnpackStatus::Failed(Str::from_static("index-pack abnormal exit")));
        assert!(!status.is_ok());

        assert_eq!(
            parse_receive_pack_response(&report(&[b"ok refs/heads/main\n"]), false),
            Err(WireError::MissingUnpackStatus)
        );
        assert_eq!(parse_receive_pack_response(&bytes[..bytes.len() - 4], false), Err(WireError::MissingFlush));
        assert!(matches!(
            parse_receive_pack_response(&report(&[b"unpack ok\n", b"ng refs/heads/main\n"]), false),
            Err(WireError::MalformedLine { .. })
        ));
    }

    #[test]
    fn a_side_band_report_is_read_from_band_one_beside_its_progress() {
        // Catches the report read from the side-band packets themselves rather than band 1's bytes, a report split
        // across packets not joined, and a band-3 error read as an empty report.
        let inner = report(&[b"unpack ok\n", b"ok refs/heads/main\n"]);
        let mut bytes = Vec::new();
        write_band(&mut bytes, 2, b"Resolving deltas: 100% (1/1)\n");
        let (head, tail) = inner.split_at(7);
        write_band(&mut bytes, 1, head);
        write_band(&mut bytes, 1, tail);
        write_flush(&mut bytes);
        let Ok(status) = parse_receive_pack_response(&bytes, true) else {
            panic!("the report parses");
        };
        assert!(status.is_ok());
        assert_eq!(status.refs, [RefStatus::Accepted { ref_name: Str::from_static("refs/heads/main") }]);
        assert_eq!(status.progress, [Str::from_static("Resolving deltas: 100% (1/1)\n")]);

        let mut failed = Vec::new();
        write_band(&mut failed, 3, b"pre-receive hook declined\n");
        write_flush(&mut failed);
        assert_eq!(
            parse_receive_pack_response(&failed, true),
            Err(WireError::RemoteError(Str::from_static("pre-receive hook declined")))
        );
    }
}
