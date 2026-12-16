//! Pre-dispatch session target, physical directory identity, and worktree checkout rechecks.
use std::{path::PathBuf, sync::Arc};

use axum::http::StatusCode as Status;
use serde_json::Value;

use super::super::guards::{carrier_denied, directory_identity, foreign, is_carrier_session, same_target};
use crate::opencode::{Endpoint, proof_read::ProofReadBudget};
use crate::{Error, Shared, Workspace};

pub(in crate::opencode::proxy) struct InputRecheck<'a> {
    pub app: &'a Shared,
    pub workspace: &'a Workspace,
    pub endpoint: &'a Arc<Endpoint>,
    pub principal: &'a crate::auth_types::Principal,
    pub session: Option<&'a str>,
    pub directory: &'a str,
    pub native_directory: Option<&'a str>,
    pub bound_directory: Option<&'a str>,
    pub message_list: bool,
    pub actual: &'a Option<Value>,
    pub initial_identity: &'a Option<(PathBuf, PathBuf, String)>,
    pub input_checkout: &'a Option<crate::worktrees::ownership::DirectoryProof>,
    pub proof_budget: &'a ProofReadBudget,
}

impl InputRecheck<'_> {
    pub(in crate::opencode::proxy) async fn prompt_proof<T>(
        &self,
        proof: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        tokio::time::timeout_at(self.proof_budget.deadline, proof)
            .await
            .map_err(|_| crate::opencode::pre_dispatch_unavailable())?
    }

    pub(in crate::opencode::proxy) fn location_live(&self) -> bool {
        *self.initial_identity
            == directory_identity(&self.app.scope, &self.workspace.path, self.native_directory, self.message_list)
            && self
                .initial_identity
                .as_ref()
                .zip(self.input_checkout.as_ref())
                .is_some_and(|((resolved, _, _), checkout)| checkout.live(resolved))
            && self.app.workspace_current(self.workspace)
    }

    async fn location_and_bound_live_async(&self) -> Result<bool, Error> {
        let Some((initial_resolved, initial_physical, initial_id)) = self.initial_identity.as_ref() else {
            return Ok(false);
        };
        let Some(checkout) = self.input_checkout.as_ref() else {
            return Ok(false);
        };
        let Some(native_dir) = self.native_directory else {
            return Ok(false);
        };
        if !self.app.workspace_current(self.workspace) {
            return Ok(false);
        }
        let scope = self.app.scope.clone();
        let anchor = self.workspace.path.clone();
        let native_dir_owned = native_dir.to_owned();
        let message_list = self.message_list;
        let expected_resolved = initial_resolved.clone();
        let expected_physical = initial_physical.clone();
        let expected_id = initial_id.clone();
        let checkout = checkout.clone();
        let bound_alias = self.bound_directory.filter(|&bound| bound != native_dir).map(str::to_owned);
        let fs_ok = tokio::time::timeout_at(
            self.proof_budget.deadline,
            tokio::task::spawn_blocking(move || {
                let Some((resolved, physical, id)) =
                    directory_identity(&scope, &anchor, Some(&native_dir_owned), message_list)
                else {
                    return false;
                };
                if resolved != expected_resolved || physical != expected_physical || id != expected_id {
                    return false;
                }
                if let Some(bound) = bound_alias {
                    let Some(native_canonical) = (if message_list {
                        crate::fs_util::paths::canonical_for(&scope, &anchor, &native_dir_owned)
                    } else {
                        Some(physical.clone())
                    }) else {
                        return false;
                    };
                    if crate::fs_util::paths::canonical_for(&scope, &anchor, &bound).as_ref() != Some(&native_canonical)
                    {
                        return false;
                    }
                }
                checkout.live(&resolved)
            }),
        )
        .await
        .map_err(|_| crate::opencode::pre_dispatch_unavailable())?
        .map_err(|_| crate::opencode::pre_dispatch_unavailable())?;
        Ok(fs_ok && self.app.workspace_current(self.workspace))
    }

    pub(in crate::opencode::proxy) async fn verify(
        &self,
    ) -> Result<(Value, crate::worktrees::ownership::DirectoryProof), Error> {
        let (_, physical, _) = self.initial_identity.as_ref().ok_or_else(foreign)?;
        let admitted = self.input_checkout.as_ref().ok_or_else(foreign)?;
        let session_id = self.session.ok_or_else(|| crate::opencode::pre_dispatch_unavailable())?;
        let capture_fut = async {
            tokio::time::timeout_at(
                self.proof_budget.deadline,
                Box::pin(crate::worktrees::ownership::capture_directory_with_refresh(
                    self.app,
                    self.workspace,
                    physical,
                    false,
                )),
            )
            .await
            .map_err(|_| crate::opencode::pre_dispatch_unavailable())?
            .map_err(|err| if err.0.is_server_error() { crate::opencode::pre_dispatch_unavailable() } else { err })?
            .filter(|current| admitted.same_checkout(current))
            .ok_or_else(foreign)
        };
        let session_fut = async {
            crate::opencode::session_record_before(self.app, self.endpoint, session_id, self.proof_budget)
                .await
                .map_err(|e| if e.0 == Status::BAD_GATEWAY { crate::opencode::pre_dispatch_unavailable() } else { e })
        };
        let (current, fresh) = tokio::try_join!(capture_fut, session_fut)?;
        let fresh_dir = fresh["location"]["directory"].as_str();
        if !self.actual.as_ref().is_some_and(|initial| same_target(initial, &fresh))
            || fresh_dir != Some(self.directory)
            || fresh_dir != self.native_directory
        {
            return Err(foreign());
        }
        if !self.location_and_bound_live_async().await? {
            return Err(foreign());
        }
        if is_carrier_session(session_id, &fresh) {
            return Err(carrier_denied());
        }
        self.principal.live()?;
        if !self.app.native.current(self.endpoint) || !current.current(self.app) {
            return Err(crate::opencode::pre_dispatch_unavailable());
        }
        Ok((fresh, current))
    }
}
