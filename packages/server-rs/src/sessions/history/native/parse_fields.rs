//! Streaming scalar `DeserializeSeed` helpers used by `parse.rs` to inspect only the small
//! fields of stored OpenCode JSON without allocating large payload strings.
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::fmt;

/// Exact 25 Unicode `White_Space` code points matched by `outline-layout.ts` (including U+0085,
/// excluding U+FEFF).
#[inline]
pub(super) fn is_outline_space(c: char) -> bool {
    matches!(c as u32, 9 | 10 | 11 | 12 | 13 | 32 | 133 | 160 | 5760 | 8192..=8202 | 8232 | 8233 | 8239 | 8287 | 12288)
}

/// Truncates to at most 256 UTF-16 code units without splitting a surrogate pair, matching
/// SQLite `substr(s, 1, 256)` followed by JS `boundedToolName`.
pub(super) fn bounded_tool_name(value: Option<&str>) -> String {
    let Some(s) = value else {
        return String::new();
    };
    let n = s.len().min(256);
    if s.as_bytes()[..n].is_ascii() {
        return s[..n].to_owned();
    }
    let mut utf16_units = 0usize;
    let mut end_byte = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        let units = ch.len_utf16();
        if utf16_units + units > 256 {
            break;
        }
        utf16_units += units;
        end_byte = byte_idx + ch.len_utf8();
    }
    s[..end_byte].to_owned()
}

pub(super) fn drain_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<(), A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}
    Ok(())
}

pub(super) fn drain_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
    Ok(())
}

/// The visitor methods for the scalars a seed does not read. The two macros below and those of
/// the sibling parsers build on it, naming it by path: a nested macro resolves where it expands.
macro_rules! ignore_scalars {
    ($ret:expr) => {
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok($ret)
        }
    };
}

macro_rules! ignore_non_string_variants {
    ($ret:expr) => {
        super::parse_fields::ignore_scalars!($ret);
        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            drain_seq(seq)?;
            Ok($ret)
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            drain_map(map)?;
            Ok($ret)
        }
    };
}

macro_rules! ignore_non_map_variants {
    ($ret:expr) => {
        super::parse_fields::ignore_scalars!($ret);
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_string<E>(self, _: String) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            drain_seq(seq)?;
            Ok($ret)
        }
    };
}

pub(super) use {ignore_non_map_variants, ignore_non_string_variants, ignore_scalars};

/// Returns `Some(non_blank)` for JSON strings, `None` for any other JSON type.
pub(super) struct TextNonBlankSeed;
impl<'de> DeserializeSeed<'de> for TextNonBlankSeed {
    type Value = Option<bool>;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(TextNonBlankVisitor)
    }
}
fn is_non_blank(v: &str) -> bool {
    for (i, &b) in v.as_bytes().iter().enumerate() {
        if b >= 0x80 {
            return v[i..].chars().any(|c| !is_outline_space(c));
        }
        if !matches!(b, b'\t'..=b'\r' | b' ') {
            return true;
        }
    }
    false
}

struct TextNonBlankVisitor;
impl<'de> Visitor<'de> for TextNonBlankVisitor {
    type Value = Option<bool>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(is_non_blank(v)))
    }
    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Some(is_non_blank(&v)))
    }
    ignore_non_string_variants!(None);
}

pub(super) struct BoundedToolNameSeed;
impl<'de> DeserializeSeed<'de> for BoundedToolNameSeed {
    type Value = Option<String>;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(BoundedToolNameVisitor)
    }
}
struct BoundedToolNameVisitor;
impl<'de> Visitor<'de> for BoundedToolNameVisitor {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(bounded_tool_name(Some(v))))
    }
    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Some(bounded_tool_name(Some(&v))))
    }
    ignore_non_string_variants!(None);
}

pub(super) struct ExactStrMatchSeed<'a>(pub(super) &'a str);
impl<'de> DeserializeSeed<'de> for ExactStrMatchSeed<'_> {
    type Value = bool;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(ExactStrMatchVisitor(self.0))
    }
}
struct ExactStrMatchVisitor<'a>(&'a str);
impl<'de> Visitor<'de> for ExactStrMatchVisitor<'_> {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(v == self.0)
    }
    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(v == self.0)
    }
    ignore_non_string_variants!(false);
}

/// Evaluates `coalesce(json_extract(v, '$.synthetic'|'$.ignored'), 0) = 0`.
pub(super) struct IsZeroOrNullSeed;
impl<'de> DeserializeSeed<'de> for IsZeroOrNullSeed {
    type Value = bool;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(IsZeroOrNullVisitor)
    }
}
struct IsZeroOrNullVisitor;
impl<'de> Visitor<'de> for IsZeroOrNullVisitor {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(!v)
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(v == 0)
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(v == 0)
    }
    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(v == 0.0)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(false)
    }
    fn visit_string<E>(self, _: String) -> Result<Self::Value, E> {
        Ok(false)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(false)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok(false)
    }
}

pub(super) struct IsNonNullSeed;
impl<'de> DeserializeSeed<'de> for IsNonNullSeed {
    type Value = bool;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(IsNonNullVisitor)
    }
}
struct IsNonNullVisitor;
impl<'de> Visitor<'de> for IsNonNullVisitor {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(false)
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(false)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_string<E>(self, _: String) -> Result<Self::Value, E> {
        Ok(true)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(true)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok(true)
    }
}

enum TimeKey {
    Completed,
    Other,
}
impl<'de> de::Deserialize<'de> for TimeKey {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = TimeKey;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("time key")
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(if v == "completed" { TimeKey::Completed } else { TimeKey::Other })
            }
        }
        deserializer.deserialize_str(V)
    }
}

pub(super) struct TimeFieldSeed;
impl<'de> DeserializeSeed<'de> for TimeFieldSeed {
    type Value = bool;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(TimeFieldVisitor)
    }
}
struct TimeFieldVisitor;
impl<'de> Visitor<'de> for TimeFieldVisitor {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("time object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut completed_seen = false;
        let mut completed_non_null = false;
        while let Some(key) = map.next_key::<TimeKey>()? {
            if matches!(key, TimeKey::Completed) && !completed_seen {
                completed_seen = true;
                completed_non_null = map.next_value_seed(IsNonNullSeed)?;
            } else {
                let _ = map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(completed_non_null)
    }
    ignore_non_map_variants!(false);
}

#[cfg(test)]
mod tests {
    use super::{bounded_tool_name, is_non_blank, is_outline_space};

    #[test]
    fn bounded_tool_name_handles_ascii_and_utf16_boundary() {
        assert_eq!(bounded_tool_name(None), "");
        let exact = "a".repeat(256);
        assert_eq!(bounded_tool_name(Some(&exact)), exact);
        let long = "a".repeat(300);
        assert_eq!(bounded_tool_name(Some(&long)), exact);
        let fits_emoji = format!("{}😀x", "a".repeat(254));
        assert_eq!(bounded_tool_name(Some(&fits_emoji)), format!("{}😀", "a".repeat(254)));
        let splits_emoji = format!("{}😀", "a".repeat(255));
        assert_eq!(bounded_tool_name(Some(&splits_emoji)), "a".repeat(255));
        let ascii_then_emoji = format!("{}😀", "a".repeat(256));
        assert_eq!(bounded_tool_name(Some(&ascii_then_emoji)), exact);
    }

    #[test]
    fn is_non_blank_matches_outline_space_across_ascii_and_unicode() {
        for byte in 0u8..=0x7f {
            let buf = [byte];
            let s = std::str::from_utf8(&buf).unwrap();
            assert_eq!(is_non_blank(s), !is_outline_space(byte as char), "byte={byte:#04x}");
        }
        assert!(!is_non_blank("\u{0085}"));
        assert!(!is_non_blank("\u{00a0}"));
        assert!(is_non_blank("\u{feff}"));
        assert!(!is_non_blank(" \t\u{00a0}\u{0085}"));
        assert!(is_non_blank(" \t\u{00a0}a"));
        assert!(is_non_blank(" \t\u{feff}"));
    }
}
