use super::{
    Backend, COMPACT_DEADLINE, PruneBlocked, RECORD_LIMIT, Result, SessionPrunePlan,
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
    connection: crate::http::Http,
    directory: Option<String>,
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

#[derive(Debug, Default)]
pub struct CleanupOutcome {
    pub trimmed: usize,
    pub trim_unconfirmed: bool,
    pub pruned: usize,
    pub failed: usize,
    pub skipped: usize,
    pub error: Option<crate::history::Error>,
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
            .timeout(COMPACT_DEADLINE)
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
            return Err(
                PruneBlocked(reply["reason"].as_str().unwrap_or("unavailable").into()).into(),
            );
        }
        if reply["status"] != "preview" || revision(&reply).is_none() {
            return Err("invalid cleanup preview".into());
        }
        Ok(Some(reply))
    }

    pub async fn preview_cleanup(&self) -> Result<CleanupPlan> {
        self.action_session()?;
        let mut older = None;
        let (preview, preview_error) = match self.trim_preview().await {
            Ok(reply) => (reply, None),
            Err(err) => {
                let blocked = err.downcast_ref::<PruneBlocked>().map(|b| b.0.as_str());
                if matches!(blocked, Some("unsupported_storage" | "unavailable"))
                    || err
                        .downcast_ref::<reqwest::Error>()
                        .is_some_and(|e| e.is_timeout())
                {
                    (None, Some(err))
                } else {
                    return Err(err);
                }
            }
        };
        if let Some(reply) = preview {
            let count = reply["count"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("invalid cleanup count")?;
            if count > 0 {
                older = Some(Trim {
                    keep_id: reply["keepID"]
                        .as_str()
                        .filter(|id| valid_id(id))
                        .ok_or("invalid cleanup boundary")?
                        .into(),
                    count,
                    revision: revision(&reply).ok_or("invalid cleanup revision")?.into(),
                });
            }
        }
        // On large histories let the user trim first. Only the retained rows
        // then need decoding, media projection and technical-part planning.
        let technical = if older.is_none() {
            let plan = self.plan_session_prune().await?;
            if plan.candidates.is_empty()
                && let Some(err) = preview_error
            {
                return Err(err);
            }
            Some(plan)
        } else {
            None
        };
        Ok(CleanupPlan {
            connection: self.client.clone(),
            directory: self.session_directory.clone(),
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
            .timeout(COMPACT_DEADLINE)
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
    ) -> CleanupOutcome {
        let mut outcome = CleanupOutcome::default();
        outcome.error = self.run_cleanup(plan, choice, &mut outcome).await.err();
        outcome
    }

    async fn run_cleanup(
        &self,
        plan: CleanupPlan,
        choice: CleanupSelection,
        outcome: &mut CleanupOutcome,
    ) -> Result<()> {
        self.action_session()?;
        if !plan.connection.same_connection(&self.client)
            || plan.directory != self.session_directory
            || plan.workspace != self.workspace
            || plan.session != self.session
            || !plan.selected(choice)
        {
            return Err(PruneBlocked("conflict".into()).into());
        }
        let deferred_scan = plan.technical.is_none();
        let mut technical = if let Some(trim) = plan.older {
            let expected = if choice.older {
                outcome.trim_unconfirmed = true;
                let revision = match self.trim_older(&trim).await {
                    Ok(revision) => revision,
                    Err(err) if trim_uncertain(&err) => {
                        // The broker can detach before COMMIT. The identical
                        // frozen request recovers its receipt, never a new prefix.
                        self.trim_older(&trim).await?
                    }
                    Err(err) => {
                        outcome.trim_unconfirmed = crate::http::is_unauthorized(&err);
                        return Err(err);
                    }
                };
                outcome.trimmed = trim.count;
                outcome.trim_unconfirmed = false;
                revision
            } else {
                trim.revision
            };
            if !choice.tools && !choice.reasoning {
                return Ok(());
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
        // A preflight scan already disclosed its skipped rows in the dialog.
        if deferred_scan {
            outcome.skipped = technical.skipped;
        }
        outcome.failed = self
            .execute_session_prune(&technical.candidates, only)
            .await?
            .len();
        outcome.pruned = technical.candidates.len() - outcome.failed;
        Ok(())
    }
}

fn trim_uncertain(err: &crate::history::Error) -> bool {
    if let Some(blocked) = err.downcast_ref::<PruneBlocked>() {
        return blocked.0 == "unavailable";
    }
    !err.is::<super::PruneUnavailable>()
        && !err
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status)
            .is_some_and(|s| s.is_client_error())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn unsupported_prefix_still_allows_verified_technical_cleanup() {
    crate::timeline::tests::http_probe(
        vec![
            (
                "POST /api/workspaces/workspace/session-pruning/preview HTTP/1.1",
                Some(json!({"sessionID":"session","scope":"older"})),
                json!({"status":"blocked","reason":"unsupported_storage"}),
                false,
            ),
            (
                "POST /api/workspaces/workspace/session-history/query HTTP/1.1",
                Some(
                    json!({"sessionID":"session","query":"","purpose":"prune","includeTechnical":true}),
                ),
                json!({"status":"page","cursor":null,"skipped":1,"candidates":[
                    {"messageID":"other","revision":"a".repeat(64),"toolCount":1,"reasoningCount":0}
                ]}),
                false,
            ),
        ],
        async |backend, _| {
            let plan = backend.preview_cleanup().await.unwrap();
            assert_eq!(plan.older_count(), 0);
            assert!(plan.selected(CleanupSelection::default()));
            let technical = plan.technical.unwrap();
            assert_eq!((technical.tool_count, technical.skipped), (1, 1));
        },
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn blocked_prefix_preview_does_not_report_an_empty_history() {
    crate::timeline::tests::http_probe(
        vec![
            (
                "POST /api/workspaces/workspace/session-pruning/preview HTTP/1.1",
                Some(json!({"sessionID":"session","scope":"older"})),
                json!({"status":"blocked","reason":"unavailable"}),
                false,
            ),
            (
                "POST /api/workspaces/workspace/session-history/query HTTP/1.1",
                Some(
                    json!({"sessionID":"session","query":"","purpose":"prune","includeTechnical":true}),
                ),
                json!({"status":"page","cursor":null,"skipped":0,"candidates":[]}),
                false,
            ),
        ],
        async |backend, _| {
            let err = backend.preview_cleanup().await.err().unwrap();
            assert_eq!(err.downcast_ref::<PruneBlocked>().unwrap().0, "unavailable");
        },
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn detached_trim_recovers_its_receipt_before_a_later_planning_error() {
    let before = "a".repeat(64);
    let route = "POST /api/workspaces/workspace/session-pruning/prune HTTP/1.1";
    let request =
        json!({"sessionID":"session","scope":"older","revision":before,"keepID":"keep","count":42});
    crate::timeline::tests::http_probe(
        vec![
            (
                route,
                Some(request.clone()),
                json!({"status":"blocked","reason":"unavailable"}),
                false,
            ),
            (
                route,
                Some(request),
                json!({"status":"pruned","messageID":"keep","removedCount":42,"revision":"b".repeat(64)}),
                false,
            ),
            (
                "POST /api/workspaces/workspace/session-history/query HTTP/1.1",
                Some(
                    json!({"sessionID":"session","query":"","purpose":"prune","includeTechnical":true}),
                ),
                json!({"status":"blocked","reason":"conflict"}),
                false,
            ),
        ],
        async move |backend, _| {
            let plan = CleanupPlan {
                connection: backend.client.clone(),
                directory: backend.session_directory.clone(),
                session: backend.session.clone(),
                workspace: backend.workspace.clone(),
                older: Some(Trim {
                    keep_id: "keep".into(),
                    revision: before,
                    count: 42,
                }),
                technical: None,
            };
            let result = backend
                .apply_cleanup(
                    plan,
                    CleanupSelection {
                        older: true,
                        ..Default::default()
                    },
                )
                .await;
            assert_eq!(result.trimmed, 42);
            assert!(!result.trim_unconfirmed);
            assert_eq!(
                result
                    .error
                    .unwrap()
                    .downcast_ref::<PruneBlocked>()
                    .unwrap()
                    .0,
                "conflict"
            );
        },
    );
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
                json!({"status":"page","cursor":null,"candidates":[mixed,tools],"skipped":1}),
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
            let result = backend.apply_cleanup(plan, choice).await;
            assert!(result.error.is_none());
            assert_eq!(
                (result.trimmed, result.pruned, result.failed, result.skipped),
                (42, 1, 0, 1)
            );
        },
    );
}
