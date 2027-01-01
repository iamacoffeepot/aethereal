//! Little-endian binary wire codec shared between the `wasm32` guest test harness and the host test runner.
//!
//! Kept zero-dependency (`std`/`core`/`alloc` only) so this crate can be compiled as `--crate-name test` and linked
//! into every workspace crate, including `aethereal-data` itself, without introducing dependency cycles.

use crate::TestType;
use std::error::Error;
use std::fmt;

/// Magic tag byte for [`ShouldPanicSpec::No`].
const SHOULD_PANIC_NO: u8 = 0;

/// Magic tag byte for [`ShouldPanicSpec::Yes`].
const SHOULD_PANIC_YES: u8 = 1;

/// Magic tag byte for [`ShouldPanicSpec::YesWithMessage`].
const SHOULD_PANIC_EXPECTED: u8 = 2;

/// Tag byte for [`IgnoreSpec::Run`].
const IGNORE_RUN: u8 = 0;

/// Tag byte for [`IgnoreSpec::Ignored`].
const IGNORE_IGNORED: u8 = 1;

/// Tag byte for [`IgnoreSpec::IgnoredWithMessage`].
const IGNORE_WITH_MESSAGE: u8 = 2;

/// Tag byte for [`TestType::UnitTest`].
const TEST_TYPE_UNIT: u8 = 0;

/// Tag byte for [`TestType::IntegrationTest`].
const TEST_TYPE_INTEGRATION: u8 = 1;

/// Tag byte for [`TestType::DocTest`].
const TEST_TYPE_DOC: u8 = 2;

/// Tag byte for [`TestType::Unknown`].
const TEST_TYPE_UNKNOWN: u8 = 3;

/// Tag byte for [`TestRunResult::Passed`].
const RESULT_PASSED: u8 = 0;

/// Tag byte for [`TestRunResult::ReturnedErr`].
const RESULT_RETURNED_ERR: u8 = 1;

/// Tag byte for [`TestRunResult::OutOfBounds`].
const RESULT_OUT_OF_BOUNDS: u8 = 2;

/// Packs a 32-bit guest linear-memory pointer and byte length into a single `u64` return value.
///
/// Layout: low 32 bits hold `ptr`, high 32 bits hold `len` (`(ptr as u64) | ((len as u64) << 32)`).
#[must_use]
pub const fn pack_ptr_len(ptr: u32, len: u32) -> u64 {
    (ptr as u64) | ((len as u64) << 32)
}

/// Unpacks a `u64` return value produced by [`pack_ptr_len`] into `(ptr, len)`.
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "explicitly splits low and high 32-bit halves of packed u64")]
pub const fn unpack_ptr_len(packed: u64) -> (u32, u32) {
    (packed as u32, (packed >> 32) as u32)
}

/// Owned wire representation of a test's `#[should_panic]` expectation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShouldPanicSpec {
    /// The test must not panic.
    No,
    /// The test must panic with any message.
    Yes,
    /// The test must panic with a message containing this substring.
    YesWithMessage(String),
}

/// Owned wire representation of a test's `#[ignore]` status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IgnoreSpec {
    /// The test runs normally.
    Run,
    /// The test is ignored without an explicit reason.
    Ignored,
    /// The test is ignored with this reason.
    IgnoredWithMessage(String),
}

/// Metadata describing one test registered by `rustc --test`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestDescriptor {
    /// Full module-qualified test name.
    pub name: String,
    /// Source file path recorded by `rustc`.
    pub source_file: String,
    /// 1-based starting line number.
    pub start_line: u32,
    /// 1-based starting column number.
    pub start_col: u32,
    /// 1-based ending line number.
    pub end_line: u32,
    /// 1-based ending column number.
    pub end_col: u32,
    /// Whether the test is ignored and why.
    pub ignore: IgnoreSpec,
    /// Whether the test is expected to panic.
    pub should_panic: ShouldPanicSpec,
    /// Category of the test (`UnitTest`, `IntegrationTest`, `DocTest`, or `Unknown`).
    pub test_type: TestType,
    /// Whether the entry is a benchmark function rather than a plain test function.
    pub is_bench: bool,
}

/// Complete list of tests exported by a compiled WASM test module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestManifest {
    /// Tests in registration order (index matches the argument to `aethereal_test_run`).
    pub tests: Vec<TestDescriptor>,
}

/// Outcome returned by `aethereal_test_run` when the test function returns without trapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestRunResult {
    /// The test returned `Ok(())`.
    Passed,
    /// The test returned `Err(message)` (for example from a `Result`-returning test or an unsupported bench).
    ReturnedErr(String),
    /// The requested test index was outside `0..manifest.tests.len()`.
    OutOfBounds,
}

/// Failure decoding a wire message produced by the test harness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireError {
    /// The buffer ended before the expected value was complete.
    Truncated,
    /// An enum discriminant tag byte was not recognized.
    InvalidTag(u8),
    /// A length-prefixed string was not valid UTF-8.
    InvalidUtf8,
    /// Extra bytes remained past the end of the encoded message.
    TrailingBytes(usize),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "wire message is truncated"),
            Self::InvalidTag(tag) => write!(f, "wire message contains invalid tag byte {tag}"),
            Self::InvalidUtf8 => write!(f, "wire message contains invalid UTF-8"),
            Self::TrailingBytes(count) => write!(f, "wire message has {count} trailing bytes"),
        }
    }
}

impl Error for WireError {}

impl TestManifest {
    /// Encodes the manifest into little-endian wire bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        push_u32(&mut out, u32::try_from(self.tests.len()).unwrap_or(u32::MAX));
        for desc in &self.tests {
            push_str(&mut out, &desc.name);
            push_str(&mut out, &desc.source_file);
            push_u32(&mut out, desc.start_line);
            push_u32(&mut out, desc.start_col);
            push_u32(&mut out, desc.end_line);
            push_u32(&mut out, desc.end_col);
            encode_ignore(&mut out, &desc.ignore);
            encode_should_panic(&mut out, &desc.should_panic);
            out.push(encode_test_type(desc.test_type));
            out.push(u8::from(desc.is_bench));
        }

        out
    }

    /// Decodes a manifest from little-endian wire bytes produced by [`Self::encode`].
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        let mut reader = Reader::new(bytes);
        let count = reader.read_u32()? as usize;
        let mut tests = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            let name = reader.read_string()?;
            let source_file = reader.read_string()?;
            let start_line = reader.read_u32()?;
            let start_col = reader.read_u32()?;
            let end_line = reader.read_u32()?;
            let end_col = reader.read_u32()?;
            let ignore = decode_ignore(&mut reader)?;
            let should_panic = decode_should_panic(&mut reader)?;
            let test_type = decode_test_type(reader.read_u8()?)?;
            let is_bench = decode_bool(reader.read_u8()?)?;
            tests.push(TestDescriptor {
                name,
                source_file,
                start_line,
                start_col,
                end_line,
                end_col,
                ignore,
                should_panic,
                test_type,
                is_bench,
            });
        }
        reader.finish()?;

        Ok(Self { tests })
    }
}

impl TestRunResult {
    /// Encodes a test run result into little-endian wire bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::Passed => out.push(RESULT_PASSED),
            Self::ReturnedErr(message) => {
                out.push(RESULT_RETURNED_ERR);
                push_str(&mut out, message);
            }
            Self::OutOfBounds => out.push(RESULT_OUT_OF_BOUNDS),
        }

        out
    }

    /// Decodes a test run result from little-endian wire bytes produced by [`Self::encode`].
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        let mut reader = Reader::new(bytes);
        let tag = reader.read_u8()?;
        let result = match tag {
            RESULT_PASSED => Self::Passed,
            RESULT_RETURNED_ERR => Self::ReturnedErr(reader.read_string()?),
            RESULT_OUT_OF_BOUNDS => Self::OutOfBounds,
            other => return Err(WireError::InvalidTag(other)),
        };
        reader.finish()?;

        Ok(result)
    }
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_str(out: &mut Vec<u8>, text: &str) {
    push_u32(out, u32::try_from(text.len()).unwrap_or(u32::MAX));
    out.extend_from_slice(text.as_bytes());
}

fn encode_ignore(out: &mut Vec<u8>, spec: &IgnoreSpec) {
    match spec {
        IgnoreSpec::Run => out.push(IGNORE_RUN),
        IgnoreSpec::Ignored => out.push(IGNORE_IGNORED),
        IgnoreSpec::IgnoredWithMessage(reason) => {
            out.push(IGNORE_WITH_MESSAGE);
            push_str(out, reason);
        }
    }
}

fn decode_ignore(reader: &mut Reader<'_>) -> Result<IgnoreSpec, WireError> {
    match reader.read_u8()? {
        IGNORE_RUN => Ok(IgnoreSpec::Run),
        IGNORE_IGNORED => Ok(IgnoreSpec::Ignored),
        IGNORE_WITH_MESSAGE => Ok(IgnoreSpec::IgnoredWithMessage(reader.read_string()?)),
        other => Err(WireError::InvalidTag(other)),
    }
}

fn encode_should_panic(out: &mut Vec<u8>, spec: &ShouldPanicSpec) {
    match spec {
        ShouldPanicSpec::No => out.push(SHOULD_PANIC_NO),
        ShouldPanicSpec::Yes => out.push(SHOULD_PANIC_YES),
        ShouldPanicSpec::YesWithMessage(expected) => {
            out.push(SHOULD_PANIC_EXPECTED);
            push_str(out, expected);
        }
    }
}

fn decode_should_panic(reader: &mut Reader<'_>) -> Result<ShouldPanicSpec, WireError> {
    match reader.read_u8()? {
        SHOULD_PANIC_NO => Ok(ShouldPanicSpec::No),
        SHOULD_PANIC_YES => Ok(ShouldPanicSpec::Yes),
        SHOULD_PANIC_EXPECTED => Ok(ShouldPanicSpec::YesWithMessage(reader.read_string()?)),
        other => Err(WireError::InvalidTag(other)),
    }
}

const fn encode_test_type(kind: TestType) -> u8 {
    match kind {
        TestType::UnitTest => TEST_TYPE_UNIT,
        TestType::IntegrationTest => TEST_TYPE_INTEGRATION,
        TestType::DocTest => TEST_TYPE_DOC,
        TestType::Unknown => TEST_TYPE_UNKNOWN,
    }
}

fn decode_test_type(tag: u8) -> Result<TestType, WireError> {
    match tag {
        TEST_TYPE_UNIT => Ok(TestType::UnitTest),
        TEST_TYPE_INTEGRATION => Ok(TestType::IntegrationTest),
        TEST_TYPE_DOC => Ok(TestType::DocTest),
        TEST_TYPE_UNKNOWN => Ok(TestType::Unknown),
        other => Err(WireError::InvalidTag(other)),
    }
}

fn decode_bool(tag: u8) -> Result<bool, WireError> {
    match tag {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(WireError::InvalidTag(other)),
    }
}

/// Cursor over an immutable byte slice for wire decoding.
struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    fn read_u8(&mut self) -> Result<u8, WireError> {
        let Some((&byte, rest)) = self.rest.split_first() else {
            return Err(WireError::Truncated);
        };
        self.rest = rest;

        Ok(byte)
    }

    fn read_u32(&mut self) -> Result<u32, WireError> {
        let Some((chunk, rest)) = self.rest.split_first_chunk::<4>() else {
            return Err(WireError::Truncated);
        };
        self.rest = rest;

        Ok(u32::from_le_bytes(*chunk))
    }

    fn read_string(&mut self) -> Result<String, WireError> {
        let len = self.read_u32()? as usize;
        let Some((bytes, rest)) = self.rest.split_at_checked(len) else {
            return Err(WireError::Truncated);
        };
        self.rest = rest;
        let text = std::str::from_utf8(bytes).map_err(|_| WireError::InvalidUtf8)?;

        Ok(String::from(text))
    }

    const fn finish(self) -> Result<(), WireError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(WireError::TrailingBytes(self.rest.len()))
        }
    }
}
