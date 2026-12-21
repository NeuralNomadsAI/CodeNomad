use super::{
    fields::{
        KeyIdField, KeyIdSeed, OptionalMessageSeed, ResourcesSeed, SavePatternsSeed,
        SessionMatchSeed, TruncatedStringSeed, ValidIdSeed, drain_seq,
    },
    metadata::{Metadata, MetadataSeed, SourceFields, SourceSeed},
    review_projection::PermissionReviewDetail,
};
use crate::agent_api::{Permission, PermissionDiff, ToolSource};
use serde::de::{
    DeserializeSeed, Deserializer, Error as DeError, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use std::fmt;

pub(super) enum RowOutcome {
    Skip,
    IdOnly(String),
    Entry(Box<Permission>),
}

pub(super) struct PermissionRowSeed<'a> {
    pub(super) session: Option<&'a str>,
    pub(super) cap_reached: bool,
    pub(super) diff_budget: usize,
}

impl<'de, 'a> DeserializeSeed<'de> for PermissionRowSeed<'a> {
    type Value = RowOutcome;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_any(PermissionRowVisitor {
            session: self.session,
            cap_reached: self.cap_reached,
            diff_budget: self.diff_budget,
        })
    }
}

struct PermissionRowVisitor<'a> {
    session: Option<&'a str>,
    cap_reached: bool,
    diff_budget: usize,
}

impl<'de, 'a> Visitor<'de> for PermissionRowVisitor<'a> {
    type Value = RowOutcome;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("permission row")
    }

    fn visit_bool<E: DeError>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok(RowOutcome::Skip)
    }
    fn visit_i64<E: DeError>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok(RowOutcome::Skip)
    }
    fn visit_u64<E: DeError>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok(RowOutcome::Skip)
    }
    fn visit_f64<E: DeError>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok(RowOutcome::Skip)
    }
    fn visit_str<E: DeError>(self, _: &str) -> std::result::Result<Self::Value, E> {
        Ok(RowOutcome::Skip)
    }
    fn visit_unit<E: DeError>(self) -> std::result::Result<Self::Value, E> {
        Ok(RowOutcome::Skip)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(RowOutcome::Skip)
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut session_id: Option<String> = None;
        let mut id: Option<String> = None;
        let mut action: Option<(String, bool)> = None;
        let mut resources: Option<(Vec<String>, bool)> = None;
        let mut save: Option<(Vec<String>, bool)> = None;
        let mut message: Option<(String, bool)> = None;
        let mut part_id_upper = KeyIdField::Absent;
        let mut part_id_camel = KeyIdField::Absent;
        let mut metadata = Metadata::default();
        let mut source = SourceFields::default();

        while let Some(key) = map.next_key::<String>()? {
            if key == "sessionID" {
                if let Some(expected) = self.session {
                    let matched = map.next_value_seed(SessionMatchSeed { session: expected })?;
                    if !matched {
                        return Err(DeError::custom("foreign permission"));
                    }
                    session_id = Some(expected.to_owned());
                } else {
                    session_id = map
                        .next_value_seed(ValidIdSeed)?
                        .filter(|sid| sid != "global");
                }
                continue;
            }
            if key == "id" {
                id = map.next_value_seed(ValidIdSeed)?;
                continue;
            }
            if self.cap_reached {
                map.next_value::<IgnoredAny>()?;
                continue;
            }
            match key.as_str() {
                "action" => action = Some(map.next_value_seed(TruncatedStringSeed)?),
                "resources" => resources = Some(map.next_value_seed(ResourcesSeed)?),
                "save" => save = Some(map.next_value_seed(SavePatternsSeed)?),
                "message" => message = Some(map.next_value_seed(OptionalMessageSeed)?),
                "partID" => part_id_upper = map.next_value_seed(KeyIdSeed)?,
                "partId" => part_id_camel = map.next_value_seed(KeyIdSeed)?,
                "metadata" => metadata = map.next_value_seed(MetadataSeed(self.diff_budget))?,
                "source" => source = map.next_value_seed(SourceSeed)?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }

        let Some(session_id) = session_id else {
            if self.session.is_some() {
                return Err(DeError::custom("foreign permission"));
            }
            return Ok(RowOutcome::Skip);
        };
        let Some(id) = id else {
            return Ok(RowOutcome::Skip);
        };
        if self.cap_reached {
            return Ok(RowOutcome::IdOnly(id));
        }

        let mut bounded = false;
        let action = match action {
            Some((text, truncated)) => {
                bounded |= truncated;
                text
            }
            None => {
                bounded = true;
                String::new()
            }
        };
        let resources = match resources {
            Some((items, truncated)) => {
                bounded |= truncated;
                items
            }
            None => {
                bounded = true;
                Vec::new()
            }
        };
        let (save, save_bounded) = save.unwrap_or_else(|| (Vec::new(), false));
        bounded |= save_bounded;
        let can_save = !save_bounded && save.iter().any(|s| !s.trim().is_empty());
        let message = match message {
            Some((text, truncated)) => {
                bounded |= truncated;
                text
            }
            None => String::new(),
        };

        let call_slot = part_id_upper
            .or(part_id_camel)
            .or(metadata.part_id_upper)
            .or(metadata.part_id_camel)
            .or(source.id_as_valid);
        let explicit_tool = match (&source.message_id, &call_slot) {
            (Some(msg), KeyIdField::Valid(call)) => Some(ToolSource {
                message: msg.clone(),
                call: call.clone(),
            }),
            _ => None,
        };
        let fallback_tool = if source.is_tool {
            match (&source.message_id, &source.id_raw) {
                (Some(msg), Some(call)) => Some(ToolSource {
                    message: msg.clone(),
                    call: call.clone(),
                }),
                _ => None,
            }
        } else {
            None
        };

        let diff = match (metadata.diff, metadata.file_path.or(metadata.path)) {
            (Some(PermissionDiff::Source { .. }), Some(Err(()))) => {
                Some(PermissionDiff::Unavailable)
            }
            (Some(PermissionDiff::Source { text, path: file }), path) => {
                Some(PermissionDiff::Source {
                    text,
                    path: file.or_else(|| path.and_then(|path| path.ok())),
                })
            }
            (diff, _) => diff,
        };
        let mut detail =
            metadata
                .raw_review
                .parse_detail(&action, &resources, &save, metadata.is_object);
        if bounded && detail.is_some() {
            detail = Some(PermissionReviewDetail::Unavailable);
        }
        Ok(RowOutcome::Entry(Box::new(Permission {
            id,
            session_id,
            action,
            resources,
            save,
            message,
            supported: !bounded
                && diff != Some(PermissionDiff::Unavailable)
                && detail != Some(PermissionReviewDetail::Unavailable),
            can_save,
            tool: explicit_tool.or(fallback_tool),
            diff,
            detail,
            review_v2: false,
        })))
    }
}
