use super::CONTROL_READ_BUDGET;
use super::decode::forms;
use super::pending_accumulator::PendingRequestsOutcome;
use super::types::{Action, Form, FormOwner, FormReplyOutcome, PermissionDiff, Snapshot};
use crate::agent_permissions::review_projection::{
    PermissionReviewDetail, REVIEW_V2_HEADER, review_proof_v2,
};
use crate::{
    backend::Backend,
    history::{Result, valid_id},
};
use futures_lite::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

// Allow transport headroom beyond the relay's 20 s admission deadline.
const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

impl Backend {
    async fn pending_forms_for_owner(&self, owner: &FormOwner) -> Result<Vec<Form>> {
        match owner {
            FormOwner::Session => forms(
                &self
                    .control_get(&format!("session/{}/form", self.session))
                    .await?,
                &self.session,
            ),
            FormOwner::OtherSession(session_id) => {
                if !valid_id(session_id) {
                    return Err("invalid session id".into());
                }
                forms(
                    &self
                        .control_get(&format!("session/{session_id}/form"))
                        .await?,
                    session_id,
                )
            }
            FormOwner::Global(location) => {
                let deadline = crate::runtime::Instant::now() + CONTROL_READ_BUDGET;
                match self
                    .list_global_forms_at(location.as_ref(), false, deadline)
                    .await
                {
                    Ok((found, _, _))
                        if !found.is_empty()
                            || location.as_ref().is_none_or(|l| l.workspace_id.is_none()) =>
                    {
                        Ok(found)
                    }
                    result => {
                        if let Some(loc) = location
                            && loc.workspace_id.is_some()
                            && let PendingRequestsOutcome::Supported(scan) = self
                                .pending_requests_global_forms(
                                    std::slice::from_ref(&loc.directory),
                                    true,
                                    deadline,
                                )
                                .await
                            && (scan.complete
                                || scan
                                    .scanned_directories
                                    .iter()
                                    .any(|d| crate::same_server_path(d, &loc.directory)))
                        {
                            return Ok(scan
                                .forms
                                .into_iter()
                                .filter(|f| f.owner == *owner)
                                .collect());
                        }
                        result.map(|(found, _, _)| found)
                    }
                }
            }
        }
    }

    fn owner_form_base(&self, owner: &FormOwner) -> String {
        match owner {
            FormOwner::Session => format!("session/{}", self.session),
            FormOwner::OtherSession(session_id) => format!("session/{session_id}"),
            FormOwner::Global(_) => "session/global".into(),
        }
    }

    fn apply_owner_headers(
        &self,
        mut req: crate::http::RequestBuilder,
        owner: &FormOwner,
    ) -> crate::http::RequestBuilder {
        if let FormOwner::Global(Some(location)) = owner {
            for (name, value) in location.request_headers() {
                req = req.header(name, value);
            }
        }
        req
    }
    pub(super) async fn action_model_within(
        &self,
        reference: &Value,
        budget: Duration,
    ) -> Result<(Snapshot, Option<String>)> {
        let path = format!("session/{}", self.session);
        let deadline = crate::runtime::Instant::now() + budget;
        let session = self
            .control_get_within(&path, budget)
            .await
            .map_err(|_| "model catalogue changed")?;
        let directory = session["data"]["location"]["directory"]
            .as_str()
            .ok_or("model catalogue changed")?;
        let remaining = deadline.saturating_duration_since(crate::runtime::Instant::now());
        let rows = self
            .model_catalog_within(directory, remaining)
            .await
            .ok_or("model catalogue changed")?;
        if !rows.iter().any(|m| m.reference == *reference) {
            return Err("model catalogue changed".into());
        }
        self.control_post(&format!("{path}/model"), json!({"model":reference}))
            .await?;
        let fresh = self.control_get(&path).await?;
        let confirmed = self.decode_session_snapshot(&Ok(fresh), None, None, None);
        if confirmed.0.current.as_ref() != Some(reference) {
            return Err("model change is unconfirmed".into());
        }
        Ok(confirmed)
    }
    pub async fn apply_model(&self, reference: &Value) -> Result<(Snapshot, Option<String>)> {
        self.action_model_within(reference, CONTROL_READ_BUDGET)
            .await
    }
    async fn action_agent_within(
        &self,
        agent: &str,
        budget: Duration,
    ) -> Result<(Snapshot, Option<String>)> {
        if agent.trim().is_empty() || agent.len() > 256 {
            return Err("invalid agent selection".into());
        }
        let path = format!("session/{}", self.session);
        let session = self
            .control_get_within(&path, budget)
            .await
            .map_err(|_| "agent catalogue changed")?;
        let directory = session["data"]["location"]["directory"]
            .as_str()
            .ok_or("agent catalogue changed")?;
        let is_child = !session["data"]["parentID"].is_null();
        let rows = self
            .prompt_agent_catalog(directory)
            .await
            .ok_or("agent catalogue changed")?;
        let current_agent = session["data"]["agent"]
            .as_str()
            .map(|value| crate::prompt_catalogue::resolve_agent_id(&rows, value));
        let allowed = rows.iter().any(|entry| {
            entry.id == agent
                && (is_child || entry.primary || current_agent == Some(entry.id.as_str()))
        });
        if !allowed {
            return Err("agent catalogue changed".into());
        }
        self.control_post(&format!("{path}/agent"), json!({"agent": agent}))
            .await?;
        let fresh = self.control_get(&path).await?;
        if fresh["data"]["agent"].as_str() != Some(agent) {
            return Err("agent change is unconfirmed".into());
        }
        Ok(self.decode_session_snapshot(&Ok(fresh), None, None, None))
    }
    pub async fn apply_agent(&self, agent: &str) -> Result<(Snapshot, Option<String>)> {
        self.action_agent_within(agent, CONTROL_READ_BUDGET).await
    }
    pub async fn apply_agent_and_model(
        &self,
        agent: &str,
        reference: &Value,
    ) -> Result<(Snapshot, Option<String>)> {
        let _first = self.action_agent_within(agent, CONTROL_READ_BUDGET).await?;
        self.action_model_within(reference, CONTROL_READ_BUDGET)
            .await
    }
    pub async fn agent_action(&self, action: &Action) -> Result<()> {
        match action {
            Action::Model(reference) => self.apply_model(reference).await.map(|_| ()),
            Action::Agent(agent) => self.apply_agent(agent).await.map(|_| ()),
            Action::AgentModel(agent, reference) => self
                .apply_agent_and_model(agent, reference)
                .await
                .map(|_| ()),
            Action::Permission(id, decision, message, expected_review, target_session) => {
                let session = target_session.as_deref().unwrap_or(&self.session);
                if !matches!(decision.as_str(), "once" | "always" | "reject")
                    || !valid_id(id)
                    || !valid_id(session)
                    || !crate::within_utf16_units(message, 4096)
                {
                    return Err("invalid permission reply".into());
                }
                let target_path = format!("session/{session}");
                let mut use_review_v2 = false;
                if decision != "reject" {
                    let Some(expected) = expected_review.as_ref() else {
                        return Err("invalid permission reply".into());
                    };
                    if decision == "always" && !expected.save.iter().any(|s| !s.trim().is_empty()) {
                        return Err("invalid permission reply".into());
                    }
                    if matches!(
                        expected.diff,
                        Some(PermissionDiff::Deferred | PermissionDiff::Unavailable)
                    ) || matches!(
                        expected.detail,
                        Some(
                            PermissionReviewDetail::Deferred | PermissionReviewDetail::Unavailable
                        )
                    ) {
                        return Err("invalid permission reply".into());
                    }
                    if expected.detail.is_some() && !expected.review_v2 {
                        return Err("permission review protocol unsupported".into());
                    }
                    let pending = self
                        .control_get_permissions_for_within(
                            session,
                            &format!("{target_path}/permission"),
                            CONTROL_READ_BUDGET,
                        )
                        .await?;
                    let Some(permission) = pending.rows.iter().find(|p| p.id == *id) else {
                        return Err("permission is no longer pending".into());
                    };
                    if !permission.supported || permission.target_session(session) != session {
                        return Err("invalid permission reply".into());
                    }
                    if expected.detail.is_some() && !permission.review_v2 {
                        return Err("permission review protocol unsupported".into());
                    }
                    let needs_detail = permission.diff == Some(PermissionDiff::Deferred)
                        || permission.detail == Some(PermissionReviewDetail::Deferred)
                        || expected.detail.is_some()
                        || !permission.review_v2;
                    let current = if needs_detail {
                        let detail = self.permission_detail_for(Some(session), id).await?;
                        if !detail.supported || detail.target_session(session) != session {
                            return Err("invalid permission reply".into());
                        }
                        detail
                    } else {
                        permission.clone()
                    };
                    if decision == "always" && !current.can_save {
                        return Err("permission review changed".into());
                    }
                    let guarded = expected.detail.is_some() || current.detail.is_some();
                    if guarded && !(expected.review_v2 && current.review_v2) {
                        return Err("permission review protocol unsupported".into());
                    }
                    if expected.review_v2 && !current.review_v2 {
                        return Err("permission review protocol changed".into());
                    }
                    if current.action != expected.action
                        || current.resources != expected.resources
                        || current.save != expected.save
                        || current.diff != expected.diff
                        || current.detail != expected.detail
                    {
                        return Err("permission review changed".into());
                    }
                    use_review_v2 = current.review_v2;
                }
                // Denial only needs the relay's exact pending-request check.
                let mut reply = self
                    .client
                    .post(self.control_url(&format!("{target_path}/permission/{id}/reply")));
                if decision == "reject" {
                    reply = reply.header("x-codenomad-permission-review", "v1");
                } else if let Some(expected) = expected_review.as_ref() {
                    let patch = PermissionDiff::fingerprint(expected.diff.as_ref())?;
                    if use_review_v2 {
                        let proof = review_proof_v2(
                            session,
                            id,
                            &expected.action,
                            &expected.resources,
                            &expected.save,
                            &patch,
                            expected.detail.as_ref(),
                        )
                        .ok_or("permission review unavailable")?;
                        reply = reply
                            .header("x-codenomad-permission-review", REVIEW_V2_HEADER)
                            .header("x-codenomad-permission-diff", proof);
                    } else {
                        reply = reply.header("x-codenomad-permission-review", "v1").header(
                            "x-codenomad-permission-diff",
                            format!("{:x}", Sha256::digest(format!("{session}\0{id}\0{patch}"))),
                        );
                    }
                }
                let response = reply
                    .json(&json!({"decision":decision,"message":message}))
                    .timeout(CONTROL_WRITE_TIMEOUT)
                    .send()
                    .await?;
                super::confirm_control(response)
            }
            Action::Answer(id, answer, fields, owner, expected_kind) => {
                let pending = self.pending_forms_for_owner(owner).await?;
                if !pending
                    .iter()
                    .any(|f| f.id == *id && f.fields == *fields && f.kind == *expected_kind)
                {
                    return Err("question changed".into());
                }
                let base = self.owner_form_base(owner);
                let req = self
                    .client
                    .post(self.control_url(&format!("{base}/form/{id}/reply")))
                    .json(&json!({"answer": answer}))
                    .timeout(CONTROL_WRITE_TIMEOUT);
                super::confirm_control(self.apply_owner_headers(req, owner).send().await?)
            }
            Action::Cancel(id, owner) => {
                let pending = self.pending_forms_for_owner(owner).await?;
                if !pending.iter().any(|f| f.id == *id) {
                    return Err("question is no longer pending".into());
                }
                let base = self.owner_form_base(owner);
                let req = self
                    .client
                    .delete(self.control_url(&format!("{base}/form/{id}")))
                    .timeout(CONTROL_WRITE_TIMEOUT);
                super::confirm_control(self.apply_owner_headers(req, owner).send().await?)
            }
        }
    }
    pub async fn agent_form_action(&self, action: &Action) -> FormReplyOutcome {
        let Action::Answer(id, answer, fields, owner, expected_kind) = action else {
            return match self.agent_action(action).await {
                Ok(()) => FormReplyOutcome::Ok,
                Err(_) => FormReplyOutcome::Failed,
            };
        };
        let Ok(pending) = self.pending_forms_for_owner(owner).await else {
            return FormReplyOutcome::Failed;
        };
        if !pending
            .iter()
            .any(|f| f.id == *id && f.fields == *fields && f.kind == *expected_kind)
        {
            return FormReplyOutcome::Failed;
        }
        let base = self.owner_form_base(owner);
        let req = self
            .client
            .post(self.control_url(&format!("{base}/form/{id}/reply")))
            .json(&json!({"answer": answer}))
            .timeout(CONTROL_WRITE_TIMEOUT);
        let Ok(response) = self.apply_owner_headers(req, owner).send().await else {
            return FormReplyOutcome::Failed;
        };
        let status = response.status();
        if status.is_success() {
            return FormReplyOutcome::Ok;
        }
        if matches!(status.as_u16(), 400 | 422) {
            const MAX_REJECTION_BODY_BYTES: usize = 16_384;
            let mut buf = Vec::new();
            let mut chunks = response.bytes_stream();
            while let Some(chunk) = chunks.next().await {
                let Ok(chunk) = chunk else {
                    break;
                };
                let remaining = MAX_REJECTION_BODY_BYTES.saturating_sub(buf.len());
                if remaining == 0 {
                    break;
                }
                let take = chunk.len().min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                if buf.len() >= MAX_REJECTION_BODY_BYTES {
                    break;
                }
            }
            drop(chunks);
            let text = String::from_utf8_lossy(&buf).trim().to_string();
            let body = (!text.is_empty()).then_some(text);
            return FormReplyOutcome::ValidationRejected(body);
        }
        FormReplyOutcome::Failed
    }
    pub async fn interrupt(&self) -> Result<()> {
        // OpenCode reads `resume` from the query only. Without it, a message
        // steered before the stop stays in the inbox until the next send.
        self.control_post(
            &format!("session/{}/interrupt?resume=true", self.session),
            json!({}),
        )
        .await
    }
}
