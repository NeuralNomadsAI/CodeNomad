//! A message's JSON as JavaScript reads it. Search matches tool arguments in the text
//! `JSON.stringify` gives them and cleanup hashes content as the browser writes it, so object
//! order and number spelling follow JavaScript.
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use std::{borrow::Cow, cell::Cell, fmt};

const NODE_BYTES: usize = 40;

pub(super) enum Js<'a> {
    Null,
    Bool(bool),
    Num(f64),
    Str(Cow<'a, str>),
    Arr(Vec<Js<'a>>),
    Obj(Vec<(Cow<'a, str>, Js<'a>)>),
}

impl<'a> Js<'a> {
    pub(super) fn get(&self, key: &str) -> Option<&Js<'a>> {
        match self {
            Self::Obj(entries) => entries.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }

    pub(super) fn str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    pub(super) fn truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Num(value) => *value != 0.0 && !value.is_nan(),
            Self::Str(text) => !text.is_empty(),
            Self::Arr(_) | Self::Obj(_) => true,
        }
    }

    /// Appends what `JSON.stringify` writes for this value.
    pub(super) fn stringify(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Self::Num(value) => number(*value, out),
            Self::Str(text) => quote(text, out),
            Self::Arr(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    item.stringify(out);
                }
                out.push(']');
            }
            Self::Obj(entries) => {
                // Array-index keys come first, in numeric order; the others keep their order.
                let mut ordered: Vec<_> = entries.iter().map(|entry| (array_index(&entry.0), entry)).collect();
                ordered.sort_by_key(|(index, _)| index.map_or((1, 0), |index| (0, index)));
                out.push('{');
                for (at, (_, (key, value))) in ordered.into_iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    quote(key, out);
                    out.push(':');
                    value.stringify(out);
                }
                out.push('}');
            }
        }
    }
}

impl Js<'_> {
    /// Whether a key holds the mark of [`mask_for_writing`], which does not sort as the surrogate
    /// it stands for.
    pub(super) fn masked_key(&self) -> bool {
        match self {
            Self::Arr(items) => items.iter().any(Js::masked_key),
            Self::Obj(entries) => entries.iter().any(|(key, value)| key.contains(MASK) || value.masked_key()),
            _ => false,
        }
    }

    /// Appends what `canonicalContent` (`revision.ts`) writes: `stringify` with sorted keys.
    pub(super) fn canonical(&self, out: &mut String) {
        match self {
            Self::Arr(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    item.canonical(out);
                }
                out.push(']');
            }
            Self::Obj(entries) => {
                let fields = entries.iter().map(|(key, value)| (key.as_ref(), value)).collect();
                canonical_object(fields, out, |value, out| value.canonical(out));
            }
            _ => self.stringify(out),
        }
    }
}

/// An object as `canonicalContent` writes it: array-index keys in numeric order, then the others
/// by their UTF-16 units.
pub(super) fn canonical_object<T>(mut fields: Vec<(&str, T)>, out: &mut String, write: impl Fn(&T, &mut String)) {
    fields.sort_by(|(a, _), (b, _)| {
        let rank = |key: &str| array_index(key).map_or((1, 0), |index| (0, index));
        rank(a).cmp(&rank(b)).then_with(|| a.encode_utf16().cmp(b.encode_utf16()))
    });
    out.push('{');
    for (at, (key, value)) in fields.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        quote(key, out);
        out.push(':');
        write(value, out);
    }
    out.push('}');
}

fn array_index(key: &str) -> Option<u32> {
    let index = key.parse::<u32>().ok().filter(|index| *index != u32::MAX)?;
    (index.to_string() == key).then_some(index)
}

fn quote(text: &str, out: &mut String) {
    // A string always serializes.
    out.push_str(&serde_json::to_string(text).unwrap_or_default());
}

/// ECMAScript `Number::toString` over the shortest round-trip digits.
fn number(value: f64, out: &mut String) {
    if !value.is_finite() {
        return out.push_str("null");
    }
    if value == 0.0 {
        return out.push('0');
    }
    let shortest = format!("{:e}", value.abs());
    let Some((mantissa, exponent)) = shortest.split_once('e') else { return };
    let digits = mantissa.replace('.', "");
    let count = digits.len() as i32;
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;
    if value < 0.0 {
        out.push('-');
    }
    if count <= point && point <= 21 {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (point - count) as usize));
    } else if 0 < point && point <= 21 {
        out.push_str(&digits[..point as usize]);
        out.push('.');
        out.push_str(&digits[point as usize..]);
    } else if -6 < point && point <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-point) as usize));
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if count > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let exponent = point - 1;
        out.push('e');
        out.push(if exponent >= 0 { '+' } else { '-' });
        out.push_str(&exponent.unsigned_abs().to_string());
    }
}

/// Stands for an unpaired surrogate, followed by its four hex digits. A noncharacter.
const MASK: char = '\u{fdd0}';

/// Replaces unpaired surrogate escapes, which `JSON.parse` accepts and `serde_json` refuses.
/// `None` when the text has none.
pub(super) fn without_lone_surrogates(raw: &str) -> Option<String> {
    replace_lone_surrogates(raw, |_, out| out.push_str("\\ufffd"))
}

/// Like [`without_lone_surrogates`], keeping which surrogate it was for [`unmask_lone_surrogates`].
pub(super) fn mask_lone_surrogates(raw: &str) -> Option<String> {
    replace_lone_surrogates(raw, |unit, out| out.push_str(&format!("\\ufdd0{unit:04x}")))
}

/// [`mask_lone_surrogates`] for text that is hashed or measured as it would be written back. Text
/// already holding the mark would be unmasked into a surrogate, so it is made unreadable.
pub(super) fn mask_for_writing(raw: &str) -> Option<String> {
    let escaped = |(at, _)| raw.get(at + 2..at + 6).is_some_and(|hex| hex.eq_ignore_ascii_case("fdd0"));
    if raw.contains(MASK) || raw.match_indices("\\u").any(escaped) {
        // Valid JSON that [`parse`] refuses for its repeated key, so the read falls back.
        return Some(r#"{"":0,"":0}"#.to_owned());
    }
    mask_lone_surrogates(raw)
}

/// Gives the written JSON of masked text the escapes `JSON.stringify` writes.
pub(super) fn unmask_lone_surrogates(written: String) -> String {
    if !written.contains(MASK) {
        return written;
    }
    let mut pieces = written.split(MASK);
    let mut out = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let surrogate = piece.get(..4).and_then(|hex| u16::from_str_radix(hex, 16).ok());
        if surrogate.is_some_and(|unit| (0xd800..=0xdfff).contains(&unit)) {
            out.push_str("\\u");
        } else {
            out.push(MASK);
        }
        out.push_str(piece);
    }
    out
}

fn replace_lone_surrogates(raw: &str, replace: impl Fn(u16, &mut String)) -> Option<String> {
    let bytes = raw.as_bytes();
    let unit = |at: usize| {
        let hex = bytes.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
    };
    let (mut out, mut copied, mut at) = (String::new(), 0, 0);
    while let Some(rel) = memchr::memchr(b'\\', &bytes[at..]) {
        let slash = at + rel;
        if bytes.get(slash + 1) == Some(&b'u') && matches!(bytes.get(slash + 2), Some(b'd' | b'D')) {
            match unit(slash) {
                Some(0xd800..=0xdbff) if matches!(unit(slash + 6), Some(0xdc00..=0xdfff)) => {
                    at = slash + 12;
                    continue;
                }
                Some(surrogate @ 0xd800..=0xdfff) => {
                    out.push_str(&raw[copied..slash]);
                    replace(surrogate, &mut out);
                    at = slash + 6;
                    copied = at;
                    continue;
                }
                _ => {}
            }
        }
        at = (slash + 2).min(bytes.len());
    }
    (copied > 0).then(|| {
        out.push_str(&raw[copied..]);
        out
    })
}

/// `None` on a syntax error, a repeated key or a value larger than what `budget` still allows.
pub(super) fn parse<'a>(raw: &'a str, budget: &Cell<usize>) -> Option<Js<'a>> {
    let mut reader = serde_json::Deserializer::from_str(raw);
    let value = Seed(budget).deserialize(&mut reader).ok()?;
    reader.end().ok()?;
    Some(value)
}

#[derive(Clone, Copy)]
struct Seed<'b>(&'b Cell<usize>);

impl Seed<'_> {
    fn charge<E: de::Error>(self, bytes: usize) -> Result<(), E> {
        let left = self.0.get().checked_sub(bytes).ok_or_else(|| E::custom("message too large"))?;
        self.0.set(left);
        Ok(())
    }

    fn node<'a, E: de::Error>(self, value: Js<'a>) -> Result<Js<'a>, E> {
        self.charge(NODE_BYTES)?;
        Ok(value)
    }
}

impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Js<'de>;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Js<'de>, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Js<'de>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E: de::Error>(self) -> Result<Js<'de>, E> {
        self.node(Js::Null)
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Js<'de>, E> {
        self.node(Js::Bool(value))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Js<'de>, E> {
        self.node(Js::Num(value as f64))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Js<'de>, E> {
        self.node(Js::Num(value as f64))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Js<'de>, E> {
        self.node(Js::Num(value))
    }
    fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Js<'de>, E> {
        self.node(Js::Str(Cow::Borrowed(value)))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Js<'de>, E> {
        self.charge(value.len())?;
        self.node(Js::Str(Cow::Owned(value.to_owned())))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Js<'de>, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(self)? {
            items.push(item);
        }
        self.node(Js::Arr(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Js<'de>, A::Error> {
        let mut entries: Vec<(Cow<'de, str>, Js<'de>)> = Vec::new();
        while let Some(key) = map.next_key_seed(self)? {
            let Js::Str(key) = key else { return Err(de::Error::custom("key is not text")) };
            entries.push((key, map.next_value_seed(self)?));
        }
        if entries.len() > 1 {
            let mut keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_ref()).collect();
            keys.sort_unstable();
            if keys.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(de::Error::custom("repeated key"));
            }
        }
        self.node(Js::Obj(entries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_written_as_json_stringify_writes_it() {
        let budget = Cell::new(1 << 20);
        let value = parse(r#"{"b":1e21,"10":1.0,"2":-0.0,"a":[1.5e-7,0.000001,123456789012345680000,-12.5]}"#, &budget);
        let mut out = String::new();
        value.expect("valid JSON").stringify(&mut out);
        assert_eq!(out, r#"{"2":0,"10":1,"b":1e+21,"a":[1.5e-7,0.000001,123456789012345680000,-12.5]}"#);
    }

    #[test]
    fn replace_lone_surrogates_handles_escapes_pairs_and_truncation() {
        let replace = |raw: &str| replace_lone_surrogates(raw, |u, out| out.push_str(&format!("<{u:04x}>")));
        assert_eq!(replace("plain ascii"), None);
        assert_eq!(replace(r#"a\"b\nc\\d"#), None);
        assert_eq!(replace(r"\\ud800"), None);
        assert_eq!(replace(r"\\\ud800").as_deref(), Some(r"\\<d800>"));
        assert_eq!(replace(r"\ud83d\ude00"), None);
        assert_eq!(replace(r"\uD83D\uDE00"), None);
        assert_eq!(replace(r"\ud83d\ud83d\ude00").as_deref(), Some(r"<d83d>\ud83d\ude00"));
        assert_eq!(replace(r"\uD800").as_deref(), Some("<d800>"));
        assert_eq!(replace(r"\ud\ud800").as_deref(), Some(r"\ud<d800>"));
        assert_eq!(replace(r"\"), None);
        assert_eq!(replace(r"\ud80"), None);
        assert_eq!(replace("été\\ud800fin").as_deref(), Some("été<d800>fin"));
        assert_eq!(replace(r"\udc00").as_deref(), Some("<dc00>"));
        assert_eq!(replace(r"\ud83d\uDE00"), None);
        assert_eq!(replace(r"\ud7ff"), None);
        assert_eq!(replace("\\é\\ud800").as_deref(), Some("\\é<d800>"));
    }
}
