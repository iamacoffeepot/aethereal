//! Monotonic generation keys for replaceable actors (ADR-0008, ADR-0076).

use crate::path::{ActorKey, KeyName, Keyed};

/// A logical key paired with its monotonic generation number for a replaceable actor's concrete path segment
/// (ADR-0076).
///
/// Singleton replaceable actors (`K = ()`) format as decimal generations (`"0"`, `"1"`, …); keyed replaceable actors
/// (`K: TypedKey`) format as `"<key>.<generation>"` (`"overworld.0"`, `"foo.bar.7"`, …), bounded by [`KeyName`]'s
/// 64-byte limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation<K> {
    key: K,
    generation: u64,
}

impl<K> Generation<K> {
    /// Pairs `key` with `generation`.
    #[must_use]
    pub const fn new(key: K, generation: u64) -> Self {
        Self { key, generation }
    }

    /// The logical key.
    #[must_use]
    pub const fn key(&self) -> &K {
        &self.key
    }

    /// Consumes the generation wrapper and returns the logical key.
    #[must_use]
    pub fn into_key(self) -> K {
        self.key
    }

    /// The monotonic generation number.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

impl<K: ActorKey> Generation<K> {
    /// Encodes this generation key into a concrete [`KeyName`], or `None` when `"<key>.<generation>"` exceeds
    /// [`KeyName`]'s 64-byte limit.
    #[must_use]
    pub fn to_key_name(&self) -> Option<KeyName> {
        let logical = self.key.name();

        generation_key_name(logical.as_ref(), self.generation)
    }

    /// Decodes a concrete [`KeyName`] back into a [`Generation<K>`], or `None` when the name is not a canonical
    /// generation spelling for `K`.
    #[must_use]
    pub fn from_key_name(name: &KeyName) -> Option<Self> {
        let is_singleton = K::KEYED == Keyed::Singleton;
        let (logical, generation) = split_generation_key_name(name, is_singleton)?;
        let key = K::from_optional_name(logical.as_ref())?;

        Some(Self { key, generation })
    }
}

/// Formats an optional logical key and monotonic `generation` into a concrete [`KeyName`], returning `None` when the
/// combined `"<key>.<generation>"` spelling exceeds [`KeyName`]'s 64-byte limit (ADR-0076).
#[must_use]
pub fn generation_key_name(logical: Option<&KeyName>, generation: u64) -> Option<KeyName> {
    let mut digits = [0u8; 20];
    let decimal = format_u64(generation, &mut digits);
    let mut buffer = [0u8; 64];
    let len = match logical {
        None => {
            buffer[..decimal.len()].copy_from_slice(decimal);
            decimal.len()
        }
        Some(base) => {
            let prefix = base.as_str().as_bytes();
            let total = prefix.len().checked_add(1)?.checked_add(decimal.len())?;
            if total > buffer.len() {
                return None;
            }
            buffer[..prefix.len()].copy_from_slice(prefix);
            buffer[prefix.len()] = b'.';
            buffer[prefix.len() + 1..total].copy_from_slice(decimal);
            total
        }
    };
    let text = core::str::from_utf8(&buffer[..len]).ok()?;

    KeyName::parse(text)
}

/// Splits a concrete replaceable [`KeyName`] into `(logical_key, generation)` (ADR-0076).
///
/// When `is_singleton` is `true`, the entire name must be a canonical decimal `u64` (`"0"`, `"1"`, …) and the
/// returned logical key is `None`. When `is_singleton` is `false`, the name is split at the last `'.'` into a valid
/// logical [`KeyName`] and a canonical decimal `u64` generation.
#[must_use]
pub fn split_generation_key_name(concrete: &KeyName, is_singleton: bool) -> Option<(Option<KeyName>, u64)> {
    let text = concrete.as_str();
    if is_singleton {
        let generation = parse_canonical_u64(text)?;

        return Some((None, generation));
    }
    let (base_text, gen_text) = text.rsplit_once('.')?;
    let generation = parse_canonical_u64(gen_text)?;
    let logical = KeyName::parse(base_text)?;

    Some((Some(logical), generation))
}

/// Formats `value` in canonical decimal ASCII into the tail of `out` and returns the written slice.
fn format_u64(mut value: u64, out: &mut [u8; 20]) -> &[u8] {
    if value == 0 {
        out[19] = b'0';

        return &out[19..];
    }
    let mut cursor = out.len();
    while value > 0 {
        cursor -= 1;
        out[cursor] = b'0' + (value % 10) as u8;
        value /= 10;
    }

    &out[cursor..]
}

/// Parses a canonical decimal `u64` (non-empty ASCII digits, no leading zeros except `"0"`).
fn parse_canonical_u64(text: &str) -> Option<u64> {
    let has_digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let has_leading_zero = text.len() > 1 && text.starts_with('0');
    let is_canonical = has_digits && !has_leading_zero;
    if !is_canonical {
        return None;
    }

    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TypedKey;
    use alloc::string::String;

    /// A sample typed key that allows dots in its spelling, to exercise `rsplit_once('.')` and length limits.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct WorldKey(KeyName);

    impl TypedKey for WorldKey {
        fn to_name(&self) -> KeyName {
            self.0.clone()
        }

        fn from_name(name: &KeyName) -> Option<Self> {
            Some(Self(name.clone()))
        }
    }

    #[test]
    fn singleton_generation_round_trips_and_rejects_noncanonical_spellings() {
        // Catches non-canonical decimal parsing or mismatched singleton formatting.
        for generation in [0, 1, 42, u64::MAX] {
            let value = Generation::new((), generation);
            let encoded = value.to_key_name().expect("a singleton generation fits in 20 bytes");
            assert_eq!(Generation::<()>::from_key_name(&encoded), Some(value));
            assert_eq!(split_generation_key_name(&encoded, true), Some((None, generation)));
        }
        assert_eq!(Generation::new((), 0).to_key_name(), Some(KeyName::new("0")));
        assert_eq!(Generation::new((), 1).to_key_name(), Some(KeyName::new("1")));

        for bad in ["00", "01", "foo", "0.1", "foo.0", "18446744073709551616"] {
            let key = KeyName::parse(bad).expect("test input conforms to KeyName");
            assert_eq!(Generation::<()>::from_key_name(&key), None, "rejected singleton `{bad}`");
        }
    }

    #[test]
    fn keyed_generation_round_trips_including_dotted_keys() {
        // Catches splitting on the first dot instead of the last, or mangling the logical key.
        let cases = [
            ("overworld", 0, "overworld.0"),
            ("overworld", 12, "overworld.12"),
            ("foo.bar", 7, "foo.bar.7"),
            ("foo.0", 0, "foo.0.0"),
            ("a.b.c", u64::MAX, "a.b.c.18446744073709551615"),
        ];
        for (raw, generation, expected) in cases {
            let world = WorldKey(KeyName::parse(raw).expect("valid world key"));
            let value = Generation::new(world.clone(), generation);
            let encoded = value.to_key_name().expect("key + generation fits in 64 bytes");
            assert_eq!(encoded.as_str(), expected);

            let decoded = Generation::<WorldKey>::from_key_name(&encoded).expect("round-trips cleanly");
            assert_eq!(decoded.key(), &world);
            assert_eq!(decoded.generation(), generation);
            assert_eq!(decoded.into_key(), world);
        }
    }

    #[test]
    fn keyed_generation_rejects_leading_zeros_and_missing_suffix() {
        // Catches accepting non-canonical suffixes like `foo.01` or unsuffixed keys like `foo`.
        for bad in ["foo", "0", "foo.01", "foo.00", "foo.", "foo.bar", "foo.18446744073709551616"] {
            let key = KeyName::parse(bad).expect("test input conforms to KeyName");
            assert_eq!(Generation::<WorldKey>::from_key_name(&key), None, "rejected keyed `{bad}`");
        }
    }

    #[test]
    fn keyed_generation_enforces_key_name_byte_limit() {
        // Catches panicking or truncating when `<key>.<generation>` exceeds KeyName's 64-byte limit.
        let fits_text = String::from("k").repeat(62);
        let fits_key = WorldKey(KeyName::parse(&fits_text).expect("62 bytes fits"));
        let at_limit = Generation::new(fits_key.clone(), 9).to_key_name();
        assert_eq!(at_limit.as_ref().map(|name| name.as_str().len()), Some(64));
        assert_eq!(Generation::new(fits_key, 10).to_key_name(), None);

        let full_text = String::from("k").repeat(64);
        let full_key = KeyName::parse(&full_text).expect("64 bytes fits");
        assert_eq!(generation_key_name(Some(&full_key), 0), None);
    }
}
