//! Incremental Streamable HTTP response-body framing for remote ACP endpoints (`text/event-stream` SSE,
//! `application/x-ndjson`, `application/json`, and `202 Accepted` empty bodies).
//!
//! Pure sans-I/O decoder feeding complete JSON-RPC 2.0 frames straight into [`crate::AcpMachine`].

use crate::{FrameError, NdjsonFramer};
use aethereal_data::Str;
use aethereal_http::Header;
use core::{mem, str};

/// Framing strategy selected from an HTTP response's status and `Content-Type` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseFraming {
    /// Empty acknowledgment body (`202 Accepted` / `204 No Content`).
    Empty,
    /// Single JSON-RPC 2.0 object (`application/json`).
    Json,
    /// Server-Sent Events stream (`text/event-stream`), carrying `data: <json-rpc>` events separated by blank lines.
    Sse,
    /// Newline-delimited JSON-RPC 2.0 stream (`application/x-ndjson` or `application/ndjson`).
    Ndjson,
}

impl ResponseFraming {
    /// Picks the response framing from HTTP `status` and response `headers`.
    #[must_use]
    pub fn from_response(status: u16, headers: &[Header]) -> Self {
        if status == 202 || status == 204 {
            return Self::Empty;
        }
        let content_type = headers
            .iter()
            .find(|header| header.name.as_str().eq_ignore_ascii_case("content-type"))
            .map(|header| header.value.as_str().to_ascii_lowercase());
        match content_type.as_deref() {
            Some(ct) if ct.contains("text/event-stream") => Self::Sse,
            Some(ct) if ct.contains("ndjson") => Self::Ndjson,
            Some(ct) if ct.contains("application/json") => Self::Json,
            _ => Self::Ndjson,
        }
    }
}

/// Incremental decoder turning chunked Streamable HTTP response bytes into JSON-RPC 2.0 text frames.
#[derive(Debug)]
pub struct RemoteStreamFramer {
    mode: ResponseFraming,
    max_frame_bytes: usize,
    ndjson: NdjsonFramer,
    buffer: Vec<u8>,
    sse_data_lines: Vec<String>,
    dropped_oversize: bool,
}

impl RemoteStreamFramer {
    /// Creates a framer for `mode` with a hard per-frame byte cap `max_frame_bytes`.
    #[must_use]
    pub fn new(mode: ResponseFraming, max_frame_bytes: u32) -> Self {
        let cap = usize::try_from(max_frame_bytes).unwrap_or(usize::MAX);
        Self {
            mode,
            max_frame_bytes: cap,
            ndjson: NdjsonFramer::new(u64::from(max_frame_bytes)),
            buffer: Vec::new(),
            sse_data_lines: Vec::new(),
            dropped_oversize: false,
        }
    }

    /// Feeds the next chunk of HTTP body bytes and returns any complete JSON-RPC 2.0 frames decoded so far.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Str, FrameError>> {
        match self.mode {
            ResponseFraming::Empty => Vec::new(),
            ResponseFraming::Ndjson => self.ndjson.push(bytes),
            ResponseFraming::Json => {
                if !self.dropped_oversize {
                    if self.buffer.len().saturating_add(bytes.len()) > self.max_frame_bytes {
                        self.buffer.clear();
                        self.dropped_oversize = true;
                        return vec![Err(FrameError::TooLong { max_line_bytes: self.max_frame_bytes as u64 })];
                    }
                    self.buffer.extend_from_slice(bytes);
                }
                Vec::new()
            }
            ResponseFraming::Sse => self.push_sse(bytes),
        }
    }

    /// Flushes any trailing buffered frame when the HTTP response body completes.
    pub fn finish(&mut self) -> Vec<Result<Str, FrameError>> {
        match self.mode {
            ResponseFraming::Empty => Vec::new(),
            ResponseFraming::Ndjson => self.ndjson.finish().into_iter().collect(),
            ResponseFraming::Json => {
                if self.dropped_oversize {
                    self.dropped_oversize = false;
                    return Vec::new();
                }
                let raw = mem::take(&mut self.buffer);
                if raw.iter().all(u8::is_ascii_whitespace) {
                    return Vec::new();
                }
                String::from_utf8(raw).map_or_else(
                    |_| vec![Err(FrameError::InvalidUtf8)],
                    |text| {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            Vec::new()
                        } else {
                            vec![Ok(Str::copy_str(trimmed))]
                        }
                    },
                )
            }
            ResponseFraming::Sse => {
                let mut out = Vec::new();
                if !self.buffer.is_empty() {
                    let trailing = mem::take(&mut self.buffer);
                    self.process_sse_line(&trailing, &mut out);
                }
                self.flush_sse_event(&mut out);
                out
            }
        }
    }

    fn push_sse(&mut self, bytes: &[u8]) -> Vec<Result<Str, FrameError>> {
        let mut out = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                if self.dropped_oversize {
                    self.dropped_oversize = false;
                    self.buffer.clear();
                    continue;
                }
                let line = mem::take(&mut self.buffer);
                self.process_sse_line(&line, &mut out);
            } else if !self.dropped_oversize {
                if self.buffer.len() >= self.max_frame_bytes {
                    self.buffer.clear();
                    self.dropped_oversize = true;
                    out.push(Err(FrameError::TooLong { max_line_bytes: self.max_frame_bytes as u64 }));
                } else {
                    self.buffer.push(byte);
                }
            }
        }
        out
    }

    fn process_sse_line(&mut self, raw_line: &[u8], out: &mut Vec<Result<Str, FrameError>>) {
        let line_bytes = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line_bytes.is_empty() {
            self.flush_sse_event(out);
            return;
        }
        let Ok(line) = str::from_utf8(line_bytes) else {
            out.push(Err(FrameError::InvalidUtf8));
            return;
        };
        if line.starts_with(':') {
            return;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            self.sse_data_lines.push(value.to_owned());
        }
    }

    fn flush_sse_event(&mut self, out: &mut Vec<Result<Str, FrameError>>) {
        if self.sse_data_lines.is_empty() {
            return;
        }
        let joined = self.sse_data_lines.join("\n");
        self.sse_data_lines.clear();
        let trimmed = joined.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }
        if trimmed.len() > self.max_frame_bytes {
            out.push(Err(FrameError::TooLong { max_line_bytes: self.max_frame_bytes as u64 }));
            return;
        }
        out.push(Ok(Str::copy_str(trimmed)));
    }
}
