use std::{fs, io, path::Path};

use serde_json::{Map, Value};

use super::{
    Doc, NonStringScalar, Unreadable,
    scalars::{BINARY_TAGS, MIGRATING_BINARY_TAG, MIGRATING_INTEGER_TAG, normalize_scalars},
};

/// ECMAScript `Number::toString` for YAML numeric mapping keys (`1e-7` stays `"1e-7"`, `1e21` -> `"1e+21"`, `-0.0` -> `"0"`).
fn js_f64_key(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_owned();
    }
    if v.is_infinite() {
        return if v.is_sign_negative() { "-Infinity" } else { "Infinity" }.to_owned();
    }
    if v == 0.0 {
        return "0".to_owned();
    }
    let abs = v.abs();
    let sci = format!("{abs:e}");
    if let Some((mantissa, exp_str)) = sci.split_once('e')
        && let Ok(exp) = exp_str.parse::<i32>()
    {
        let sign = if v.is_sign_negative() { "-" } else { "" };
        if exp <= -7 {
            return format!("{sign}{mantissa}e{exp}");
        }
        if exp >= 21 {
            return format!("{sign}{mantissa}e+{exp}");
        }
    }
    v.to_string()
}

/// Reads the YAML document once and also extracts `ui.remoteProjectHistory` mapping key order
/// from that exact same snapshot so concurrent writes cannot tear data and key order.
pub fn read_with_history_order(file: &Path) -> Result<(Doc, Vec<String>), Unreadable> {
    let checked = crate::bench::checked_fixture_path(file).map_err(|_| Unreadable)?;
    let file = checked.as_ref();
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && fs::symlink_metadata(file).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
        {
            return Ok((Doc::new(), Vec::new()));
        }
        Err(_) => return Err(Unreadable),
    };
    parse_with_history_order(&text, false)
}

pub(crate) fn non_string_scalar(source: &str, value: &str) -> Option<NonStringScalar> {
    let offset = (value.as_ptr() as usize).checked_sub(source.as_ptr() as usize)?;
    let prefix = source.get(..offset)?;
    let tag = prefix.trim_end_matches(['\'', '"']).split_whitespace().next_back();
    if tag.is_some_and(|tag| BINARY_TAGS.contains(&tag)) {
        return Some(NonStringScalar::Binary);
    }
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    (!prefix.ends_with(['\'', '"'])
        && digits.len() > 1
        && digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !matches!(tag, Some("!!str" | "!<tag:yaml.org,2002:str>")))
    .then_some(NonStringScalar::DecimalInteger)
}

pub(in crate::settings) fn parse_with_history_order(
    text: &str,
    migrating: bool,
) -> Result<(Doc, Vec<String>), Unreadable> {
    use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum KeyKind {
        Str,
        Bool,
        Num,
        Null,
    }
    struct StrictKey<'de>(Option<&'de str>);
    impl<'de> Visitor<'de> for StrictKey<'de> {
        type Value = (KeyKind, String);
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a YAML scalar mapping key")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Str, v.to_owned()))
        }
        fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<(KeyKind, String), E> {
            if matches!(self.0.and_then(|source| non_string_scalar(source, v)), Some(NonStringScalar::DecimalInteger)) {
                self.visit_f64(v.parse().map_err(E::custom)?)
            } else {
                self.visit_str(v)
            }
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Str, v))
        }
        fn visit_bool<E: de::Error>(self, v: bool) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Bool, v.to_string()))
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Num, js_f64_key(v as f64)))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Num, js_f64_key(v as f64)))
        }
        fn visit_i128<E: de::Error>(self, v: i128) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Num, js_f64_key(v as f64)))
        }
        fn visit_u128<E: de::Error>(self, v: u128) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Num, js_f64_key(v as f64)))
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Num, js_f64_key(v)))
        }
        fn visit_unit<E: de::Error>(self) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Null, "null".to_owned()))
        }
        fn visit_none<E: de::Error>(self) -> Result<(KeyKind, String), E> {
            Ok((KeyKind::Null, "null".to_owned()))
        }
        fn visit_some<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(KeyKind, String), D::Error> {
            deserializer.deserialize_any(self)
        }
        fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<(KeyKind, String), A::Error> {
            use de::VariantAccess;
            if self.0.is_none() {
                return Err(de::Error::custom("Expected a YAML scalar mapping key"));
            }
            let (tag, variant) = data.variant::<String>()?;
            if tag == MIGRATING_INTEGER_TAG {
                let raw: String = variant.newtype_variant()?;
                return match integer(&raw) {
                    Some(number) => self.visit_f64(number),
                    None => self.visit_string(raw),
                };
            }
            if tag == MIGRATING_BINARY_TAG {
                let data = binary::<A::Error>(&variant.newtype_variant::<String>()?)?;
                return self.visit_str(&String::from_utf8_lossy(&data));
            }
            variant.newtype_variant_seed(self)
        }
    }
    impl<'de> DeserializeSeed<'de> for StrictKey<'de> {
        type Value = (KeyKind, String);
        fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(KeyKind, String), D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    struct YamlJsonSeed<'a, 'de> {
        depth: u8,
        history_order: &'a mut Vec<String>,
        migration_source: Option<&'de str>,
    }
    fn binary<E: de::Error>(value: &str) -> Result<Vec<u8>, E> {
        use base64::{
            Engine, alphabet,
            engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
        };
        const BASE64: GeneralPurpose = GeneralPurpose::new(
            &alphabet::STANDARD,
            GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
        );
        BASE64.decode(value.split_ascii_whitespace().collect::<String>()).map_err(E::custom)
    }
    fn integer(value: &str) -> Option<f64> {
        if let Some((digits, radix)) = value
            .strip_prefix("0x")
            .map(|digits| (digits, 16))
            .or_else(|| value.strip_prefix("0o").map(|digits| (digits, 8)))
            && !digits.is_empty()
            && digits.chars().all(|digit| digit.is_digit(radix))
        {
            let number = digits
                .chars()
                .fold(0.0, |acc, digit| acc * f64::from(radix) + f64::from(digit.to_digit(radix).unwrap()));
            return Some(number);
        }
        let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
        if !digits.is_empty()
            && digits.bytes().all(|digit| digit.is_ascii_digit())
            && let Ok(integer) = value.parse::<f64>()
        {
            return Some(integer);
        }
        None
    }
    impl<'de> DeserializeSeed<'de> for YamlJsonSeed<'_, 'de> {
        type Value = Value;
        fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for YamlJsonSeed<'_, 'de> {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("any valid YAML value")
        }
        fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_none<E: de::Error>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_some<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
            deserializer.deserialize_any(self)
        }
        fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
            Ok(Value::Bool(v))
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
            Ok(Value::Number(v.into()))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
            Ok(Value::Number(v.into()))
        }
        fn visit_i128<E: de::Error>(self, v: i128) -> Result<Value, E> {
            serde_json::Number::from_f64(v as f64)
                .map(Value::Number)
                .ok_or_else(|| de::Error::custom("non-finite integer"))
        }
        fn visit_u128<E: de::Error>(self, v: u128) -> Result<Value, E> {
            serde_json::Number::from_f64(v as f64)
                .map(Value::Number)
                .ok_or_else(|| de::Error::custom("non-finite integer"))
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
            Ok(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
            Ok(Value::String(v.to_owned()))
        }
        fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Value, E> {
            if matches!(
                self.migration_source.and_then(|source| non_string_scalar(source, v)),
                Some(NonStringScalar::DecimalInteger)
            ) {
                self.visit_f64(v.parse().map_err(E::custom)?)
            } else {
                self.visit_str(v)
            }
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
            Ok(Value::String(v))
        }
        fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<Value, A::Error> {
            use de::VariantAccess;
            let (tag, variant) = data.variant::<String>()?;
            if self.migration_source.is_some() {
                if tag == MIGRATING_BINARY_TAG {
                    let data = binary::<A::Error>(&variant.newtype_variant::<String>()?)?;
                    return Ok(serde_json::json!({"type": "Buffer", "data": data}));
                }
                if tag == MIGRATING_INTEGER_TAG {
                    let raw: String = variant.newtype_variant()?;
                    return match integer(&raw) {
                        Some(number) => self.visit_f64(number),
                        None => self.visit_string(raw),
                    };
                }
            }
            variant.newtype_variant_seed(self)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element_seed(YamlJsonSeed {
                depth: 3,
                history_order: self.history_order,
                migration_source: self.migration_source,
            })? {
                items.push(item);
            }
            Ok(Value::Array(items))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut out = Map::new();
            let mut seen_keys = std::collections::HashSet::new();
            while let Some((kind, key)) = map.next_key_seed(StrictKey(self.migration_source))? {
                if !seen_keys.insert((kind, key.clone())) {
                    return Err(de::Error::custom("duplicate key"));
                }
                let child_depth = match (self.depth, key.as_str()) {
                    (0, "ui") => 1,
                    (1, "remoteProjectHistory") => 2,
                    _ => 3,
                };
                if self.depth == 2 && !out.contains_key(&key) {
                    self.history_order.push(key.clone());
                }
                let value = map.next_value_seed(YamlJsonSeed {
                    depth: child_depth,
                    history_order: self.history_order,
                    migration_source: self.migration_source,
                })?;
                out.insert(key, value);
            }
            Ok(Value::Object(out))
        }
    }
    let normalized = normalize_scalars(text, migrating);
    let mut history_order = Vec::new();
    let deserializer = serde_norway::Deserializer::from_str(&normalized);
    // Reject multi-document streams and non-mapping roots; allow u128/i128 YAML integers as JS f64.
    let seed = YamlJsonSeed {
        depth: 0,
        history_order: &mut history_order,
        migration_source: migrating.then_some(&normalized),
    };
    match seed.deserialize(deserializer) {
        Ok(Value::Object(doc)) => Ok((doc, history_order)),
        _ => Err(Unreadable),
    }
}
