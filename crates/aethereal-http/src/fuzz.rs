//! Entry points for fuzzing the HTTP/1.1 head parsers (request heads, response heads, CGI heads, and raw header lines).

use crate::cgi;
use crate::client::parse as response_head;
use crate::http1::head::{self, Ends};
use crate::stack::request_head;

/// Exercises every HTTP/1.1 head parser on `buffer` within `most_head_bytes`, checking that none panics or hangs.
pub fn parse_heads(buffer: &[u8], most_head_bytes: u32) {
    let _ = request_head::parse(buffer, most_head_bytes);
    let _ = response_head::head(buffer, most_head_bytes, false);
    let _ = response_head::head(buffer, most_head_bytes, true);
    let _ = cgi::head(buffer, most_head_bytes);

    if let Ends::Whole { text, .. } = head::ends(buffer, most_head_bytes)
        && let Ok(lines) = head::lines(&buffer[text])
    {
        let headers: Vec<_> = lines.filter_map(|line| head::header(line).ok()).collect();
        let _ = head::content_length(&headers);
        let _ = head::lists(&headers, "connection", "close");
        let _ = head::lists(&headers, "transfer-encoding", "chunked");
    }
}
