//! What is not a model's answer: a turn the provider refuses to send, a request the host did not answer with a
//! response, and a response of an error status, each classed as the session takes it (ADR-0069, §3, §9).
//!
//! A passing refusal (a rate limit, an overload, a server's error, a server not reached) is
//! [`LlmTurnResult::RateLimited`], with how long the server asked to be left; a prompt longer than the model's context
//! window is [`LlmTurnResult::ContextLengthExceeded`]; a lasting refusal is [`LlmTurnResult::Rejected`]. A
//! [`FaultError`] is kept for what is the program's or the host's fault: a request the host would not write, or an
//! answer the API never gives.

use super::wire::budget_for;
use crate::{LlmTurnResult, MediaType};
use aethereal_data::{JsonValue, Str, read_json, text};
use aethereal_mobius_effects::https::{HttpsAuthError, HttpsError, HttpsHeader};
use aethereal_mobius_program::FaultError;
use core::{fmt, str};

/// The status a turn the provider refuses to send is rejected with, as the API rejects a request it cannot read.
pub const UNSENDABLE_STATUS: u16 = 400;

/// The most bytes of a server's own words a result's detail keeps, so an error page does not fill the journal.
const DETAIL_BYTES: usize = 1024;

/// Why a turn is not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsendable {
    /// A media attachment is of a type the Messages API does not take: audio or video.
    Media(MediaType),
    /// The provider's options are not a JSON object, set a field the turn itself sets, or set a header to what is not
    /// text.
    Options(Str),
    /// An attachment's bytes were not fetched: the program's own fault, as every attachment is fetched before the
    /// request is written.
    Unfetched,
}

impl Unsendable {
    /// What the turn comes to: a lasting rejection of the caller's input, which the API would reject the same way, or
    /// the program's fault.
    ///
    /// # Errors
    ///
    /// [`Unsendable::Unfetched`], which no input causes.
    pub fn into_result(self) -> Result<LlmTurnResult, FaultError> {
        let detail = text!("{self}");
        if self == Self::Unfetched {
            return Err(FaultError::new(detail.as_str()));
        }

        Ok(LlmTurnResult::Rejected { status_code: UNSENDABLE_STATUS, detail })
    }
}

impl fmt::Display for Unsendable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Media(media_type) => {
                write!(f, "the Messages API takes no attachment of type {}", media_type.mime_str())
            }
            Self::Options(detail) => write!(f, "the provider's options do not fit: {detail}"),
            Self::Unfetched => f.write_str("an attachment's bytes were not fetched"),
        }
    }
}

/// What a request the host answered with no response comes to.
///
/// A server not reached, or no response come whole, may pass. A secret the store refused is a lasting refusal, as the
/// API's own of a bad key is: `401` when it is missing or unwritable, `403` when its scope denies the server; a store
/// whose storage failed may pass. A request the host would not write is the program's fault.
///
/// # Errors
///
/// [`HttpsError::InvalidRequest`]: the program wrote a request the host would not send.
pub fn unanswered(error: &HttpsError) -> Result<LlmTurnResult, FaultError> {
    let detail = text!("{error}");
    let result = match error {
        HttpsError::InvalidRequest { .. } => return Err(FaultError::new(detail.as_str())),
        HttpsError::Unreached { .. } | HttpsError::Failed { .. } | HttpsError::Auth(HttpsAuthError::Io) => {
            LlmTurnResult::RateLimited { retry_after_millis: None, detail }
        }
        HttpsError::Auth(HttpsAuthError::ScopeDenied) => LlmTurnResult::Rejected { status_code: 403, detail },
        HttpsError::Auth(HttpsAuthError::Unavailable | HttpsAuthError::NotFound | HttpsAuthError::Invalid) => {
            LlmTurnResult::Rejected { status_code: 401, detail }
        }
    };

    Ok(result)
}

/// The error a response's body states, as the API writes one: `{"type":"error","error":{"type":..,"message":..}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// The error's type, as `rate_limit_error`, when the body says.
    pub kind: Option<Str>,
    /// What the API said, when the body says, or the body itself when it is text but not the API's error.
    pub message: Option<Str>,
}

impl ApiError {
    /// The error `body` states.
    #[must_use]
    pub fn read(body: &[u8]) -> Self {
        let Ok(text) = str::from_utf8(body) else {
            return Self { kind: None, message: None };
        };
        let stated = Self::stated(text);
        let trimmed = text.trim();

        stated.unwrap_or_else(|| Self { kind: None, message: (!trimmed.is_empty()).then(|| Str::copy_str(trimmed)) })
    }

    /// The API's error `text` writes, when it is one.
    fn stated(text: &str) -> Option<Self> {
        let tree = read_json(text, &mut budget_for(text)).ok()?;
        let JsonValue::Object(root) = tree.root() else {
            return None;
        };
        let Some(JsonValue::Object(error)) = tree.member(*root, "error") else {
            return None;
        };
        let string = |name| match tree.member(*error, name) {
            Some(JsonValue::String(text)) => Some(Str::copy_str(text)),
            _ => None,
        };

        Some(Self { kind: string("type"), message: string("message") })
    }

    /// Whether it says the prompt is longer than the model's context window: a request too large, or a message
    /// naming the prompt's length.
    #[must_use]
    pub fn is_context_overflow(&self) -> bool {
        const OVERFLOW_PHRASES: &[&str] =
            &["prompt is too long", "too many tokens", "context length", "context window", "exceed context"];
        let too_large = self.kind.as_deref() == Some("request_too_large");
        let message = self.message.clone().unwrap_or_default().to_ascii_lowercase();
        let names_length = OVERFLOW_PHRASES.iter().any(|phrase| message.contains(phrase));

        too_large || names_length
    }

    /// The detail a result keeps of a response of `status`: the status, the error's type, and what was said, cut to
    /// [`DETAIL_BYTES`] on a character's boundary.
    #[must_use]
    pub fn detail(&self, status: u16) -> Str {
        let detail = match (&self.kind, &self.message) {
            (Some(kind), Some(message)) => text!("{status} {kind}: {message}"),
            (Some(kind), None) => text!("{status} {kind}"),
            (None, Some(message)) => text!("{status}: {message}"),
            (None, None) => text!("{status}"),
        };
        let cut = (0..=DETAIL_BYTES.min(detail.len())).rev().find(|at| detail.is_char_boundary(*at)).unwrap_or(0);

        detail.slice(0..cut)
    }
}

/// How long a response's headers ask to be left before asking again, in milliseconds: `retry-after-ms`, then
/// `retry-after` in seconds, either a decimal; none when neither is a number, as `retry-after` written as a date is
/// not.
#[must_use]
pub fn retry_after_millis(headers: &[HttpsHeader]) -> Option<u64> {
    let header = |name: &str| {
        headers.iter().find(|header| header.name.eq_ignore_ascii_case(name)).map(|header| (*header.value).trim())
    };
    let millis = header("retry-after-ms").and_then(|text| scaled(text, 1));

    millis.or_else(|| header("retry-after").and_then(|text| scaled(text, 1000)))
}

/// The decimal `text` times `scale`, a power of ten, its digits past the scale's dropped and its value saturating: none
/// when it is not a decimal of digits.
fn scaled(text: &str, scale: u64) -> Option<u64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let is_decimal = |digits: &str| digits.bytes().all(|byte| byte.is_ascii_digit());
    let is_number = !whole.is_empty() && is_decimal(whole) && is_decimal(fraction);
    if !is_number {
        return None;
    }

    let whole_value =
        whole.bytes().fold(0_u64, |value, digit| value.saturating_mul(10).saturating_add(u64::from(digit - b'0')));
    let (fraction_value, _) = fraction.bytes().fold((0_u64, scale), |(value, unit), digit| {
        let unit = unit / 10;
        (value + u64::from(digit - b'0') * unit, unit)
    });

    Some(whole_value.saturating_mul(scale).saturating_add(fraction_value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header `name: value`.
    fn header(name: &'static str, value: &'static str) -> HttpsHeader {
        HttpsHeader::new(Str::from_static(name), Str::from_static(value))
    }

    #[test]
    fn retry_after_is_read_in_milliseconds_from_either_header() {
        // Catches seconds taken as milliseconds, a fraction of a second dropped or misplaced, `retry-after-ms`
        // ignored for `retry-after`, a date read as a number, and a huge value that wraps.
        assert_eq!(retry_after_millis(&[header("retry-after", "7")]), Some(7000));
        assert_eq!(retry_after_millis(&[header("retry-after", "1.5")]), Some(1500));
        assert_eq!(retry_after_millis(&[header("retry-after", "0.0255")]), Some(25));
        assert_eq!(retry_after_millis(&[header("retry-after", "2"), header("retry-after-ms", "250.9")]), Some(250));
        assert_eq!(retry_after_millis(&[header("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")]), None);
        assert_eq!(retry_after_millis(&[header("retry-after", "-1")]), None);
        assert_eq!(retry_after_millis(&[header("retry-after", ".5")]), None);
        assert_eq!(retry_after_millis(&[header("retry-after", "99999999999999999999")]), Some(u64::MAX));
        assert_eq!(retry_after_millis(&[header("retry-after-ms", "x"), header("retry-after", "3")]), Some(3000));
        assert_eq!(retry_after_millis(&[]), None);
    }

    #[test]
    fn the_api_error_is_read_from_its_json_or_the_body_as_text() {
        // Catches the error's message looked for at the root, a body that is text but not JSON lost, and a body that
        // is not text taken as some message.
        let json = br#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
        let stated = ApiError::read(json);
        assert_eq!(stated.detail(529).as_str(), "529 overloaded_error: Overloaded");
        assert_eq!(ApiError::read(b" upstream timed out\n").detail(504).as_str(), "504: upstream timed out");
        assert_eq!(ApiError::read(&[0xff, 0xfe]).detail(502).as_str(), "502");
        assert_eq!(ApiError::read(b"").detail(500).as_str(), "500");
    }

    #[test]
    fn a_detail_is_cut_on_a_character_boundary() {
        // Catches an error page kept whole in the journal, and a cut through a character, which panics.
        let long = Str::from_owned("\u{e9}".repeat(DETAIL_BYTES));
        let detail = ApiError { kind: None, message: Some(long) }.detail(500);
        assert!(detail.len() <= DETAIL_BYTES);
        assert!(detail.starts_with("500: \u{e9}"));
    }

    #[test]
    fn a_context_overflow_is_told_apart_from_other_bad_requests() {
        // Catches an overflow missed for its case, a request too large missed for its type, and any bad request taken
        // as an overflow, which would compact a session rather than end it.
        let error = |kind: &'static str, message: &'static str| ApiError {
            kind: Some(Str::from_static(kind)),
            message: Some(Str::from_static(message)),
        };
        assert!(
            error("invalid_request_error", "Prompt is too long: 210000 tokens > 200000 maximum").is_context_overflow()
        );
        assert!(error("invalid_request_error", "input exceeds the Context Window").is_context_overflow());
        assert!(error("request_too_large", "Request exceeds the maximum size").is_context_overflow());
        assert!(!error("invalid_request_error", "max_tokens: field required").is_context_overflow());
        assert!(!ApiError { kind: None, message: None }.is_context_overflow());
    }

    #[test]
    fn an_unanswered_request_is_classed_by_what_failed() {
        // Catches a server not reached taken as a lasting refusal, which would end a session a retry would carry on;
        // a secret the store refused taken as passing, which would retry forever; and a request the program wrote
        // badly answered as anything but its fault.
        let unreached = unanswered(&HttpsError::Unreached { detail: text!("refused") });
        assert!(matches!(unreached, Ok(LlmTurnResult::RateLimited { retry_after_millis: None, .. })));
        let failed = unanswered(&HttpsError::Failed { detail: text!("hung up") });
        assert!(matches!(failed, Ok(LlmTurnResult::RateLimited { .. })));
        let io = unanswered(&HttpsError::Auth(HttpsAuthError::Io));
        assert!(matches!(io, Ok(LlmTurnResult::RateLimited { .. })));
        let denied = unanswered(&HttpsError::Auth(HttpsAuthError::ScopeDenied));
        assert!(matches!(denied, Ok(LlmTurnResult::Rejected { status_code: 403, .. })));
        for error in [HttpsAuthError::Unavailable, HttpsAuthError::NotFound, HttpsAuthError::Invalid] {
            let refused = unanswered(&HttpsError::Auth(error));
            assert!(matches!(refused, Ok(LlmTurnResult::Rejected { status_code: 401, .. })), "{error:?}");
        }
        assert!(unanswered(&HttpsError::InvalidRequest { detail: text!("bad host") }).is_err());
    }

    #[test]
    fn an_unsendable_turn_is_rejected_unless_the_program_failed() {
        // Catches audio sent on to the API, or a caller's bad options faulting the provider's run as its own bug, and
        // the program's own miss passed off as the caller's.
        let rejected = Unsendable::Media(MediaType::AudioWav).into_result();
        let Ok(LlmTurnResult::Rejected { status_code: 400, detail }) = rejected else {
            panic!("audio is rejected, not {rejected:?}");
        };
        assert!(detail.contains("audio/wav"), "{detail}");
        assert!(Unsendable::Unfetched.into_result().is_err());
    }
}
