//! Git's Smart HTTP protocol, version 0 (ADR-0068): the bytes a fetch and a push send and receive, framed and parsed
//! in pure Rust, with no I/O of their own.
//!
//! Every message is a stream of [`PktLine`]s ([`write_pkt_line`], [`read_pkt_line`], [`parse_pkt_lines`]). A client
//! first reads the ref advertisement of a [`Service`] ([`parse_ref_advertisement`]). A fetch then posts an
//! [`UploadPackRequest`] ([`encode_upload_pack_request`]) and reads the pack from the [`UploadPackResponse`]
//! ([`parse_upload_pack_response`]); a push posts a [`ReceivePackRequest`] of [`RefUpdate`]s and a pack
//! ([`encode_receive_pack_request`]) and reads the [`ReportStatus`] ([`parse_receive_pack_response`]). Either response
//! may be multiplexed over `side-band-64k`, with progress beside the data and an error ending it. What cannot be
//! framed or parsed is a [`WireError`].

mod error;
mod pkt_line;
mod receive_pack;
mod refs;
mod service;
mod side_band;
mod upload_pack;

pub use error::WireError;
pub use pkt_line::{MAX_DATA_BYTES, PktLine, parse_pkt_lines, read_pkt_line, write_delim, write_flush, write_pkt_line};
pub use receive_pack::{
    ReceivePackRequest, RefStatus, RefUpdate, ReportStatus, UnpackStatus, encode_receive_pack_request,
    parse_receive_pack_response,
};
#[cfg(feature = "git-http")]
pub(crate) use refs::check_ref_name;
pub use refs::{AdvertisedRef, Capabilities, RefAdvertisement, parse_ref_advertisement};
pub use service::Service;
pub use upload_pack::{
    UploadCapabilities, UploadPackRequest, UploadPackResponse, encode_upload_pack_request, parse_upload_pack_response,
};
