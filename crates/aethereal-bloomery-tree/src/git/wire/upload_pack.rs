//! `git-upload-pack`: the request a fetch `POST`s, naming what it wants and has, and the response carrying the pack
//! (ADR-0068).
//!
//! ```text
//! want <oid> <capabilities>\n
//! want <oid>\n
//! deepen <depth>\n
//! 0000
//! have <oid>\n
//! done\n
//! ```
//!
//! The response opens with the shallow boundary when the request deepens, then `NAK` or `ACK <oid>`, then the pack:
//! raw, or multiplexed over `side-band-64k` when the request asked for it.

use super::WireError;
use super::pkt_line::{PktLine, read_pkt_line, text_line, write_flush, write_pkt_line};
use super::refs::utf8;
use super::side_band::{demux, lossy};
use crate::git::GitOid;
use aethereal_data::Str;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The bytes a pack opens with, which no pkt-line length does.
const PACK_MAGIC: &[u8] = b"PACK";

/// What a fetch asks `git-upload-pack` for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadPackRequest {
    /// The objects the pack is to hold, with all they reach; at least one.
    pub wants: Vec<GitOid>,
    /// The commits the client already holds, which the pack may leave out with all they reach.
    pub haves: Vec<GitOid>,
    /// How many commits of history to fetch from each want, when the fetch is shallow; at least 1.
    pub deepen: Option<u32>,
    /// What the response is to use.
    pub capabilities: UploadCapabilities,
}

/// The capabilities an upload-pack request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadCapabilities {
    /// Multiplex the response over `side-band-64k`.
    pub side_band_64k: bool,
    /// Send deltas against an earlier entry as `OFS_DELTA`.
    pub ofs_delta: bool,
    /// Send no progress.
    pub no_progress: bool,
}

/// All three: a multiplexed response, the smaller `OFS_DELTA`, and no progress.
impl Default for UploadCapabilities {
    fn default() -> Self {
        Self { side_band_64k: true, ofs_delta: true, no_progress: true }
    }
}

impl UploadCapabilities {
    /// The names of the enabled capabilities, in the order they are sent.
    fn names(self) -> impl Iterator<Item = &'static str> {
        [(self.side_band_64k, "side-band-64k"), (self.ofs_delta, "ofs-delta"), (self.no_progress, "no-progress")]
            .into_iter()
            .filter_map(|(enabled, name)| enabled.then_some(name))
    }
}

/// The body of the `POST` of `request` to `git-upload-pack`; refuses a request that wants nothing or deepens by 0.
pub fn encode_upload_pack_request(request: &UploadPackRequest) -> Result<Vec<u8>, WireError> {
    let Some((first, rest)) = request.wants.split_first() else {
        return Err(WireError::EmptyWants);
    };
    if request.deepen == Some(0) {
        return Err(WireError::ZeroDepth);
    }

    let mut capabilities = String::new();
    for name in request.capabilities.names() {
        capabilities.push(' ');
        capabilities.push_str(name);
    }

    let mut out = Vec::new();
    write_pkt_line(&mut out, format!("want {first}{capabilities}\n").as_bytes())?;
    for want in rest {
        write_pkt_line(&mut out, format!("want {want}\n").as_bytes())?;
    }
    if let Some(depth) = request.deepen {
        write_pkt_line(&mut out, format!("deepen {depth}\n").as_bytes())?;
    }
    write_flush(&mut out);
    for have in &request.haves {
        write_pkt_line(&mut out, format!("have {have}\n").as_bytes())?;
    }
    write_pkt_line(&mut out, b"done\n")?;
    Ok(out)
}

/// What `git-upload-pack` answered a request with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UploadPackResponse {
    /// The commits the client is now to hold without their parents.
    pub shallow: Vec<GitOid>,
    /// The commits the client is now to hold with their parents again.
    pub unshallow: Vec<GitOid>,
    /// The haves the remote acknowledged as common, in order; empty when it sent `NAK`.
    pub acks: Vec<GitOid>,
    /// The pack.
    pub pack: Vec<u8>,
    /// Each progress message of band 2.
    pub progress: Vec<Str>,
}

/// The response that `bytes`, the body of `git-upload-pack`'s answer, holds; `side_band` is whether the request asked
/// for `side-band-64k`.
pub fn parse_upload_pack_response(bytes: &[u8], side_band: bool) -> Result<UploadPackResponse, WireError> {
    let mut response = UploadPackResponse::default();
    let mut rest = bytes;

    // The shallow boundary, closed by a flush-pkt when the request deepens.
    while !rest.is_empty() && !rest.starts_with(PACK_MAGIC) {
        let (line, after) = read_pkt_line(rest)?;
        match line {
            PktLine::Data(data) => {
                let text = utf8(text_line(data))?;
                if let Some(oid) = text.strip_prefix("shallow ") {
                    response.shallow.push(GitOid::parse_hex(oid)?);
                } else if let Some(oid) = text.strip_prefix("unshallow ") {
                    response.unshallow.push(GitOid::parse_hex(oid)?);
                } else {
                    break;
                }
                rest = after;
            }
            PktLine::Flush => {
                rest = after;
                break;
            }
            PktLine::Delim | PktLine::ResponseEnd => return Err(WireError::UnexpectedPacket),
        }
    }

    // `NAK` or `ACK`s, up to the pack: raw bytes opening with `PACK`, or the first side-band packet.
    let mut acknowledged = false;
    while !rest.is_empty() && !rest.starts_with(PACK_MAGIC) {
        let (line, after) = read_pkt_line(rest)?;
        let PktLine::Data(data) = line else {
            break;
        };
        let text = text_line(data);
        if text == b"NAK" {
            acknowledged = true;
        } else if let Some(ack) = text.strip_prefix(b"ACK ") {
            let ack = utf8(ack)?;
            let oid = ack.split_once(' ').map_or(ack, |(oid, _status)| oid);
            response.acks.push(GitOid::parse_hex(oid)?);
            acknowledged = true;
        } else if let Some(message) = text.strip_prefix(b"ERR ") {
            return Err(WireError::RemoteError(lossy(message)));
        } else {
            break;
        }
        rest = after;
    }
    if !acknowledged {
        return Err(WireError::MissingAcknowledgment);
    }

    if side_band {
        let demuxed = demux(rest)?;
        response.pack = demuxed.data;
        response.progress = demuxed.progress;
    } else {
        response.pack = rest.to_vec();
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::pack::fixture::OFS_PACK;
    use crate::git::pack::{PackLimits, decode_pack, import_pack_history};
    use crate::git::wire::side_band::tests::write_band;
    use crate::{CommitRead, MemoryStore, TreeRead};
    use alloc::collections::BTreeMap;
    use alloc::vec;

    const FIRST: &str = "db6746b4f60d5aae026e6725dc9e5fae06dd9431";
    const SECOND: &str = "19be2e873665155650daef409035f429b945cdfa";

    fn oid(text: &str) -> GitOid {
        let Ok(oid) = GitOid::parse_hex(text) else {
            panic!("{text} is an object name");
        };
        oid
    }

    fn line(out: &mut Vec<u8>, data: &[u8]) {
        assert_eq!(write_pkt_line(out, data), Ok(()));
    }

    #[test]
    fn a_shallow_request_is_framed_as_git_frames_one() {
        // Tripwire: the bytes `git fetch --depth 1` posts for two wants and one have. Catches capabilities on a later
        // want or missing from the first, `deepen` after the flush, a missing flush before the haves, or no `done`.
        let request = UploadPackRequest {
            wants: vec![oid(SECOND), oid(FIRST)],
            haves: vec![oid(FIRST)],
            deepen: Some(1),
            capabilities: UploadCapabilities::default(),
        };
        let Ok(bytes) = encode_upload_pack_request(&request) else {
            panic!("the request is framed");
        };
        let expected = [
            "0056want 19be2e873665155650daef409035f429b945cdfa side-band-64k ofs-delta no-progress\n",
            "0032want db6746b4f60d5aae026e6725dc9e5fae06dd9431\n",
            "000ddeepen 1\n",
            "0000",
            "0032have db6746b4f60d5aae026e6725dc9e5fae06dd9431\n",
            "0009done\n",
        ]
        .concat();
        assert_eq!(bytes, expected.as_bytes());

        let bare = UploadPackRequest {
            wants: vec![oid(SECOND)],
            haves: vec![],
            deepen: None,
            capabilities: UploadCapabilities { side_band_64k: false, ofs_delta: false, no_progress: false },
        };
        let Ok(bytes) = encode_upload_pack_request(&bare) else {
            panic!("the request is framed");
        };
        assert_eq!(bytes, b"0032want 19be2e873665155650daef409035f429b945cdfa\n00000009done\n");
    }

    #[test]
    fn a_request_that_wants_nothing_or_deepens_by_zero_is_refused() {
        // Catches a request Git would answer with nothing, or read as not shallow at all, sent anyway.
        let request = UploadPackRequest {
            wants: vec![],
            haves: vec![],
            deepen: None,
            capabilities: UploadCapabilities::default(),
        };
        assert_eq!(encode_upload_pack_request(&request), Err(WireError::EmptyWants));
        let request = UploadPackRequest { wants: vec![oid(FIRST)], deepen: Some(0), ..request };
        assert_eq!(encode_upload_pack_request(&request), Err(WireError::ZeroDepth));
    }

    #[test]
    fn a_shallow_side_band_response_carries_a_pack_that_imports_into_a_store() {
        // Catches the shallow boundary or `NAK` taken for pack data, side-band packets joined out of order or with
        // their band byte, and progress mixed into the pack, any of which leaves a pack that does not decode.
        let mut bytes = Vec::new();
        line(&mut bytes, format!("shallow {SECOND}\n").as_bytes());
        write_flush(&mut bytes);
        line(&mut bytes, b"NAK\n");
        write_band(&mut bytes, 2, b"Enumerating objects: 11, done.\n");
        for chunk in OFS_PACK.chunks(100) {
            write_band(&mut bytes, 1, chunk);
        }
        write_flush(&mut bytes);

        let Ok(response) = parse_upload_pack_response(&bytes, true) else {
            panic!("the response parses");
        };
        assert_eq!(response.shallow, [oid(SECOND)]);
        assert_eq!(response.unshallow, []);
        assert_eq!(response.acks, []);
        assert_eq!(response.progress, [Str::from_static("Enumerating objects: 11, done.\n")]);
        assert_eq!(response.pack, OFS_PACK);

        let Ok(pack) = decode_pack(&response.pack, &PackLimits::default()) else {
            panic!("the pack decodes");
        };
        let mut store = MemoryStore::new();
        let Ok(history) = import_pack_history(&pack, oid(SECOND), &BTreeMap::new(), &mut store) else {
            panic!("the commit imports");
        };
        let Ok(commit) = store.read_commit(history.tip) else {
            panic!("the commit is held");
        };
        assert!(store.read_tree(commit.tree).is_ok());
    }

    #[test]
    fn a_raw_response_after_an_ack_is_the_pack() {
        // Catches an `ACK`'s status read into its object name, and a response without side-band demultiplexed.
        let mut bytes = Vec::new();
        line(&mut bytes, format!("ACK {FIRST}\n").as_bytes());
        bytes.extend_from_slice(&OFS_PACK);
        let Ok(response) = parse_upload_pack_response(&bytes, false) else {
            panic!("the response parses");
        };
        assert_eq!(response.acks, [oid(FIRST)]);
        assert_eq!(response.pack, OFS_PACK);

        let mut continued = Vec::new();
        line(&mut continued, format!("ACK {FIRST} continue\n").as_bytes());
        line(&mut continued, b"NAK\n");
        write_flush(&mut continued);
        let Ok(response) = parse_upload_pack_response(&continued, true) else {
            panic!("the response parses");
        };
        assert_eq!(response.acks, [oid(FIRST)]);
        assert_eq!(response.pack, []);
    }

    #[test]
    fn an_error_from_the_remote_or_no_acknowledgment_fails() {
        // Catches a band-3 error or an `ERR` line read as an empty pack, and a response with no `NAK` read as one.
        let mut bytes = Vec::new();
        line(&mut bytes, b"NAK\n");
        write_band(&mut bytes, 3, b"upload-pack: not our ref\n");
        write_flush(&mut bytes);
        assert_eq!(
            parse_upload_pack_response(&bytes, true),
            Err(WireError::RemoteError(Str::from_static("upload-pack: not our ref")))
        );

        let mut refused = Vec::new();
        line(&mut refused, b"ERR access denied");
        assert_eq!(
            parse_upload_pack_response(&refused, true),
            Err(WireError::RemoteError(Str::from_static("access denied")))
        );
        assert_eq!(parse_upload_pack_response(&OFS_PACK, false), Err(WireError::MissingAcknowledgment));
    }
}
