use super::review_projection::{MAX_REVIEW_FIELD_BYTES, MAX_REVIEW_ITEMS};
use super::truncate_utf8;
use crate::history::valid_id;
use serde::de::{
    DeserializeSeed, Deserializer, Error as DeError, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use std::fmt;

const MAX_FIELD_BYTES: usize = MAX_REVIEW_FIELD_BYTES;
const MAX_RESOURCES: usize = MAX_REVIEW_ITEMS;

pub(super) fn drain_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> std::result::Result<(), A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}
    Ok(())
}

pub(super) fn drain_map<'de, A: MapAccess<'de>>(mut map: A) -> std::result::Result<(), A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
    Ok(())
}

pub(super) enum KeyIdField {
    Absent,
    Invalid,
    Valid(String),
}

impl KeyIdField {
    pub(super) fn or(self, other: Self) -> Self {
        match self {
            Self::Absent => other,
            present => present,
        }
    }
}

pub(super) struct SessionMatchSeed<'a> {
    pub(super) session: &'a str,
}

impl<'de, 'a> DeserializeSeed<'de> for SessionMatchSeed<'a> {
    type Value = bool;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<bool, D::Error> {
        d.deserialize_any(SessionMatchVisitor {
            session: self.session,
        })
    }
}

struct SessionMatchVisitor<'a> {
    session: &'a str,
}

impl<'de, 'a> Visitor<'de> for SessionMatchVisitor<'a> {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sessionID")
    }
    fn visit_str<E: DeError>(self, v: &str) -> std::result::Result<bool, E> {
        Ok(v == self.session)
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<bool, E> {
        Ok(false)
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<bool, E> {
        Ok(false)
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<bool, E> {
        Ok(false)
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<bool, E> {
        Ok(false)
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<bool, E> {
        Ok(false)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<bool, A::Error> {
        drain_seq(seq)?;
        Ok(false)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<bool, A::Error> {
        drain_map(map)?;
        Ok(false)
    }
}

pub(super) struct ValidIdSeed;

impl<'de> DeserializeSeed<'de> for ValidIdSeed {
    type Value = Option<String>;
    fn deserialize<D: Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<Option<String>, D::Error> {
        d.deserialize_any(ValidIdVisitor)
    }
}

struct ValidIdVisitor;

impl<'de> Visitor<'de> for ValidIdVisitor {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("valid id")
    }
    fn visit_str<E: DeError>(self, v: &str) -> std::result::Result<Option<String>, E> {
        Ok(valid_id(v).then(|| v.to_owned()))
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Option<String>, E> {
        Ok(None)
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Option<String>, E> {
        Ok(None)
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Option<String>, E> {
        Ok(None)
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Option<String>, E> {
        Ok(None)
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Option<String>, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Option<String>, A::Error> {
        drain_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Option<String>, A::Error> {
        drain_map(map)?;
        Ok(None)
    }
}

pub(super) struct KeyIdSeed;

impl<'de> DeserializeSeed<'de> for KeyIdSeed {
    type Value = KeyIdField;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<KeyIdField, D::Error> {
        Ok(match ValidIdSeed.deserialize(d)? {
            Some(id) => KeyIdField::Valid(id),
            None => KeyIdField::Invalid,
        })
    }
}

pub(super) struct TruncatedStringSeed;

impl<'de> DeserializeSeed<'de> for TruncatedStringSeed {
    type Value = (String, bool);
    fn deserialize<D: Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<(String, bool), D::Error> {
        d.deserialize_any(TruncatedStringVisitor { null_is_ok: false })
    }
}

pub(super) struct OptionalMessageSeed;

impl<'de> DeserializeSeed<'de> for OptionalMessageSeed {
    type Value = (String, bool);
    fn deserialize<D: Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<(String, bool), D::Error> {
        d.deserialize_any(TruncatedStringVisitor { null_is_ok: true })
    }
}

struct TruncatedStringVisitor {
    null_is_ok: bool,
}

impl<'de> Visitor<'de> for TruncatedStringVisitor {
    type Value = (String, bool);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded string")
    }
    fn visit_str<E: DeError>(self, v: &str) -> std::result::Result<(String, bool), E> {
        let (text, truncated) = truncate_utf8(v, MAX_FIELD_BYTES);
        Ok((text.to_owned(), truncated))
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<(String, bool), E> {
        Ok((String::new(), !self.null_is_ok))
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<(String, bool), E> {
        Ok((String::new(), true))
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<(String, bool), E> {
        Ok((String::new(), true))
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<(String, bool), E> {
        Ok((String::new(), true))
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<(String, bool), E> {
        Ok((String::new(), true))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<(String, bool), A::Error> {
        drain_seq(seq)?;
        Ok((String::new(), true))
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<(String, bool), A::Error> {
        drain_map(map)?;
        Ok((String::new(), true))
    }
}

struct OptionalStringSeed<F>(F);

impl<'de, F: FnOnce(&str) -> T, T> DeserializeSeed<'de> for OptionalStringSeed<F> {
    type Value = Option<T>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de, F: FnOnce(&str) -> T, T> Visitor<'de> for OptionalStringSeed<F> {
    type Value = Option<T>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("optional bounded string")
    }
    fn visit_str<E: DeError>(self, v: &str) -> std::result::Result<Self::Value, E> {
        Ok(Some(self.0(v)))
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok(None)
    }
}

pub(super) struct ResourcesSeed;

impl<'de> DeserializeSeed<'de> for ResourcesSeed {
    type Value = (Vec<String>, bool);
    fn deserialize<D: Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<(Vec<String>, bool), D::Error> {
        d.deserialize_any(ResourcesVisitor)
    }
}

struct ResourcesVisitor;

impl<'de> Visitor<'de> for ResourcesVisitor {
    type Value = (Vec<String>, bool);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("resources array")
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut items = Vec::new();
        let mut bounded = false;
        let mut count = 0usize;
        while count < MAX_RESOURCES {
            let Some(item) = seq.next_element_seed(OptionalStringSeed(|text: &str| {
                let (text, bounded) = truncate_utf8(text, MAX_FIELD_BYTES);
                (text.to_owned(), bounded)
            }))?
            else {
                return Ok((items, bounded));
            };
            count += 1;
            match item {
                Some((text, truncated)) => {
                    bounded |= truncated;
                    items.push(text);
                }
                None => bounded = true,
            }
        }
        while seq.next_element::<IgnoredAny>()?.is_some() {
            bounded = true;
        }
        Ok((items, bounded))
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_str<E: DeError>(self, _: &str) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok((Vec::new(), true))
    }
}

pub(super) struct SavePatternsSeed;

impl<'de> DeserializeSeed<'de> for SavePatternsSeed {
    type Value = (Vec<String>, bool);
    fn deserialize<D: Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<(Vec<String>, bool), D::Error> {
        d.deserialize_any(SavePatternsVisitor)
    }
}

struct SavePatternsVisitor;

impl<'de> Visitor<'de> for SavePatternsVisitor {
    type Value = (Vec<String>, bool);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("save patterns array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Self::Value, A::Error> {
        ResourcesVisitor.visit_seq(seq)
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), false))
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_str<E: DeError>(self, _: &str) -> std::result::Result<Self::Value, E> {
        Ok((Vec::new(), true))
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok((Vec::new(), true))
    }
}
