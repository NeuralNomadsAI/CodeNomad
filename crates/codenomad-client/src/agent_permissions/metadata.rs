use super::{
    fields::{KeyIdField, KeyIdSeed, SessionMatchSeed, ValidIdSeed, drain_map, drain_seq},
    native_patch::{files_patch, json_string, nonempty},
};
use crate::{
    agent_api::{PermissionDiff, PermissionDiffPath},
    history::valid_id,
};
use serde::de::{
    DeserializeSeed, Deserializer, Error as DeError, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use serde_json::{Value, value::RawValue};
use std::fmt;

pub(super) struct Metadata {
    pub(super) part_id_upper: KeyIdField,
    pub(super) part_id_camel: KeyIdField,
    pub(super) diff: Option<PermissionDiff>,
    pub(super) file_path: Option<std::result::Result<PermissionDiffPath, ()>>,
    pub(super) path: Option<std::result::Result<PermissionDiffPath, ()>>,
}

impl Default for Metadata {
    fn default() -> Self {
        Self {
            part_id_upper: KeyIdField::Absent,
            part_id_camel: KeyIdField::Absent,
            diff: None,
            file_path: None,
            path: None,
        }
    }
}

pub(super) struct MetadataSeed(pub(super) usize);

impl<'de> DeserializeSeed<'de> for MetadataSeed {
    type Value = Metadata;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Metadata, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for MetadataSeed {
    type Value = Metadata;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("permission metadata")
    }
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut out = Metadata::default();
        let mut files = None;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "partID" => out.part_id_upper = map.next_value_seed(KeyIdSeed)?,
                "partId" => out.part_id_camel = map.next_value_seed(KeyIdSeed)?,
                "diff" => {
                    let value = map.next_value::<Box<RawValue>>()?;
                    out.diff = json_string(&value).and_then(|text| {
                        let Ok(text) = text else {
                            return Some(PermissionDiff::Unavailable);
                        };
                        nonempty(&text).then(|| {
                            if text.len() <= self.0 {
                                PermissionDiff::Source {
                                    text: text.as_ref().into(),
                                    path: None,
                                }
                            } else {
                                PermissionDiff::Deferred
                            }
                        })
                    });
                }
                "files" => files = Some(map.next_value::<Box<RawValue>>()?),
                "codenomadPatchDeferred" => {
                    if map.next_value::<Value>()? == true {
                        out.diff = Some(PermissionDiff::Deferred);
                    }
                }
                "filePath" | "path" => {
                    let value = map.next_value::<Box<RawValue>>()?;
                    let path = json_string(&value).map(|text| {
                        text.map(|text| PermissionDiffPath::from(text.as_ref()))
                            .map_err(|_| ())
                    });
                    if key == "filePath" {
                        out.file_path = path;
                    } else {
                        out.path = path;
                    }
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        if out.diff.is_none()
            && let Some(files) = &files
        {
            match files_patch(files) {
                Ok(Some((text, path))) if text.len() <= self.0 => {
                    out.file_path = None;
                    out.path = None;
                    out.diff = Some(PermissionDiff::Source {
                        text: text.as_ref().into(),
                        path: path.map(|path| PermissionDiffPath::from(path.as_ref())),
                    });
                }
                Ok(Some(_)) => out.diff = Some(PermissionDiff::Deferred),
                Err(_) => out.diff = Some(PermissionDiff::Unavailable),
                Ok(None) => {}
            }
        }
        Ok(out)
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok(Metadata::default())
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok(Metadata::default())
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok(Metadata::default())
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok(Metadata::default())
    }
    fn visit_str<E: DeError>(self, _: &str) -> std::result::Result<Self::Value, E> {
        Ok(Metadata::default())
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Self::Value, E> {
        Ok(Metadata::default())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(Metadata::default())
    }
}

pub(super) struct SourceFields {
    pub(super) is_tool: bool,
    pub(super) message_id: Option<String>,
    pub(super) id_as_valid: KeyIdField,
    pub(super) id_raw: Option<String>,
}

impl Default for SourceFields {
    fn default() -> Self {
        Self {
            is_tool: false,
            message_id: None,
            id_as_valid: KeyIdField::Absent,
            id_raw: None,
        }
    }
}

pub(super) struct SourceSeed;

impl<'de> DeserializeSeed<'de> for SourceSeed {
    type Value = SourceFields;
    fn deserialize<D: Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<SourceFields, D::Error> {
        d.deserialize_any(SourceVisitor)
    }
}

struct SourceVisitor;

impl<'de> Visitor<'de> for SourceVisitor {
    type Value = SourceFields;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("permission source")
    }
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut out = SourceFields::default();
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "type" => {
                    out.is_tool = map.next_value_seed(SessionMatchSeed { session: "tool" })?
                }
                "messageID" => out.message_id = map.next_value_seed(ValidIdSeed)?,
                "id" => {
                    let (valid, raw) = map.next_value_seed(SourceIdSeed)?;
                    out.id_as_valid = valid;
                    out.id_raw = raw;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(out)
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok(SourceFields::default())
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok(SourceFields::default())
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok(SourceFields::default())
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok(SourceFields::default())
    }
    fn visit_str<E: DeError>(self, _: &str) -> std::result::Result<Self::Value, E> {
        Ok(SourceFields::default())
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Self::Value, E> {
        Ok(SourceFields::default())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(SourceFields::default())
    }
}

struct SourceIdSeed;

impl<'de> DeserializeSeed<'de> for SourceIdSeed {
    type Value = (KeyIdField, Option<String>);
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        d.deserialize_any(SourceIdVisitor)
    }
}

struct SourceIdVisitor;

impl<'de> Visitor<'de> for SourceIdVisitor {
    type Value = (KeyIdField, Option<String>);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("source id")
    }
    fn visit_str<E: DeError>(self, v: &str) -> std::result::Result<Self::Value, E> {
        let valid = if valid_id(v) {
            KeyIdField::Valid(v.to_owned())
        } else {
            KeyIdField::Invalid
        };
        let raw = (!v.is_empty() && v.len() <= 512).then(|| v.to_owned());
        Ok((valid, raw))
    }
    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok((KeyIdField::Invalid, None))
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok((KeyIdField::Invalid, None))
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok((KeyIdField::Invalid, None))
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok((KeyIdField::Invalid, None))
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Self::Value, E> {
        Ok((KeyIdField::Invalid, None))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok((KeyIdField::Invalid, None))
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok((KeyIdField::Invalid, None))
    }
}
