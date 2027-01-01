//! Editing an upcoming Mission task step via `PATCH missions/v3/{mission}/steps/{step}`.
use super::directory::{JS_MAX, TRANSFERS, panel_id};
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
    runtime::timeout,
};
use reqwest::{StatusCode, Url};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const MUTATION_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStepRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

impl UpdateStepRequest {
    pub fn validate(&self) -> Result<()> {
        if self.title.is_none() && self.brief.is_none() && self.role.is_none() {
            return Err("empty Mission step edit".into());
        }
        if self
            .expected_revision
            .is_some_and(|rev| !(1..=JS_MAX).contains(&rev))
        {
            return Err("invalid Mission step revision".into());
        }
        if self.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
            return Err("invalid Mission step title".into());
        }
        if self.role.as_deref().is_some_and(|r| r.trim().is_empty()) {
            return Err("invalid Mission step role".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateStepOutcome {
    Saved { revision: u64 },
    RevisionConflict,
    NotEditable { message: Option<String> },
    StepNotFound,
    MissionNotFound,
    Invalid { message: Option<String> },
    Forbidden,
    AuthExpired,
    Uncertain,
}

fn valid_step_target(id: &str) -> bool {
    panel_id(id) && !matches!(id, "." | "..") && !id.chars().any(char::is_control)
}

fn error_code(body: &Value) -> Option<&str> {
    body.get("code").and_then(Value::as_str)
}

fn error_message(body: &Value) -> Option<String> {
    body.get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn settle_update_step(status: StatusCode, body: &Value) -> UpdateStepOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return UpdateStepOutcome::AuthExpired;
    }
    if status.is_success() {
        let revision = body
            .get("revision")
            .or_else(|| body.get("mission").and_then(|m| m.get("revision")))
            .and_then(Value::as_u64)
            .filter(|rev| (1..=JS_MAX).contains(rev));
        return revision
            .map(|revision| UpdateStepOutcome::Saved { revision })
            .unwrap_or(UpdateStepOutcome::Uncertain);
    }
    match status {
        StatusCode::FORBIDDEN => UpdateStepOutcome::Forbidden,
        StatusCode::BAD_REQUEST => UpdateStepOutcome::Invalid {
            message: error_message(body),
        },
        StatusCode::NOT_FOUND => match error_code(body) {
            Some("step-not-found") => UpdateStepOutcome::StepNotFound,
            Some("mission-not-found") => UpdateStepOutcome::MissionNotFound,
            _ => UpdateStepOutcome::Uncertain,
        },
        StatusCode::CONFLICT => match error_code(body) {
            Some("revision-conflict") => UpdateStepOutcome::RevisionConflict,
            Some("step-not-editable") => UpdateStepOutcome::NotEditable {
                message: error_message(body),
            },
            _ => UpdateStepOutcome::Uncertain,
        },
        _ => UpdateStepOutcome::Uncertain,
    }
}

impl Backend {
    pub async fn update_mission_step(
        &self,
        mission_id: &str,
        step_key: &str,
        request: &UpdateStepRequest,
    ) -> Result<UpdateStepOutcome> {
        request.validate()?;
        if !valid_id(&self.workspace)
            || !valid_step_target(mission_id)
            || !valid_step_target(step_key)
        {
            return Err("invalid Mission step update target".into());
        }
        let mut url = Url::parse(&self.base)?;
        url.path_segments_mut()
            .map_err(|()| "invalid Mission backend URL")?
            .pop_if_empty()
            .extend([
                "api",
                "workspaces",
                self.workspace.as_str(),
                "missions",
                "v3",
                mission_id,
                "steps",
                step_key,
            ]);
        let settled = timeout(MUTATION_TIMEOUT, async {
            let response = self.client.patch(url).json(request).send().await.ok()?;
            let status = response.status();
            let body = read_json_limited(response, TRANSFERS)
                .await
                .unwrap_or(Value::Null);
            Some(settle_update_step(status, &body))
        })
        .await
        .flatten();
        Ok(settled.unwrap_or(UpdateStepOutcome::Uncertain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validate_accepts_partial_edits_and_rejects_empty_or_invalid_inputs() {
        UpdateStepRequest {
            title: Some("New title".into()),
            ..Default::default()
        }
        .validate()
        .unwrap();
        UpdateStepRequest {
            brief: Some(String::new()),
            ..Default::default()
        }
        .validate()
        .unwrap();
        UpdateStepRequest {
            role: Some("validator".into()),
            expected_revision: Some(3),
            ..Default::default()
        }
        .validate()
        .unwrap();

        assert!(UpdateStepRequest::default().validate().is_err());
        assert!(
            UpdateStepRequest {
                title: Some("   ".into()),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            UpdateStepRequest {
                role: Some(" \t ".into()),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            UpdateStepRequest {
                brief: Some("ok".into()),
                expected_revision: Some(0),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            UpdateStepRequest {
                brief: Some("ok".into()),
                expected_revision: Some(JS_MAX + 1),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn settle_update_step_covers_all_status_and_error_codes() {
        assert_eq!(
            settle_update_step(StatusCode::OK, &json!({ "revision": 12 })),
            UpdateStepOutcome::Saved { revision: 12 }
        );
        assert_eq!(
            settle_update_step(StatusCode::OK, &json!({ "mission": { "revision": 9 } })),
            UpdateStepOutcome::Saved { revision: 9 }
        );
        assert_eq!(
            settle_update_step(StatusCode::OK, &json!({ "revision": 0 })),
            UpdateStepOutcome::Uncertain
        );
        assert_eq!(
            settle_update_step(StatusCode::OK, &json!({})),
            UpdateStepOutcome::Uncertain
        );
        assert_eq!(
            settle_update_step(
                StatusCode::CONFLICT,
                &json!({ "code": "revision-conflict", "error": "Stale" })
            ),
            UpdateStepOutcome::RevisionConflict
        );
        assert_eq!(
            settle_update_step(
                StatusCode::CONFLICT,
                &json!({ "code": "step-not-editable", "error": " Step already started " })
            ),
            UpdateStepOutcome::NotEditable {
                message: Some("Step already started".into())
            }
        );
        assert_eq!(
            settle_update_step(
                StatusCode::CONFLICT,
                &json!({ "error": "Workspace changed during Mission request" })
            ),
            UpdateStepOutcome::Uncertain
        );
        assert_eq!(
            settle_update_step(
                StatusCode::CONFLICT,
                &json!({ "code": "control-pending", "error": "busy" })
            ),
            UpdateStepOutcome::Uncertain
        );
        assert_eq!(
            settle_update_step(StatusCode::CONFLICT, &json!({})),
            UpdateStepOutcome::Uncertain
        );
        assert_eq!(
            settle_update_step(StatusCode::CONFLICT, &Value::Null),
            UpdateStepOutcome::Uncertain
        );
        assert_eq!(
            settle_update_step(StatusCode::NOT_FOUND, &json!({ "code": "step-not-found" })),
            UpdateStepOutcome::StepNotFound
        );
        assert_eq!(
            settle_update_step(
                StatusCode::NOT_FOUND,
                &json!({ "code": "mission-not-found" })
            ),
            UpdateStepOutcome::MissionNotFound
        );
        assert_eq!(
            settle_update_step(StatusCode::NOT_FOUND, &json!({})),
            UpdateStepOutcome::Uncertain
        );
        assert_eq!(
            settle_update_step(StatusCode::BAD_REQUEST, &json!({ "error": "Bad role" })),
            UpdateStepOutcome::Invalid {
                message: Some("Bad role".into())
            }
        );
        assert_eq!(
            settle_update_step(StatusCode::FORBIDDEN, &json!({})),
            UpdateStepOutcome::Forbidden
        );
        assert_eq!(
            settle_update_step(StatusCode::UNAUTHORIZED, &json!({})),
            UpdateStepOutcome::AuthExpired
        );
        assert_eq!(
            settle_update_step(StatusCode::BAD_GATEWAY, &json!({})),
            UpdateStepOutcome::Uncertain
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn update_mission_step_patches_encoded_path_and_rejects_bad_targets() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let replies = [
                    (200, json!({ "id": "msn_1", "revision": 8 }).to_string()),
                    (
                        409,
                        json!({ "code": "revision-conflict", "error": "Stale" }).to_string(),
                    ),
                    (
                        409,
                        json!({ "error": "Workspace changed during Mission request" }).to_string(),
                    ),
                ];
                let mut seen = Vec::new();
                for (status, body) in replies {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = stream.read(&mut buf).await.unwrap();
                        assert!(n > 0, "unexpected EOF reading request headers");
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let headers = String::from_utf8_lossy(&raw[..header_end]);
                    let content_len = headers
                        .lines()
                        .find_map(|line| {
                            let (name, val) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| val.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let n = stream.read(&mut buf).await.unwrap();
                        assert!(n > 0, "unexpected EOF reading request body");
                        raw.extend_from_slice(&buf[..n]);
                    }
                    seen.push(String::from_utf8_lossy(&raw).into_owned());
                    let response = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
                seen
            });
            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "ws_1".into();

            let req = UpdateStepRequest {
                expected_revision: Some(7),
                brief: Some("Updated brief".into()),
                ..Default::default()
            };
            for (mission, step) in [
                ("msn_1", "bad\nkey"),
                ("msn_1", "."),
                ("msn_1", ".."),
                ("..", "step 1"),
            ] {
                assert!(
                    backend
                        .update_mission_step(mission, step, &req)
                        .await
                        .is_err()
                );
            }
            assert_eq!(
                backend
                    .update_mission_step("msn_1", "step 1", &req)
                    .await
                    .unwrap(),
                UpdateStepOutcome::Saved { revision: 8 }
            );
            assert_eq!(
                backend
                    .update_mission_step("msn_1", "step 1", &req)
                    .await
                    .unwrap(),
                UpdateStepOutcome::RevisionConflict
            );
            assert_eq!(
                backend
                    .update_mission_step("msn_1", "a/b?c#d", &req)
                    .await
                    .unwrap(),
                UpdateStepOutcome::Uncertain
            );

            let seen = server.await.unwrap();
            assert!(
                seen[0].starts_with("PATCH /api/workspaces/ws_1/missions/v3/msn_1/steps/step%201 ")
            );
            assert!(
                seen[2].starts_with(
                    "PATCH /api/workspaces/ws_1/missions/v3/msn_1/steps/a%2Fb%3Fc%23d "
                )
            );
            let body: Value =
                serde_json::from_str(seen[0].split_once("\r\n\r\n").unwrap().1).unwrap();
            assert_eq!(
                body,
                json!({ "expectedRevision": 7, "brief": "Updated brief" })
            );
        });
    }
}
