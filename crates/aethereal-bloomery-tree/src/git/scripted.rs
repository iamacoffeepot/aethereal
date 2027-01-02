//! A Git server's side of Smart HTTP as a test plays it (ADR-0068, §5): the request it reads, and the bodies it answers
//! with. How they cross a connection is the test's.

use super::GitOid;
use super::wire::{MAX_DATA_BYTES, PktLine, Service, read_pkt_line, write_flush, write_pkt_line};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// One request the client wrote, as the server reads it.
#[derive(Debug)]
pub struct Request {
    /// Its request line: method, target, and version.
    pub line: String,
    /// Each header, its name lowercased.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// The value of the header `name`: none when it was not sent.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(header, _)| header == name).map(|(_, value)| value.as_str())
    }

    /// The request `written` holds, whole.
    ///
    /// # Panics
    ///
    /// When `written` ends inside its head, or its body is not as long as its `content-length` says: a request cut
    /// short is never read as a shorter one.
    #[must_use]
    pub fn read(written: &[u8]) -> Self {
        let Some(end) = written.windows(4).position(|window| window == b"\r\n\r\n") else {
            panic!("a whole head was written: {:?}", String::from_utf8_lossy(written));
        };
        let head = String::from_utf8_lossy(&written[..end]).into_owned();
        let mut lines = head.split("\r\n");
        let line = lines.next().map(String::from).unwrap_or_default();
        let headers: Vec<(String, String)> = lines
            .filter_map(|header| header.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), String::from(value.trim())))
            .collect();
        let request = Self { line, headers, body: written[end + 4..].to_vec() };
        let length = request.header("content-length").map_or(0, |length| length.parse().unwrap_or(usize::MAX));
        assert_eq!(request.body.len(), length, "the whole body was written");

        request
    }
}

/// A `200` of `content_type` carrying `body`, whole.
#[must_use]
pub fn response(content_type: &str, body: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n\r\n", body.len());

    [head.as_bytes(), body].concat()
}

/// The ref advertisement of `service` for `refs`, the first line carrying `capabilities`: an empty repository's
/// placeholder when there are none.
///
/// # Panics
///
/// When a line is longer than a pkt-line holds.
#[must_use]
pub fn advertisement(service: Service, refs: &[(GitOid, &str)], capabilities: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let line = |out: &mut Vec<u8>, text: &[u8]| assert_eq!(write_pkt_line(out, text), Ok(()));
    line(&mut out, format!("# service={}\n", service.as_str()).as_bytes());
    write_flush(&mut out);
    let placeholder = [(GitOid::ZERO, "capabilities^{}")];
    let advertised = if refs.is_empty() {
        &placeholder[..]
    } else {
        refs
    };
    for (index, (oid, name)) in advertised.iter().enumerate() {
        let carried = if index == 0 {
            format!("\0{capabilities}")
        } else {
            String::new()
        };
        line(&mut out, format!("{oid} {name}{carried}\n").as_bytes());
    }
    write_flush(&mut out);

    out
}

/// `payload` multiplexed on band 1 of `side-band-64k`, in packets as large as a pkt-line holds, then a flush.
///
/// # Panics
///
/// Never: each packet fits.
#[must_use]
pub fn side_band(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in payload.chunks(MAX_DATA_BYTES - 1) {
        assert_eq!(write_pkt_line(&mut out, &[&[1], chunk].concat()), Ok(()));
    }
    write_flush(&mut out);

    out
}

/// The data of each pkt-line of `bytes` up to the first flush, and the bytes after it.
///
/// # Panics
///
/// When the bytes are not pkt-lines of version 0.
#[must_use]
pub fn pkt_lines(mut bytes: &[u8]) -> (Vec<Vec<u8>>, &[u8]) {
    let mut lines = Vec::new();
    loop {
        let Ok((line, rest)) = read_pkt_line(bytes) else {
            panic!("the bytes are pkt-lines");
        };
        bytes = rest;
        match line {
            PktLine::Data(data) => lines.push(data.to_vec()),
            PktLine::Flush => return (lines, bytes),
            PktLine::Delim | PktLine::ResponseEnd => panic!("version 0 sends no {line:?}"),
        }
    }
}
