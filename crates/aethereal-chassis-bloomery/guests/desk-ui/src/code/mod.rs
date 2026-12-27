//! Oversized fenced code & JSON block detection, stats formatting, and windowed line-splitting for Desk Chat.
//!
//! Any fenced code block exceeding [`OVERSIZED_CODE_MAX_LINES`] lines or [`OVERSIZED_CODE_MAX_BYTES`] bytes collapses
//! by default into a compact header bar with language pill, line/byte readout, Expand/Collapse toggle, and Copy action,
//! and expands inside a [`CODE_BLOCK_MAX_HEIGHT_PIXELS`] capped scrollable viewport so giant JSON dumps never stall
//! chat scrolling or hover layout.

use aethereal_data::{Str, text};
use aethereal_ui::markdown::{Blocks, Body};

#[cfg(test)]
mod tests;

/// Line-count threshold above which a chat code block auto-collapses.
pub const OVERSIZED_CODE_MAX_LINES: usize = 20;

/// Byte-length threshold above which a chat code block auto-collapses (catches minified single-line JSON dumps).
pub const OVERSIZED_CODE_MAX_BYTES: usize = 2_048;

/// Maximum logical height of an expanded oversized code block's scrollable viewport, in pixels.
pub const CODE_BLOCK_MAX_HEIGHT_PIXELS: f32 = 220.0;

/// Soft byte budget per visual display line when splitting single-line minified blobs for windowed `Scroll`.
const MAX_DISPLAY_LINE_BYTES: usize = 180;

/// Bit mask reserving the lower 20 bits of a packed `u64` action key for `block_index`.
const BLOCK_INDEX_MASK: u64 = 0x000f_ffff;

/// One display line inside an expanded capped code block's windowed `Scroll`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLineItem {
    pub index: u32,
    pub text: Str,
}

/// Counts logical lines in `code` (an empty string has 0 lines; non-empty text without `\n` has 1 line).
#[must_use]
pub fn code_line_count(code: &str) -> usize {
    if code.is_empty() {
        return 0;
    }

    code.bytes().filter(|&byte| byte == b'\n').count() + 1
}

/// Returns whether `code` exceeds the inline chat threshold (`> 20` lines or `> 2,048` bytes).
#[must_use]
pub fn is_oversized_code(code: &str) -> bool {
    code.len() > OVERSIZED_CODE_MAX_BYTES || code_line_count(code) > OVERSIZED_CODE_MAX_LINES
}

/// Returns whether any top-level block in `blocks` is an oversized fenced code block.
#[must_use]
pub fn has_oversized_code(blocks: &Blocks) -> bool {
    blocks.iter().any(|block| match &*block.body {
        Body::Code { code, .. } => is_oversized_code(code.as_str()),
        _ => false,
    })
}

/// Formats an uppercase language pill (`"json"` → `"JSON"`, `"rust"` → `"RUST"`, empty → `"CODE"`).
#[must_use]
pub fn language_pill_label(language: &str) -> Str {
    let trimmed = language.trim();
    if trimmed.is_empty() {
        return Str::from_static("CODE");
    }
    let short = match trimmed.char_indices().nth(12) {
        Some((cut, _)) => &trimmed[..cut],
        None => trimmed,
    };

    Str::from_owned(short.to_ascii_uppercase())
}

/// Formats a compact line and byte readout (`"412 lines · 18.4 KB"`, `"1 line · 2.5 KB"`, `"25 lines · 840 B"`).
#[must_use]
pub fn format_code_stats(lines: usize, bytes: usize) -> Str {
    let line_word = if lines == 1 {
        "line"
    } else {
        "lines"
    };
    let size = format_byte_size(bytes);

    text!("{lines} {line_word} · {size}")
}

/// Formats `bytes` cleanly in `B`, `KB`, or `MB` with one decimal place above 1 KB.
#[must_use]
pub fn format_byte_size(bytes: usize) -> Str {
    if bytes < 1_024 {
        return text!("{bytes} B");
    }
    if bytes < 1_024 * 1_024 {
        let tenths = (bytes * 10 + 512) / 1_024;
        return text!("{}.{} KB", tenths / 10, tenths % 10);
    }
    let tenths = (bytes * 10 + 512 * 1_024) / (1_024 * 1_024);

    text!("{}.{} MB", tenths / 10, tenths % 10)
}

/// Packs `(message_id, block_index)` into a single `u64` key for declarative button click events.
#[must_use]
pub const fn pack_code_block_key(message_id: u64, block_index: u32) -> u64 {
    (message_id << 20) | ((block_index as u64) & BLOCK_INDEX_MASK)
}

/// Unpacks a [`pack_code_block_key`] value back into `(message_id, block_index)`.
#[must_use]
pub fn unpack_code_block_key(key: u64) -> (u64, u32) {
    let message_id = key >> 20;
    let block_index = u32::try_from(key & BLOCK_INDEX_MASK).unwrap_or(0);

    (message_id, block_index)
}

/// Splits `code` into zero-copy `Str` display rows suitable for windowed `Scroll` rendering.
///
/// Individual lines longer than `180` bytes (such as single-line 20 KB minified JSON) are chunked at
/// safe UTF-8 boundaries so the windowed viewport only shapes the visible slice.
#[must_use]
pub fn code_display_lines(code: &Str) -> Vec<CodeLineItem> {
    let raw = code.as_str();
    let mut items = Vec::new();
    let mut start = 0;

    for (pos, byte) in raw.bytes().enumerate() {
        if byte == b'\n' {
            let line_end = if pos > start && raw.as_bytes()[pos - 1] == b'\r' {
                pos - 1
            } else {
                pos
            };
            push_chunked_line(code, start, line_end, &mut items);
            start = pos + 1;
        }
    }
    if start <= raw.len() {
        let line_end = if raw.len() > start && raw.as_bytes()[raw.len() - 1] == b'\r' {
            raw.len() - 1
        } else {
            raw.len()
        };
        push_chunked_line(code, start, line_end, &mut items);
    }

    items
}

fn push_chunked_line(code: &Str, mut start: usize, end: usize, out: &mut Vec<CodeLineItem>) {
    let raw = code.as_str();
    if start == end {
        let index = u32::try_from(out.len()).unwrap_or(u32::MAX);
        out.push(CodeLineItem { index, text: Str::from_static(" ") });
        return;
    }

    while start < end {
        let remaining = end - start;
        let cut = if remaining <= MAX_DISPLAY_LINE_BYTES {
            end
        } else {
            choose_wrap_cut(raw, start, end)
        };
        let index = u32::try_from(out.len()).unwrap_or(u32::MAX);
        out.push(CodeLineItem { index, text: code.slice(start..cut) });
        start = cut;
    }
}

fn choose_wrap_cut(raw: &str, start: usize, end: usize) -> usize {
    let mut limit = (start + MAX_DISPLAY_LINE_BYTES).min(end);
    while limit > start && !raw.is_char_boundary(limit) {
        limit -= 1;
    }
    if limit == start {
        let mut next = start + 1;
        while next < end && !raw.is_char_boundary(next) {
            next += 1;
        }
        return next;
    }

    let min_break = start + (MAX_DISPLAY_LINE_BYTES / 2);
    let slice = &raw[start..limit];
    for (offset, byte) in slice.bytes().enumerate().rev() {
        let abs = start + offset + 1;
        if abs < min_break {
            break;
        }
        if matches!(byte, b',' | b':' | b' ' | b';' | b'}' | b']') && raw.is_char_boundary(abs) {
            return abs;
        }
    }

    limit
}
