//! Streaming message-envelope and split-part deserializers that skip large tool payloads in
//! place via `IgnoredAny` while preserving full RFC 8259 JSON validation.
use super::parse_fields::{
    BoundedToolNameSeed, ExactStrMatchSeed, IsZeroOrNullSeed, TextNonBlankSeed, TimeFieldSeed, drain_map, drain_seq,
    ignore_non_map_variants, ignore_non_string_variants,
};
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::fmt;

pub(super) use super::parse_fields::bounded_tool_name;

#[derive(Debug)]
pub(super) enum RawPart {
    Tool { name: Option<String> },
    Reasoning { non_blank: bool },
    Text { non_blank: bool, ordinary: bool },
}

pub(super) struct ParsedMessage {
    pub(super) active: bool,
    pub(super) content_is_array: bool,
    pub(super) content_is_object: bool,
    pub(super) all_tail_objects: bool,
}

pub(super) enum SplitPartOutcome {
    Invalid,
    Valid(Option<RawPart>),
}

pub(super) fn parse_message_envelope(raw: &str, inline_parts: &mut Vec<RawPart>) -> Result<ParsedMessage, ()> {
    // `JSON.parse`, which wrote these rows, accepts unpaired surrogates.
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    inline_parts.clear();
    let mut de = serde_json::Deserializer::from_str(raw);
    let parsed = MessageEnvelopeSeed { inline_parts }.deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(parsed)
}

pub(super) fn parse_split_part(
    raw: &str,
    expected_type: &str,
    expected_call_id: Option<&str>,
) -> Result<SplitPartOutcome, ()> {
    // `JSON.parse`, which wrote these rows, accepts unpaired surrogates.
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    let outcome = SplitPartSeed { expected_type, expected_call_id }.deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(outcome)
}

enum PartKey {
    Type,
    Id,
    Name,
    Tool,
    Text,
    Synthetic,
    Ignored,
    Other,
}
impl<'de> de::Deserialize<'de> for PartKey {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = PartKey;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("part key")
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(match v {
                    "type" => PartKey::Type,
                    "id" => PartKey::Id,
                    "name" => PartKey::Name,
                    "tool" => PartKey::Tool,
                    "text" => PartKey::Text,
                    "synthetic" => PartKey::Synthetic,
                    "ignored" => PartKey::Ignored,
                    _ => PartKey::Other,
                })
            }
        }
        deserializer.deserialize_str(V)
    }
}

enum InlinePartKind {
    Tool,
    Reasoning,
    Text,
    Other,
}

struct InlinePartKindSeed;
impl<'de> DeserializeSeed<'de> for InlinePartKindSeed {
    type Value = InlinePartKind;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(InlinePartKindVisitor)
    }
}
struct InlinePartKindVisitor;
impl<'de> Visitor<'de> for InlinePartKindVisitor {
    type Value = InlinePartKind;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(match v {
            "tool" => InlinePartKind::Tool,
            "reasoning" => InlinePartKind::Reasoning,
            "text" => InlinePartKind::Text,
            _ => InlinePartKind::Other,
        })
    }
    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        self.visit_str(&v)
    }
    ignore_non_string_variants!(InlinePartKind::Other);
}

struct InlinePartSeed;
impl<'de> DeserializeSeed<'de> for InlinePartSeed {
    type Value = (bool, Option<RawPart>);
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(InlinePartVisitor)
    }
}
struct InlinePartVisitor;
impl<'de> Visitor<'de> for InlinePartVisitor {
    type Value = (bool, Option<RawPart>);
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("part element")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut ptype: Option<InlinePartKind> = None;
        let mut name: Option<Option<String>> = None;
        let mut tool: Option<Option<String>> = None;
        let mut text_nb: Option<Option<bool>> = None;
        let mut synthetic_ok: Option<bool> = None;
        let mut ignored_ok: Option<bool> = None;

        while let Some(key) = map.next_key::<PartKey>()? {
            match key {
                PartKey::Type if ptype.is_none() => {
                    ptype = Some(map.next_value_seed(InlinePartKindSeed)?);
                }
                PartKey::Name if name.is_none() => {
                    name = Some(map.next_value_seed(BoundedToolNameSeed)?);
                }
                PartKey::Tool if tool.is_none() => {
                    tool = Some(map.next_value_seed(BoundedToolNameSeed)?);
                }
                PartKey::Text if text_nb.is_none() => {
                    text_nb = Some(map.next_value_seed(TextNonBlankSeed)?);
                }
                PartKey::Synthetic if synthetic_ok.is_none() => {
                    synthetic_ok = Some(map.next_value_seed(IsZeroOrNullSeed)?);
                }
                PartKey::Ignored if ignored_ok.is_none() => {
                    ignored_ok = Some(map.next_value_seed(IsZeroOrNullSeed)?);
                }
                _ => {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
            }
        }
        let raw = match ptype {
            Some(InlinePartKind::Tool) => Some(RawPart::Tool { name: name.flatten().or_else(|| tool.flatten()) }),
            Some(InlinePartKind::Reasoning) => {
                Some(RawPart::Reasoning { non_blank: text_nb.flatten().unwrap_or(false) })
            }
            Some(InlinePartKind::Text) => text_nb.flatten().map(|non_blank| RawPart::Text {
                non_blank,
                ordinary: synthetic_ok.unwrap_or(true) && ignored_ok.unwrap_or(true),
            }),
            Some(InlinePartKind::Other) | None => None,
        };
        Ok((true, raw))
    }
    ignore_non_map_variants!((false, None));
}

struct ContentFieldOutcome {
    is_array: bool,
    is_object: bool,
    all_objects: bool,
}
struct ContentFieldSeed<'a> {
    parts_out: &'a mut Vec<RawPart>,
}
impl<'de> DeserializeSeed<'de> for ContentFieldSeed<'_> {
    type Value = ContentFieldOutcome;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(ContentFieldVisitor { parts_out: self.parts_out })
    }
}
struct ContentFieldVisitor<'a> {
    parts_out: &'a mut Vec<RawPart>,
}
impl<'de> Visitor<'de> for ContentFieldVisitor<'_> {
    type Value = ContentFieldOutcome;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("content field")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut all_objects = true;
        while let Some((is_obj, part)) = seq.next_element_seed(InlinePartSeed)? {
            if !is_obj {
                all_objects = false;
            }
            if let Some(p) = part {
                self.parts_out.push(p);
            }
        }
        Ok(ContentFieldOutcome { is_array: true, is_object: false, all_objects })
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(ContentFieldOutcome { is_array: false, is_object: true, all_objects: false })
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
    fn visit_string<E>(self, _: String) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(ContentFieldOutcome { is_array: false, is_object: false, all_objects: false })
    }
}

enum TopKey {
    Time,
    Content,
    Other,
}
impl<'de> de::Deserialize<'de> for TopKey {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = TopKey;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("message key")
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(match v {
                    "time" => TopKey::Time,
                    "content" => TopKey::Content,
                    _ => TopKey::Other,
                })
            }
        }
        deserializer.deserialize_str(V)
    }
}

struct MessageEnvelopeSeed<'a> {
    inline_parts: &'a mut Vec<RawPart>,
}
impl<'de> DeserializeSeed<'de> for MessageEnvelopeSeed<'_> {
    type Value = ParsedMessage;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(MessageEnvelopeVisitor { inline_parts: self.inline_parts })
    }
}
struct MessageEnvelopeVisitor<'a> {
    inline_parts: &'a mut Vec<RawPart>,
}
impl<'de> Visitor<'de> for MessageEnvelopeVisitor<'_> {
    type Value = ParsedMessage;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("message json")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut time_seen = false;
        let mut completed_non_null = false;
        let mut content_seen = false;
        let mut content_is_array = false;
        let mut content_is_object = false;
        let mut all_tail_objects = false;
        while let Some(key) = map.next_key::<TopKey>()? {
            match key {
                TopKey::Time if !time_seen => {
                    time_seen = true;
                    completed_non_null = map.next_value_seed(TimeFieldSeed)?;
                }
                TopKey::Content if !content_seen => {
                    content_seen = true;
                    let outcome = map.next_value_seed(ContentFieldSeed { parts_out: self.inline_parts })?;
                    content_is_array = outcome.is_array;
                    content_is_object = outcome.is_object;
                    all_tail_objects = outcome.all_objects;
                }
                _ => {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(ParsedMessage { active: !completed_non_null, content_is_array, content_is_object, all_tail_objects })
    }
    ignore_non_map_variants!(ParsedMessage {
        active: true,
        content_is_array: false,
        content_is_object: false,
        all_tail_objects: false
    });
}

struct SplitPartSeed<'a> {
    expected_type: &'a str,
    expected_call_id: Option<&'a str>,
}
impl<'de> DeserializeSeed<'de> for SplitPartSeed<'_> {
    type Value = SplitPartOutcome;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(SplitPartVisitor {
            expected_type: self.expected_type,
            expected_call_id: self.expected_call_id,
        })
    }
}
struct SplitPartVisitor<'a> {
    expected_type: &'a str,
    expected_call_id: Option<&'a str>,
}
impl<'de> Visitor<'de> for SplitPartVisitor<'_> {
    type Value = SplitPartOutcome;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("split part json object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let is_tool = self.expected_type == "tool";
        let is_reasoning = self.expected_type == "reasoning";
        let is_text = self.expected_type == "text";

        let mut type_seen = false;
        let mut type_ok = false;
        let mut id_seen = false;
        let mut id_ok = false;
        let mut name: Option<Option<String>> = None;
        let mut tool: Option<Option<String>> = None;
        let mut text_nb: Option<Option<bool>> = None;
        let mut synthetic_ok: Option<bool> = None;
        let mut ignored_ok: Option<bool> = None;

        while let Some(key) = map.next_key::<PartKey>()? {
            match key {
                PartKey::Type if !type_seen => {
                    type_seen = true;
                    type_ok = map.next_value_seed(ExactStrMatchSeed(self.expected_type))?;
                }
                PartKey::Id if is_tool && !id_seen => {
                    id_seen = true;
                    if let Some(expected_cid) = self.expected_call_id {
                        id_ok = map.next_value_seed(ExactStrMatchSeed(expected_cid))?;
                    } else {
                        let _ = map.next_value::<IgnoredAny>()?;
                    }
                }
                PartKey::Name if is_tool && name.is_none() => {
                    name = Some(map.next_value_seed(BoundedToolNameSeed)?);
                }
                PartKey::Tool if is_tool && tool.is_none() => {
                    tool = Some(map.next_value_seed(BoundedToolNameSeed)?);
                }
                PartKey::Text if (is_reasoning || is_text) && text_nb.is_none() => {
                    text_nb = Some(map.next_value_seed(TextNonBlankSeed)?);
                }
                PartKey::Synthetic if is_text && synthetic_ok.is_none() => {
                    synthetic_ok = Some(map.next_value_seed(IsZeroOrNullSeed)?);
                }
                PartKey::Ignored if is_text && ignored_ok.is_none() => {
                    ignored_ok = Some(map.next_value_seed(IsZeroOrNullSeed)?);
                }
                _ => {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
            }
        }

        if !type_ok {
            return Ok(SplitPartOutcome::Invalid);
        }
        if is_tool {
            if !id_ok {
                return Ok(SplitPartOutcome::Invalid);
            }
            return Ok(SplitPartOutcome::Valid(Some(RawPart::Tool {
                name: name.flatten().or_else(|| tool.flatten()),
            })));
        }
        if self.expected_call_id.is_some() {
            return Ok(SplitPartOutcome::Invalid);
        }
        if is_reasoning {
            return Ok(SplitPartOutcome::Valid(Some(RawPart::Reasoning {
                non_blank: text_nb.flatten().unwrap_or(false),
            })));
        }
        if is_text {
            return Ok(SplitPartOutcome::Valid(text_nb.flatten().map(|non_blank| RawPart::Text {
                non_blank,
                ordinary: synthetic_ok.unwrap_or(true) && ignored_ok.unwrap_or(true),
            })));
        }
        Ok(SplitPartOutcome::Valid(None))
    }
    ignore_non_map_variants!(SplitPartOutcome::Invalid);
}
