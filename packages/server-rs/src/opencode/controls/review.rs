//! Typed permission review projection and v2 proof verification on the Rust server.
use super::{
    JsonObject, PermissionReceiptFields,
    native_patch::{files_patch, json_string, nonempty},
    permission_missing, present_value,
    review_projection::{
        MAX_REVIEW_FIELD_BYTES, PermissionReviewDetail, RawReviewMetadata, insert_projected_detail_fields,
        is_valid_review_proof_v2, parse_bounded_string_array, review_proof_v2,
    },
};
use crate::{Error, opencode::upstream_error};
use axum::{Json, http::StatusCode as Status};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
    ser::SerializeMap,
};
use serde_json::{Map, Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::fmt;

#[derive(Clone, Copy)]
pub(crate) enum ReviewCheck<'a> {
    Reject,
    V2 { proof: &'a str, require_save: bool },
    V1(&'a str),
    Legacy(Option<&'a str>),
}

struct NonNullIgnoredSeed;

impl<'de> DeserializeSeed<'de> for NonNullIgnoredSeed {
    type Value = bool;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for NonNullIgnoredSeed {
    type Value = bool;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("any JSON value")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(true)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(true)
    }
}

pub(super) fn non_null_present<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    NonNullIgnoredSeed.deserialize(d)
}

struct RequiredFieldSeed;

impl<'de> DeserializeSeed<'de> for RequiredFieldSeed {
    type Value = bool;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for RequiredFieldSeed {
    type Value = bool;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("optional required boolean")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<bool, E> {
        Ok(true)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(true)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(true)
    }
}

#[derive(Default)]
pub(super) struct PatchFields {
    pub(super) diff: Option<Box<RawValue>>,
    pub(super) files: Option<Box<RawValue>>,
    pub(super) file_path: Option<Box<RawValue>>,
    pub(super) path: Option<Box<RawValue>>,
}

impl PatchFields {
    pub(super) fn fingerprint(&self) -> Option<String> {
        let diff = self.diff.as_deref().and_then(json_string).transpose().ok()?.filter(|text| nonempty(text));
        let (text, path) = if let Some(text) = diff {
            let path = self
                .file_path
                .as_deref()
                .and_then(json_string)
                .or_else(|| self.path.as_deref().and_then(json_string))
                .transpose()
                .ok()?;
            (text, path)
        } else if let Some(files) = &self.files {
            let Some(patch) = files_patch(files).ok()? else { return Some("none".into()) };
            patch
        } else {
            return Some("none".into());
        };
        let path = path.map_or_else(|| "-".into(), |path| format!("{:x}", Sha256::digest(path.as_bytes())));
        Some(format!("{:x}:{path}", Sha256::digest(text.as_bytes())))
    }
}

#[derive(Default)]
pub(super) struct PendingReviewMetadata {
    pub(super) is_object: bool,
    pub(super) part_id_upper: Option<Value>,
    pub(super) part_id_camel: Option<Value>,
    pub(super) patch: PatchFields,
    pub(super) raw_review: RawReviewMetadata,
}

impl<'de> Deserialize<'de> for PendingReviewMetadata {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct MetaVisitor;
        impl<'de> Visitor<'de> for MetaVisitor {
            type Value = PendingReviewMetadata;
            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("permission metadata")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = PendingReviewMetadata { is_object: true, ..PendingReviewMetadata::default() };
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "partID" => out.part_id_upper = Some(map.next_value::<Value>()?),
                        "partId" => out.part_id_camel = Some(map.next_value::<Value>()?),
                        "diff" => out.patch.diff = Some(map.next_value::<Box<RawValue>>()?),
                        "files" => out.patch.files = Some(map.next_value::<Box<RawValue>>()?),
                        "filePath" => out.patch.file_path = Some(map.next_value::<Box<RawValue>>()?),
                        "path" => out.patch.path = Some(map.next_value::<Box<RawValue>>()?),
                        "required" => {
                            if map.next_value_seed(RequiredFieldSeed)? {
                                out.raw_review.required_invalid = true;
                            }
                        }
                        "automation" | "unattended" | "trigger" | "command" | "code" | "tools" | "title"
                        | "provider" | "destination" | "visibility" => {
                            let raw = map.next_value::<Box<RawValue>>()?;
                            out.raw_review.capture_field(&key, raw);
                        }
                        _ => {
                            if map.next_value_seed(NonNullIgnoredSeed)? {
                                out.raw_review.has_unqualified_key = true;
                            }
                        }
                    }
                }
                Ok(out)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(PendingReviewMetadata::default())
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(PendingReviewMetadata::default())
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(PendingReviewMetadata::default())
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(PendingReviewMetadata::default())
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(PendingReviewMetadata::default())
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(PendingReviewMetadata::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(PendingReviewMetadata::default())
            }
        }
        d.deserialize_any(MetaVisitor)
    }
}

#[derive(Deserialize)]
struct PendingDetailEnvelope {
    data: Option<JsonObject<PermissionDetailFields>>,
}

#[derive(Deserialize)]
struct PermissionDetailFields {
    #[serde(default)]
    id: Value,
    #[serde(rename = "sessionID", default)]
    session_id: Value,
    #[serde(default)]
    action: Value,
    #[serde(default)]
    message: Value,
    #[serde(default)]
    resources: Value,
    #[serde(default)]
    save: Option<Value>,
    #[serde(default)]
    source: Value,
    #[serde(rename = "partID", default, deserialize_with = "present_value")]
    part_id_upper: Option<Value>,
    #[serde(rename = "partId", default, deserialize_with = "present_value")]
    part_id_camel: Option<Value>,
    #[serde(default)]
    metadata: PendingReviewMetadata,
}

struct ProjectedDetailMetadata {
    part_id_upper: Option<Value>,
    part_id_camel: Option<Value>,
    diff: Option<Box<RawValue>>,
    files: Option<Box<RawValue>>,
    file_path: Option<Box<RawValue>>,
    path: Option<Box<RawValue>>,
    review: Map<String, Value>,
}

impl ProjectedDetailMetadata {
    fn is_empty(&self) -> bool {
        self.part_id_upper.is_none()
            && self.part_id_camel.is_none()
            && self.diff.is_none()
            && self.files.is_none()
            && self.file_path.is_none()
            && self.path.is_none()
            && self.review.is_empty()
    }
}

impl Serialize for ProjectedDetailMetadata {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        if let Some(value) = &self.part_id_upper {
            map.serialize_entry("partID", value)?;
        }
        if let Some(value) = &self.part_id_camel {
            map.serialize_entry("partId", value)?;
        }
        if let Some(value) = &self.diff {
            map.serialize_entry("diff", value)?;
        }
        if let Some(value) = &self.files {
            map.serialize_entry("files", value)?;
        }
        if let Some(value) = &self.file_path {
            map.serialize_entry("filePath", value)?;
        }
        if let Some(value) = &self.path {
            map.serialize_entry("path", value)?;
        }
        for (key, value) in &self.review {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

#[derive(Serialize)]
struct ProjectedPermissionData {
    id: Value,
    #[serde(rename = "sessionID")]
    session_id: Value,
    action: Value,
    message: Value,
    resources: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    save: Option<Value>,
    source: Value,
    #[serde(rename = "partID", skip_serializing_if = "Option::is_none")]
    part_id_upper: Option<Value>,
    #[serde(rename = "partId", skip_serializing_if = "Option::is_none")]
    part_id_camel: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<ProjectedDetailMetadata>,
}

#[derive(Serialize)]
struct DataEnvelope<T> {
    data: T,
}

pub(super) fn project_permission_source(bytes: &[u8], session: &str, request: &str) -> Result<Vec<u8>, Error> {
    let JsonObject(body) =
        serde_json::from_slice::<JsonObject<PendingDetailEnvelope>>(bytes).map_err(|_| upstream_error())?;
    let JsonObject(row) = body.data.ok_or_else(upstream_error)?;
    if row.session_id != session || row.id != request {
        return Err(permission_missing(request));
    }
    let action = row.action.as_str().filter(|s| s.len() <= MAX_REVIEW_FIELD_BYTES);
    let resources = parse_bounded_string_array(Some(&row.resources), false);
    let save = parse_bounded_string_array(row.save.as_ref(), true);
    let is_guarded = action.is_some_and(|a| row.metadata.raw_review.is_guarded(a))
        || row.metadata.raw_review.has_automation_marker();
    let detail = match (action, resources.as_deref(), save.as_deref()) {
        (Some(action), Some(resources), Some(save)) => {
            row.metadata.raw_review.parse_detail(action, resources, save, row.metadata.is_object)
        }
        _ if is_guarded => Some(PermissionReviewDetail::Unavailable),
        _ => None,
    };
    let mut review_map = Map::new();
    insert_projected_detail_fields(&mut review_map, detail.as_ref());
    let projected_meta = ProjectedDetailMetadata {
        part_id_upper: row.metadata.part_id_upper,
        part_id_camel: row.metadata.part_id_camel,
        diff: row.metadata.patch.diff,
        files: row.metadata.patch.files,
        file_path: row.metadata.patch.file_path,
        path: row.metadata.patch.path,
        review: review_map,
    };
    let projected = ProjectedPermissionData {
        id: row.id,
        session_id: row.session_id,
        action: row.action,
        message: row.message,
        resources: row.resources,
        save: row.save,
        source: row.source,
        part_id_upper: row.part_id_upper,
        part_id_camel: row.part_id_camel,
        metadata: (!projected_meta.is_empty()).then_some(projected_meta),
    };
    serde_json::to_vec(&DataEnvelope { data: projected }).map_err(|_| upstream_error())
}

pub(super) fn verify_pending_review(
    row: &PermissionReceiptFields<PendingReviewMetadata>,
    session: &str,
    request: &str,
    review: ReviewCheck<'_>,
) -> Result<(), Error> {
    let metadata = row.metadata.as_ref();
    let action = row.action.as_str().filter(|s| s.len() <= MAX_REVIEW_FIELD_BYTES);
    let resources = parse_bounded_string_array(Some(&row.resources), false);
    let save = parse_bounded_string_array(row.save.as_ref(), true);
    let is_guarded = action == Some("artifact_publish")
        || metadata.is_some_and(|m| {
            m.raw_review.has_automation_marker() || action.is_some_and(|a| m.raw_review.is_guarded(a))
        });

    match review {
        ReviewCheck::Reject => Ok(()),
        ReviewCheck::V2 { proof, require_save } => {
            let changed = || (Status::CONFLICT, Json(json!({"error":"permission_review_changed"})));
            if !is_valid_review_proof_v2(proof) {
                return Err(changed());
            }
            let (Some(action), Some(resources), Some(save)) = (action, resources.as_deref(), save.as_deref()) else {
                return Err(changed());
            };
            if require_save && !save.iter().any(|s| !s.trim().is_empty()) {
                return Err(changed());
            }
            let Some(diff_fp) = metadata.map_or_else(|| Some("none".into()), |m| m.patch.fingerprint()) else {
                return Err(changed());
            };
            let detail = match metadata {
                Some(m) => m.raw_review.parse_detail(action, resources, save, m.is_object),
                None if action == "artifact_publish" => Some(PermissionReviewDetail::Unavailable),
                None => None,
            };
            let current = review_proof_v2(session, request, action, resources, save, &diff_fp, detail.as_ref());
            if current.as_deref() != Some(proof) {
                return Err(changed());
            }
            Ok(())
        }
        ReviewCheck::V1(expected) => {
            if is_guarded {
                return Err((Status::CONFLICT, Json(json!({"error":"permission_review_required"}))));
            }
            let current = metadata
                .map_or_else(|| Some("none".into()), |m| m.patch.fingerprint())
                .map(|patch| format!("{:x}", Sha256::digest(format!("{session}\0{request}\0{patch}"))));
            if current.as_deref() != Some(expected) {
                return Err((Status::CONFLICT, Json(json!({"error":"permission_diff_changed"}))));
            }
            Ok(())
        }
        ReviewCheck::Legacy(expected) => {
            if is_guarded {
                return Err((Status::CONFLICT, Json(json!({"error":"permission_review_required"}))));
            }
            if let Some(expected) = expected {
                let current = metadata
                    .map_or_else(|| Some("none".into()), |m| m.patch.fingerprint())
                    .map(|patch| format!("{:x}", Sha256::digest(format!("{session}\0{request}\0{patch}"))));
                if current.as_deref() != Some(expected) {
                    return Err((Status::CONFLICT, Json(json!({"error":"permission_diff_changed"}))));
                }
            }
            Ok(())
        }
    }
}
