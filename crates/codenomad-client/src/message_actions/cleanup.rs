use super::{
    BATCH_PRUNE_DEADLINE, Backend, DEADLINE, PruneBlocked, RECORD_LIMIT, Result, SessionPrunePlan,
    prune_response, read_json_limited, revision, valid_id,
};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub struct CleanupSelection {
    pub reasoning: bool,
    pub tools: bool,
    pub older: bool,
}

impl Default for CleanupSelection {
    fn default() -> Self {
        Self {
            reasoning: true,
            tools: true,
            older: false,
        }
    }
}

pub struct CleanupPlan {
    session: String,
    workspace: String,
    pub technical: Option<SessionPrunePlan>,
    older: Option<Trim>,
}

struct Trim {
    keep_id: String,
    count: usize,
    revision: String,
}

impl CleanupPlan {
    pub fn older_count(&self) -> usize {
        self.older.as_ref().map_or(0, |trim| trim.count)
    }

    pub fn selected(&self, choice: CleanupSelection) -> bool {
        (choice.older && self.older.is_some())
            || (choice.tools && self.technical.as_ref().is_none_or(|p| p.tool_count > 0))
            || (choice.reasoning
                && self
                    .technical
                    .as_ref()
                    .is_none_or(|p| p.reasoning_count > 0))
    }
}

impl Backend {
    async fn trim_preview(&self) -> Result<Option<Value>> {
        let response = self
            .client
            .post(format!(
                "{}api/workspaces/{}/session-pruning/preview",
                self.base, self.workspace
            ))
            .timeout(DEADLINE)
            .json(&json!({"sessionID":self.session, "scope":"older"}))
            .send()
            .await?;
        if matches!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::NOT_FOUND
        ) {
            return Ok(None);
        }
        let reply = read_json_limited(prune_response(response)?, RECORD_LIMIT).await?;
        if reply["status"] == "blocked" {
            return Ok(None);
        }
        if reply["status"] != "preview" || revision(&reply).is_none() {
            return Err("invalid cleanup preview".into());
        }
        Ok(Some(reply))
    }

    pub async fn preview_cleanup(&self) -> Result<CleanupPlan> {
        self.action_session()?;
        let mut older = None;
        if let Some(reply) = self.trim_preview().await? {
            let count = reply["count"]
                .as_u64()
                .filter(|n| *n <= 250_000)
                .ok_or("invalid cleanup count")?;
            if count > 0 {
                older = Some(Trim {
                    keep_id: reply["keepID"]
                        .as_str()
                        .filter(|id| valid_id(id))
                        .ok_or("invalid cleanup boundary")?
                        .into(),
                    count: count as usize,
                    revision: revision(&reply).ok_or("invalid cleanup revision")?.into(),
                });
            }
        }
        // On large histories let the user trim first. Only the retained rows
        // then need decoding, media projection and technical-part planning.
        let technical = if older.is_none() {
            Some(self.plan_session_prune().await?)
        } else {
            None
        };
        Ok(CleanupPlan {
            workspace: self.workspace.clone(),
            session: self.session.clone(),
            older,
            technical,
        })
    }

    async fn trim_older(&self, trim: &Trim) -> Result<String> {
        let response = self
            .client
            .post(format!(
                "{}api/workspaces/{}/session-pruning/prune",
                self.base, self.workspace
            ))
            .timeout(BATCH_PRUNE_DEADLINE)
            .json(
                &json!({"sessionID":self.session, "scope":"older", "keepID":trim.keep_id,
                "count":trim.count, "revision":trim.revision}),
            )
            .send()
            .await?;
        let reply = read_json_limited(prune_response(response)?, RECORD_LIMIT).await?;
        if reply["status"] == "blocked" {
            return Err(
                PruneBlocked(reply["reason"].as_str().unwrap_or("unavailable").into()).into(),
            );
        }
        if reply["status"] != "pruned"
            || reply["messageID"] != trim.keep_id
            || reply["removedCount"] != trim.count
        {
            return Err("invalid cleanup receipt".into());
        }
        Ok(revision(&reply).ok_or("invalid cleanup revision")?.into())
    }

    pub async fn apply_cleanup(
        &self,
        plan: CleanupPlan,
        choice: CleanupSelection,
    ) -> Result<(usize, usize)> {
        self.action_session()?;
        if plan.workspace != self.workspace
            || plan.session != self.session
            || !plan.selected(choice)
        {
            return Err(PruneBlocked("conflict".into()).into());
        }
        let mut succeeded = 0;
        let mut technical = if let Some(trim) = plan.older {
            let expected = if choice.older {
                let revision = self.trim_older(&trim).await?;
                succeeded = trim.count;
                revision
            } else {
                trim.revision
            };
            if !choice.tools && !choice.reasoning {
                return Ok((succeeded, 0));
            }
            let technical = self.plan_session_prune().await?;
            let current = self.trim_preview().await?;
            if current.as_ref().and_then(revision) != Some(expected.as_str()) {
                return Err(PruneBlocked("conflict".into()).into());
            }
            technical
        } else {
            plan.technical.ok_or("missing cleanup plan")?
        };
        let only = match (choice.tools, choice.reasoning) {
            (true, true) => None,
            (true, false) => Some("tool"),
            (false, true) => Some("reasoning"),
            (false, false) => return Err(PruneBlocked("not_deletable".into()).into()),
        };
        technical.candidates.retain(|c| {
            (choice.tools && c.tool_count != 0) || (choice.reasoning && c.reasoning_count != 0)
        });
        let failed = self
            .execute_session_prune(&technical.candidates, only)
            .await?
            .len();
        Ok((
            succeeded + technical.candidates.len() - failed,
            failed.saturating_add(technical.skipped),
        ))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn confirmed_trim_precedes_planning_and_only_the_selected_kind_is_sent() {
    let preview = "POST /api/workspaces/workspace/session-pruning/preview HTTP/1.1";
    let trim = "POST /api/workspaces/workspace/session-pruning/prune HTTP/1.1";
    let query = "POST /api/workspaces/workspace/session-history/query HTTP/1.1";
    let batch = "POST /api/workspaces/workspace/session-history/prune HTTP/1.1";
    let request = json!({"sessionID":"session","scope":"older"});
    let before = "a".repeat(64);
    let retained = "b".repeat(64);
    let mixed =
        json!({"messageID":"mixed","revision":"c".repeat(64),"toolCount":2,"reasoningCount":1});
    let tools =
        json!({"messageID":"tools","revision":"d".repeat(64),"toolCount":1,"reasoningCount":0});
    crate::timeline::tests::http_probe(
        vec![
            (
                preview,
                Some(request.clone()),
                json!({"status":"preview","revision":before,"keepID":"keep","count":42}),
                false,
            ),
            (
                trim,
                Some(
                    json!({"sessionID":"session","scope":"older","revision":before,"keepID":"keep","count":42}),
                ),
                json!({"status":"pruned","messageID":"keep","removedCount":42,"revision":retained}),
                false,
            ),
            (
                query,
                Some(
                    json!({"sessionID":"session","query":"","purpose":"prune","includeTechnical":true}),
                ),
                json!({"status":"page","cursor":null,"candidates":[mixed,tools],"skipped":0}),
                false,
            ),
            (
                preview,
                Some(request),
                json!({"status":"preview","revision":retained,"keepID":null,"count":0}),
                false,
            ),
            (
                batch,
                Some(json!({"sessionID":"session","only":"reasoning","candidates":[mixed]})),
                json!({"results":[{"messageID":"mixed","result":{"status":"pruned","messageID":"mixed","removedCount":1,"revision":"e".repeat(64)}}]}),
                false,
            ),
        ],
        async |backend, _| {
            let plan = backend.preview_cleanup().await.unwrap();
            assert_eq!(plan.older_count(), 42);
            let choice = CleanupSelection {
                older: true,
                tools: false,
                reasoning: true,
            };
            assert_eq!(backend.apply_cleanup(plan, choice).await.unwrap(), (43, 0));
        },
    );
}
