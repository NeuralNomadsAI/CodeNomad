//! Session-scoped control admission beside the ordinary workspace relay.
use crate::{
    App, Error,
    opencode::{Endpoint, proof_read::ProofReadBudget, read_json, upstream_error},
};
use axum::{
    Json,
    http::{Method, StatusCode as Status},
};
use futures_util::{StreamExt, TryStreamExt};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeOwned, IgnoredAny, MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_json::{Map, Value, json, value::RawValue};
use std::{
    fmt,
    io::{self, BufReader, Read},
    marker::PhantomData,
};
use tokio_util::{
    io::{StreamReader, SyncIoBridge},
    sync::CancellationToken,
};

mod denial;
// This module follows the client workspace's rustfmt settings.
#[rustfmt::skip]
#[path = "../../../../crates/codenomad-client/src/agent_permissions/native_patch.rs"]
mod native_patch;
mod review;
// This module follows the client workspace's rustfmt settings.
#[rustfmt::skip]
#[path = "../../../../crates/codenomad-client/src/agent_permissions/review_projection.rs"]
mod review_projection;
#[cfg(test)]
mod review_tests;

pub(crate) use review::ReviewCheck;
use review::{NonNullIgnoredSeed, PendingReviewMetadata, project_permission_source, verify_pending_review};
use review_projection::MAX_REVIEW_FIELD_BYTES;
pub(crate) use review_projection::{REVIEW_V2_HEADER, is_valid_review_proof_v2};

#[derive(Deserialize)]
#[serde(bound(deserialize = "M: Deserialize<'de>"))]
struct PendingPermission<M> {
    #[serde(rename = "_tag", default)]
    tag: Value,
    data: Option<JsonObject<PermissionReceiptFields<M>>>,
}

struct JsonObject<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for JsonObject<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_map(ObjectVisitor(PhantomData))
    }
}

struct ObjectVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
    type Value = JsonObject<T>;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(JsonObject)
    }
}

fn optional_object<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Optional<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Optional<T> {
        type Value = Option<T>;
        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            out.write_str("optional permission metadata")
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map)).map(Some)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
    }
    d.deserialize_any(Optional(PhantomData))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PermissionReceiptFields<M> {
    #[serde(default)]
    id: Value,
    #[serde(rename = "sessionID", default)]
    session_id: Value,
    #[serde(default)]
    pub(super) action: Value,
    #[serde(default)]
    message: Value,
    #[serde(default)]
    pub(super) resources: Value,
    #[serde(default, skip_serializing)]
    pub(super) save: Option<Value>,
    #[serde(default)]
    source: Value,
    #[serde(skip_serializing)]
    pub(super) metadata: Option<M>,
}

const PERMISSION_BYTES: usize = 128 * 1024 * 1024;
const PERMISSION_QUEUE_BYTES: u64 = 256 * 1024 * 1024;

async fn read_control_json<T: DeserializeOwned + Send + 'static>(
    response: reqwest::Response,
    limit: u64,
) -> Result<T, Error> {
    let cancel = CancellationToken::new();
    let _cancel_on_drop = cancel.clone().drop_guard();
    let stream = response.bytes_stream().map_err(io::Error::other).take_until(cancel.cancelled_owned());
    let response = StreamReader::new(Box::pin(stream));
    let mut body = BufReader::new(SyncIoBridge::new(response).take(limit + 1));
    tokio::task::spawn_blocking(move || {
        let output = serde_json::from_reader(&mut body).map_err(|_| upstream_error())?;
        if body.get_ref().limit() == 0 {
            return Err(upstream_error());
        }
        Ok(output)
    })
    .await
    .map_err(|_| upstream_error())?
}

async fn read_pending_permission(
    response: reqwest::Response,
    request: &str,
    session: &str,
    review: ReviewCheck<'_>,
) -> Result<Value, Error> {
    let status = response.status();
    let wire_limit = match review {
        ReviewCheck::Reject | ReviewCheck::Legacy(None) => 2 * 1024 * 1024,
        ReviewCheck::V2 { .. } | ReviewCheck::V1(_) | ReviewCheck::Legacy(Some(_)) => PERMISSION_BYTES as u64,
    };
    let JsonObject(permission) =
        read_control_json::<JsonObject<PendingPermission<PendingReviewMetadata>>>(response, wire_limit).await?;
    let missing = || permission_missing(request);
    if status == Status::NOT_FOUND && permission.tag == "PermissionNotFoundError" {
        return Err(missing());
    }
    if !status.is_success() {
        return Err(upstream_error());
    }
    let JsonObject(row) = permission.data.ok_or_else(|| upstream_error())?;
    if row.id != request || row.session_id != session {
        return Err(missing());
    }
    verify_pending_review(&row, session, request, review)?;
    Ok(json!(row))
}

fn permission_missing(request: &str) -> Error {
    (
        Status::NOT_FOUND,
        Json(json!({"_tag":"PermissionNotFoundError","requestID":request,
        "message":"Permission is no longer pending for this session"})),
    )
}

async fn read_denial(response: reqwest::Response, request: &str, session: &str) -> Result<Value, Error> {
    let cancel = CancellationToken::new();
    let _cancel_on_drop = cancel.clone().drop_guard();
    let stream = response.bytes_stream().map_err(io::Error::other).take_until(cancel.cancelled_owned());
    let response = StreamReader::new(Box::pin(stream));
    let body = BufReader::new(SyncIoBridge::new(response).take(PERMISSION_QUEUE_BYTES));
    let row = tokio::task::spawn_blocking(move || denial::decode(body))
        .await
        .map_err(|_| upstream_error())?
        .map_err(|_| upstream_error())?;
    if row["id"] != request || row["sessionID"] != session {
        return Err(permission_missing(request));
    }
    Ok(row)
}

pub(crate) async fn permission_source(
    response: reqwest::Response,
    session: &str,
    request: &str,
) -> Result<Vec<u8>, Error> {
    let bytes = super::read_bytes(response, PERMISSION_BYTES).await.map_err(|_| upstream_error())?;
    let session = session.to_owned();
    let request = request.to_owned();
    tokio::task::spawn_blocking(move || project_permission_source(&bytes, &session, &request))
        .await
        .map_err(|_| upstream_error())?
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn present_value<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Serialize, Deserialize)]
struct PermissionSummary {
    #[serde(default)]
    id: Value,
    #[serde(rename = "sessionID", default)]
    session: Value,
    #[serde(default)]
    action: Value,
    #[serde(default)]
    message: Value,
    #[serde(default)]
    resources: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    save: Option<Value>,
    #[serde(default)]
    source: Value,
    #[serde(rename = "partID", default, deserialize_with = "present_value", skip_serializing_if = "Option::is_none")]
    part_id_upper: Option<Value>,
    #[serde(rename = "partId", default, deserialize_with = "present_value", skip_serializing_if = "Option::is_none")]
    part_id_camel: Option<Value>,
    #[serde(default, deserialize_with = "optional_object")]
    metadata: Option<PatchSummary>,
}

#[derive(Default, Serialize)]
struct PatchSummary {
    #[serde(rename = "partID", skip_serializing_if = "Option::is_none")]
    part_id_upper: Option<Value>,
    #[serde(rename = "partId", skip_serializing_if = "Option::is_none")]
    part_id_camel: Option<Value>,
    #[serde(skip_serializing)]
    has_patch: bool,
    #[serde(skip_serializing)]
    automation: bool,
    #[serde(skip_serializing)]
    unattended: bool,
    #[serde(skip_serializing)]
    input: Option<Box<RawValue>>,
    #[serde(rename = "codenomadPatchDeferred")]
    deferred: bool,
    #[serde(rename = "codenomadReviewDeferred", skip_serializing_if = "is_false")]
    review_deferred: bool,
}

impl<'de> Deserialize<'de> for PatchSummary {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct PatchSummaryVisitor;
        impl<'de> Visitor<'de> for PatchSummaryVisitor {
            type Value = PatchSummary;
            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("permission summary metadata")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = PatchSummary::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "partID" => out.part_id_upper = Some(map.next_value::<Value>()?),
                        "partId" => out.part_id_camel = Some(map.next_value::<Value>()?),
                        "diff" | "files" => out.has_patch |= map.next_value_seed(NonNullIgnoredSeed)?,
                        "automation" => out.automation |= map.next_value_seed(NonNullIgnoredSeed)?,
                        "unattended" => out.unattended |= map.next_value_seed(NonNullIgnoredSeed)?,
                        "input" => out.input = Some(map.next_value()?),
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(out)
            }
        }
        d.deserialize_map(PatchSummaryVisitor)
    }
}

/// The message of a request to act on OpenCode itself, with what the agent sends. The longest value comes last, the
/// only one a long request cuts. `None` for other tools: their arguments stay out.
pub(crate) fn opencode_request_message(
    action: &Value,
    resources: &Value,
    message: &Value,
    input: &Map<String, Value>,
) -> Option<Value> {
    let action = action.as_str()?;
    let message = message.as_str().unwrap_or_default();
    if action != "opencode_api" && !action.starts_with("opencode_session_") || message.len() > MAX_REVIEW_FIELD_BYTES {
        return None;
    }
    let shown = |value: &Value| resources.as_array().is_some_and(|resources| resources.contains(value));
    let mut lines: Vec<String> = input
        .iter()
        .filter(|(_, value)| !shown(value))
        .map(|(key, value)| match value {
            Value::String(value) => format!("{key}: {value}"),
            value => format!("{key}: {value}"),
        })
        .collect();
    lines.sort_by_key(String::len);
    if !message.is_empty() {
        lines.insert(0, message.to_owned());
    }
    let mut text = lines.join("\n");
    if text.len() > MAX_REVIEW_FIELD_BYTES {
        text.truncate(text.floor_char_boundary(MAX_REVIEW_FIELD_BYTES - '…'.len_utf8()));
        text.push('…');
    }
    Some(text.into())
}

fn show_opencode_request(row: &mut PermissionSummary) {
    if let Some(input) = row.metadata.as_mut().and_then(|metadata| metadata.input.take())
        && let Ok(input) = serde_json::from_str(input.get())
        && let Some(message) = opencode_request_message(&row.action, &row.resources, &row.message, &input)
    {
        row.message = message;
    }
}

pub(crate) async fn summarize_pending_permissions(response: reqwest::Response, session: &str) -> Result<Value, Error> {
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct SummaryRow(#[serde(deserialize_with = "optional_object")] Option<PermissionSummary>);
    #[derive(Deserialize)]
    struct List {
        data: Vec<SummaryRow>,
    }
    let JsonObject(list) = read_control_json::<JsonObject<List>>(response, PERMISSION_QUEUE_BYTES).await?;
    let mut rows = Vec::new();
    for SummaryRow(row) in list.data {
        let Some(mut row) = row else { continue };
        if row.session != session {
            return Err(upstream_error());
        }
        show_opencode_request(&mut row);
        let is_artifact = row.action.as_str() == Some("artifact_publish");
        let has_automation = row.metadata.as_ref().is_some_and(|m| m.automation || m.unattended);
        if let Some(metadata) = &mut row.metadata {
            metadata.deferred = metadata.has_patch;
            metadata.review_deferred = is_artifact || has_automation;
        } else if is_artifact {
            row.metadata = Some(PatchSummary { review_deferred: true, ..PatchSummary::default() });
        }
        rows.push(row);
    }
    Ok(json!({"data": rows}))
}

#[derive(Clone, Copy)]
pub(crate) enum Control<'a> {
    Interrupt,
    Permission(&'a str),
    FormReply(&'a str),
    FormCancel(&'a str),
}

pub(crate) fn is_global_form(route: &str, method: &Method) -> bool {
    let Some(rest) = route.strip_prefix("/api/session/global/form/") else {
        return false;
    };
    match method {
        &Method::POST => rest.strip_suffix("/reply").is_some_and(|id| !id.is_empty() && !id.contains('/')),
        &Method::DELETE => !rest.is_empty() && !rest.contains('/'),
        _ => false,
    }
}

pub(crate) fn classify<'a>(route: &'a str, method: &Method) -> Option<Control<'a>> {
    let mut parts = route.strip_prefix("/api/session/")?.split('/');
    let session = parts.next()?;
    if matches!(session, "" | "active") {
        return None;
    }
    if session == "global" {
        return match (method, parts.next(), parts.next(), parts.next(), parts.next()) {
            (&Method::POST, Some("form"), Some(id), Some("reply"), None) if !id.is_empty() => {
                Some(Control::FormReply(id))
            }
            (&Method::DELETE, Some("form"), Some(id), None, None) if !id.is_empty() => Some(Control::FormCancel(id)),
            _ => None,
        };
    }
    match (method, parts.next(), parts.next(), parts.next(), parts.next()) {
        (&Method::POST, Some("interrupt"), None, None, None) => Some(Control::Interrupt),
        (&Method::POST, Some("permission"), Some(id), Some("reply"), None) if !id.is_empty() => {
            Some(Control::Permission(id))
        }
        (&Method::POST, Some("form"), Some(id), Some("reply"), None) if !id.is_empty() => Some(Control::FormReply(id)),
        (&Method::DELETE, Some("form"), Some(id), None, None) if !id.is_empty() => Some(Control::FormCancel(id)),
        _ => None,
    }
}

pub(crate) fn invalid(message: &str) -> Error {
    (Status::BAD_REQUEST, Json(json!({ "error": message, "message": message })))
}

impl Control<'_> {
    pub(crate) fn validate(self, input: &Value, target: &reqwest::Url) -> Result<(), Error> {
        let data = input.as_object().ok_or_else(|| invalid("Invalid session control"))?;
        let fields = |allowed: &[&str]| data.keys().all(|key| allowed.contains(&key.as_str()));
        match self {
            Self::Interrupt => {
                let mut resume = target.query_pairs().filter(|(key, _)| key == "resume");
                if !fields(&["resume"])
                    || data.get("resume").is_some_and(|value| !value.is_boolean())
                    || resume.next().is_some_and(|(_, value)| !matches!(value.as_ref(), "true" | "false"))
                    || resume.next().is_some()
                {
                    return Err(invalid("Invalid interruption request"));
                }
            }
            Self::Permission(_) => {
                if !fields(&["decision", "message"])
                    || !matches!(input["decision"].as_str(), Some("once" | "always" | "reject"))
                    || data.get("message").is_some_and(|v| v.as_str().is_none_or(|s| s.encode_utf16().count() > 4096))
                {
                    return Err(invalid("Invalid permission decision"));
                }
            }
            Self::FormReply(_) if !fields(&["answer"]) => return Err(invalid("Invalid question request")),
            Self::FormCancel(_) if !data.is_empty() => return Err(invalid("Invalid question request")),
            _ => {}
        }
        Ok(())
    }

    pub(crate) async fn pending(
        self,
        app: &App,
        endpoint: &Endpoint,
        session: &str,
        review: ReviewCheck<'_>,
        compact_rejection: bool,
        budget: &ProofReadBudget,
    ) -> Result<Option<Value>, Error> {
        let (kind, request) = match self {
            Self::Interrupt => return Ok(None),
            Self::Permission(id) => ("permission", id),
            Self::FormReply(id) | Self::FormCancel(id) => ("form", id),
        };
        let mut url = endpoint.url.clone();
        url.path_segments_mut()
            .map_err(|_| upstream_error())?
            .clear()
            .extend(["api", "session", session, kind, request]);
        budget
            .get(&app.native, endpoint, url, |response| async move {
                Ok(self.pending_response(response, request, session, review, compact_rejection).await)
            })
            .await
            .map_err(|_| upstream_error())?
    }

    async fn pending_response(
        self,
        response: reqwest::Response,
        request: &str,
        session: &str,
        review: ReviewCheck<'_>,
        compact_rejection: bool,
    ) -> Result<Option<Value>, Error> {
        let status = response.status();
        if matches!(self, Self::Permission(_)) {
            if compact_rejection && status.is_success() {
                return read_denial(response, request, session).await.map(Some);
            }
            return read_pending_permission(response, request, session, review).await.map(Some);
        }
        let missing = json!({"_tag":"FormNotFoundError","id":request,
            "message":"Question is no longer pending for this session"});
        let value = read_json(response, 2 * 1024 * 1024).await.map_err(|_| upstream_error())?;
        if status == Status::NOT_FOUND && value["_tag"] == "FormNotFoundError" {
            return Err((Status::NOT_FOUND, Json(missing)));
        }
        if !status.is_success() {
            return Err(upstream_error());
        }
        let row = &value["data"];
        if !row.is_object() {
            return Err(upstream_error());
        }
        if row["id"] != request || row["sessionID"] != session {
            return Err((Status::NOT_FOUND, Json(missing)));
        }
        if row.get("state").is_none_or(Value::is_null) {
            return Err(upstream_error());
        }
        if row["state"]["status"] != "pending" {
            return Err((
                Status::CONFLICT,
                Json(json!({"_tag":"FormAlreadySettledError","id":request,
                "message":"Question is no longer pending for this session"})),
            ));
        }
        Ok(None)
    }
}

#[test]
fn a_missing_diff_has_no_path_identity() {
    let proof: PendingReviewMetadata = serde_json::from_str(r#"{"diff":"","path":"\uD800"}"#).unwrap();
    assert_eq!(proof.patch.fingerprint().as_deref(), Some("none"));
    let proof: PendingReviewMetadata = serde_json::from_str(r#"{"diff":"+new","path":"\uD800"}"#).unwrap();
    assert!(proof.patch.fingerprint().is_none());
}

#[test]
fn permission_admission_requires_objects_at_both_levels() {
    for malformed in [r#"[null,{"id":"p","sessionID":"s"}]"#, r#"{"data":["p","s"]}"#] {
        assert!(serde_json::from_str::<JsonObject<PendingPermission<IgnoredAny>>>(malformed).is_err());
    }
}

#[test]
fn controls_validate_the_native_query_and_exact_body_fields() {
    let url = |query| reqwest::Url::parse(&format!("http://localhost/?{query}")).unwrap();
    let route = "/api/session/s/interrupt";
    let interrupt = classify(route, &Method::POST).unwrap();
    for query in ["", "resume=true", "resume=false"] {
        assert!(interrupt.validate(&json!({}), &url(query)).is_ok());
    }
    for query in ["resume=no", "resume=false&resume=true"] {
        assert_eq!(interrupt.validate(&json!({}), &url(query)).unwrap_err().0, Status::BAD_REQUEST);
    }
    let permission = classify("/api/session/s/permission/p/reply", &Method::POST).unwrap();
    assert!(permission.validate(&json!({"decision":"reject","message":"reason"}), &url("")).is_ok());
    assert!(permission.validate(&json!({"decision":["once"]}), &url("")).is_err());
    assert!(permission.validate(&json!({"decision":"once","message":"💡".repeat(2049)}), &url("")).is_err());
    let cancel = classify("/api/session/s/form/q", &Method::DELETE).unwrap();
    assert!(cancel.validate(&json!({"extra":true}), &url("")).is_err());
    assert!(classify("/api/session/s/form/q/reply/extra", &Method::POST).is_none());
}

#[test]
fn permission_summary_preserves_save_when_present_and_omits_when_absent() {
    let with_save: PermissionSummary = serde_json::from_value(json!({
        "id": "p-1",
        "sessionID": "s-1",
        "action": "bash",
        "resources": ["echo hi"],
        "save": ["*"]
    }))
    .unwrap();
    let encoded = serde_json::to_value(&with_save).unwrap();
    assert_eq!(encoded["save"], json!(["*"]));

    let without_save: PermissionSummary = serde_json::from_value(json!({
        "id": "p-2",
        "sessionID": "s-1",
        "action": "bash",
        "resources": ["echo hi"]
    }))
    .unwrap();
    let encoded = serde_json::to_value(&without_save).unwrap();
    assert!(encoded.get("save").is_none());
}

#[test]
fn a_request_to_act_on_opencode_shows_what_is_sent_and_other_tools_stay_private() {
    let shown = |action: &str, message: &str, input: Value| {
        let mut row: PermissionSummary = serde_json::from_value(json!({
            "id": "p", "sessionID": "s", "action": action, "message": message,
            "resources": ["ses_other"], "metadata": {"input": input}
        }))
        .unwrap();
        show_opencode_request(&mut row);
        let row = serde_json::to_value(&row).unwrap();
        assert!(row["metadata"].get("input").is_none());
        row["message"].as_str().unwrap().to_owned()
    };
    let prompt = json!({"sessionID": "ses_other", "text": "Stop\nnow"});
    assert_eq!(shown("opencode_session_prompt", "", prompt.clone()), "text: Stop\nnow");
    assert_eq!(shown("opencode_api", "Note", json!({"method": "POST"})), "Note\nmethod: POST");
    assert_eq!(shown("docs_search", "Note", prompt), "Note");
    let long = json!({"prompt": "é".repeat(MAX_REVIEW_FIELD_BYTES), "title": "Review"});
    let long = shown("opencode_session_create", "", long);
    assert!(long.len() <= MAX_REVIEW_FIELD_BYTES && long.ends_with('…'));
    assert!(long.starts_with("title: Review\nprompt: é"));
}
