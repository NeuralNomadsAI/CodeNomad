use std::sync::Arc;

use axum::http::StatusCode as Status;
use serde::Serialize;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::super::{
    doc::{PluginConfigEntry, document_plugins, replace_plugin_control_rules},
    order::{AppliedSequence, defined_before_if, enabled_through, matches_selector},
    snapshot::{
        ActivationControl, ConfigDocumentView, ConfigScope, ConfiguredRule, ConfiguredSource, ControlLocation,
        ControlTarget, Overlay, ResolvedTarget, RuntimeEntry, ScopeRuleState, Snapshot, another_loader,
        evaluate_documents, mutation_target_plugins, replaceable_rule_indexes, snapshot_base,
    },
};
use super::{
    ReadContext, compute_discovery_loaders,
    pin::{PinnedLocation, check_pinned_location_sync, document_revision, revision_eq},
    read_context, read_context_with_versions, read_targets_context, verify_discovered_entrypoints,
};
use crate::{
    Shared,
    opencode::Endpoint,
    opencode_settings::{Scope, assert_current, fail, guard_current, mapped},
    subagent_depth::{Fail, document::Document, fs, jsonc},
    worktrees::{fence, ownership},
};

const MISSIONS_PLUGIN_ID: &str = "codenomad.missions";

pub(in crate::plugin_controls) struct ActivationMutationRequest {
    pub(in crate::plugin_controls) location: ControlLocation,
    /// `None` when raw JSON `pluginId` contained an unpaired UTF-16 surrogate (never matches any ID).
    pub(in crate::plugin_controls) plugin_id: Option<String>,
    pub(in crate::plugin_controls) scope: Scope,
    pub(in crate::plugin_controls) enabled: bool,
    pub(in crate::plugin_controls) managed_by: Option<String>,
}

#[derive(Serialize)]
pub(in crate::plugin_controls) struct ActivationMutationResponse {
    pub(in crate::plugin_controls) snapshot: Snapshot,
    pub(in crate::plugin_controls) rule: String,
    pub(in crate::plugin_controls) target: ControlTarget,
    pub(in crate::plugin_controls) changed: bool,
    #[serde(rename = "reloadPending")]
    pub(in crate::plugin_controls) reload_pending: bool,
}

pub(in crate::plugin_controls) struct PluginDocumentsTarget {
    pub(in crate::plugin_controls) scope: Scope,
    pub(in crate::plugin_controls) document: Document,
    pub(in crate::plugin_controls) raw_plugins: Vec<PluginConfigEntry>,
    pub(in crate::plugin_controls) order: Option<usize>,
    pub(in crate::plugin_controls) consistent: bool,
    pub(in crate::plugin_controls) sources: Vec<ConfiguredSource>,
    pub(in crate::plugin_controls) rules: Vec<ConfiguredRule>,
}

pub(in crate::plugin_controls) struct PluginDocumentsView<'a> {
    pub(in crate::plugin_controls) ctx: &'a ReadContext,
    pub(in crate::plugin_controls) all_sources: Vec<ConfiguredSource>,
    pub(in crate::plugin_controls) runtime: Vec<RuntimeEntry>,
    pub(in crate::plugin_controls) controls: Vec<ActivationControl>,
    pub(in crate::plugin_controls) sequence: AppliedSequence,
    pub(in crate::plugin_controls) documents: &'a [ConfigDocumentView],
    pub(in crate::plugin_controls) targets: Vec<PluginDocumentsTarget>,
}

impl PluginDocumentsView<'_> {
    pub(in crate::plugin_controls) fn other_loader(&self, source_idx: usize) -> bool {
        let Some(source) = self.all_sources.get(source_idx) else { return true };
        let Some(ref id) = source.plugin_id else { return true };
        another_loader(&self.ctx.eval_ctx(), &self.all_sources, &self.runtime, id, Some(source_idx))
    }
}

fn matching_prefix(projected: &[PluginConfigEntry], raw: &[PluginConfigEntry]) -> usize {
    // Activation needs the literal declaration; only edit authority depends on the options.
    projected
        .iter()
        .zip(raw)
        .take_while(|(a, b)| match (a, b) {
            (PluginConfigEntry::Obj { package: x, .. }, PluginConfigEntry::Obj { package: y, .. }) => x == y,
            _ => a == b,
        })
        .count()
}

/// `PluginControls.mutate`: `PATCH /api/workspaces/:id/plugin-controls`.
pub(in crate::plugin_controls) async fn mutate(
    app: &Shared,
    workspace_id: &str,
    req: ActivationMutationRequest,
    principal: Option<CancellationToken>,
) -> Result<ActivationMutationResponse, Fail> {
    let queue_key = match req.scope {
        Scope::Global => format!("{workspace_id}\nglobal"),
        Scope::Project => fence::project_key(workspace_id, &req.location.directory),
    };
    let queue_guard = fence::serialize(queue_key).await;

    let mut ctx = read_context(app, workspace_id, &req.location, principal.as_ref(), None).await?;
    let target_idx = ctx
        .targets
        .iter()
        .position(|t| t.scope == req.scope)
        .ok_or(fail(Status::SERVICE_UNAVAILABLE, "OpenCode configuration scope is unavailable"))?;

    let owner = ownership::resolve(app, &ctx.workspace, &ctx.location.directory)
        .await
        .ok_or(fail(Status::FORBIDDEN, "Location is not owned by an active worktree"))?;
    let admitted = fence::enter(&[fence::identity(&owner.checkout)])
        .ok_or(fail(Status::CONFLICT, "Worktree deletion is in progress"))?;

    verify_discovered_entrypoints(app, &mut ctx, principal.as_ref()).await?;
    ctx.discovery_loaders = compute_discovery_loaders(&ctx).await;

    let exact = req.scope == Scope::Global
        && req.plugin_id.as_deref() == Some(MISSIONS_PLUGIN_ID)
        && req.managed_by.as_deref() == Some("codenomad");
    let target = ctx.targets[target_idx].clone();
    let load_path = if exact { target.requested_io_path.clone() } else { target.io_path.clone() };
    let doc =
        tokio::task::spawn_blocking(move || fs::load(&load_path)).await.map_err(|_| Fail::Generic)?.map_err(mapped)?;
    let raw_plugins = document_plugins(&doc).map_err(mapped)?;

    let eval_ctx = ctx.eval_ctx();
    let base = snapshot_base(&eval_ctx)?;
    let authoritative = evaluate_documents(&base, &eval_ctx, None).snapshot;
    let auth_ids: Vec<String> = authoritative.controls.iter().map(|c| c.id.clone()).collect();
    let (projected_plugins, no_op_safe) =
        mutation_target_plugins(&base.documents, ctx.style, &target.path, &raw_plugins, &auth_ids);
    let before = evaluate_documents(
        &base,
        &eval_ctx,
        Some(&Overlay { service_path: &target.path, plugins: &projected_plugins, scope: req.scope }),
    )
    .snapshot;

    let Some(plugin_id) = req.plugin_id.as_deref() else {
        return Err(fail(Status::FORBIDDEN, "Plugin ID is not present in the authorized inventory"));
    };
    let control = before.controls.iter().find(|c| c.id == plugin_id);
    if exact && crate::missions::engine::present(app) {
        // The Missions of this server have no plugin to switch.
        let changed = crate::missions::engine::switched_on(app) != req.enabled;
        crate::missions::engine::switch(app, req.enabled).map_err(|_| Fail::Generic)?;
        return Ok(ActivationMutationResponse {
            snapshot: before,
            rule: plugin_id.to_owned(),
            target: target.public(),
            changed,
            reload_pending: false,
        });
    }
    let authorized = control.is_some_and(|c| req.managed_by.as_deref().is_none_or(|m| c.managed_by == Some(m)));
    if !authorized {
        return Err(fail(Status::FORBIDDEN, "Plugin ID is not present in the authorized inventory"));
    }
    let control = control.unwrap();
    if exact && !ctx.style.same(&target.requested_io_path, &doc.write) {
        return Err(fail(
            Status::SERVICE_UNAVAILABLE,
            "Missions activation requires a direct OpenCode global configuration file",
        ));
    }

    let desired = if req.enabled { ScopeRuleState::Enabled } else { ScopeRuleState::Disabled };
    let rule = if req.enabled { plugin_id.to_owned() } else { format!("-{plugin_id}") };
    let exact_global = |snap: &Snapshot, plugins: &[PluginConfigEntry]| -> bool {
        let deciding = snap
            .configured
            .rules
            .iter()
            .rev()
            .find(|r| r.scope == ConfigScope::Global && matches_selector(&r.selector, plugin_id));
        deciding.is_some_and(|r| {
            r.path.as_deref().is_some_and(|p| ctx.style.same(p, &target.path))
                && plugins.get(r.entry_index).and_then(PluginConfigEntry::as_str) == Some(rule.as_str())
        })
    };

    assert_current(app, &ctx.endpoint, &ctx.workspace, principal.as_ref())?;
    let current_scope_state = match req.scope {
        Scope::Global => control.global,
        Scope::Project => control.project,
    };
    if no_op_safe && current_scope_state == desired && (!exact || exact_global(&before, &raw_plugins)) {
        return Ok(ActivationMutationResponse {
            snapshot: before,
            rule,
            target: target.public(),
            changed: false,
            reload_pending: false,
        });
    }

    let removable = if no_op_safe {
        replaceable_rule_indexes(
            &raw_plugins,
            &projected_plugins,
            &before,
            &target.path,
            req.scope,
            plugin_id,
            ctx.style,
        )
    } else {
        Vec::new()
    };
    let kept: Vec<PluginConfigEntry> =
        projected_plugins.iter().enumerate().filter(|(i, _)| !removable.contains(i)).map(|(_, e)| e.clone()).collect();

    let mut candidates: Vec<(Vec<usize>, Option<&str>)> = Vec::new();
    if !removable.is_empty() {
        candidates.push((removable.clone(), None));
        candidates.push((removable.clone(), Some(rule.as_str())));
    }
    candidates.push((Vec::new(), Some(rule.as_str())));

    let scope_cfg: ConfigScope = req.scope.into();
    let mut chosen: Option<(Vec<usize>, Option<String>, Snapshot)> = None;
    for (rem, cand_rule) in candidates {
        if exact && cand_rule.is_none() {
            continue;
        }
        let mut plugins = if rem.is_empty() && cand_rule.is_some() { projected_plugins.clone() } else { kept.clone() };
        if let Some(r) = cand_rule {
            plugins.push(PluginConfigEntry::Str(r.to_owned()));
        }
        let evaluated = evaluate_documents(
            &base,
            &eval_ctx,
            Some(&Overlay { service_path: &target.path, plugins: &plugins, scope: req.scope }),
        );
        let Some(pos) = evaluated
            .documents
            .iter()
            .find(|d| d.path.as_deref().is_some_and(|p| ctx.style.same(p, &target.path)))
            .map(|d| d.order)
        else {
            continue;
        };
        let through = evaluated.documents.iter().filter(|d| d.scope == scope_cfg).map(|d| d.order).max().unwrap_or(pos);
        if enabled_through(&evaluated.sequence, plugin_id, through) != req.enabled {
            continue;
        }
        if exact && !exact_global(&evaluated.snapshot, &plugins) {
            continue;
        }
        if cand_rule.is_some() && req.enabled {
            // During reload only the matching prefix can prove a definition still exists on disk.
            let verified =
                if no_op_safe { plugins.len() - 1 } else { matching_prefix(&projected_plugins, &raw_plugins) };
            let id = plugin_id.to_owned();
            let style = ctx.style;
            let proven = tokio::task::spawn_blocking(move || {
                let mut prefixes = std::collections::HashMap::new();
                defined_before_if(&evaluated.sequence, &id, pos, verified, |entry| {
                    if entry.document == pos {
                        return true;
                    }
                    let prior = &evaluated.documents[entry.document];
                    let Some(path) = prior.path.as_deref() else { return true };
                    let prefix = prefixes.entry(entry.document).or_insert_with(|| {
                        if !style.is_absolute(path) {
                            return 0;
                        }
                        fs::load(path)
                            .and_then(|doc| document_plugins(&doc))
                            .map_or(0, |raw| matching_prefix(&prior.plugins, &raw))
                    });
                    entry.entry_index < *prefix
                })
            })
            .await
            .map_err(|_| Fail::Generic)?;
            if !proven {
                continue;
            }
        }
        chosen = Some((rem, cand_rule.map(str::to_owned), evaluated.snapshot));
        break;
    }

    let Some((remove_indexes, append_rule, snapshot)) = chosen else {
        return Err(fail(Status::FORBIDDEN, "OpenCode's plugin order cannot reach this state without a package spec"));
    };
    let disable_rule = format!("-{plugin_id}");
    let updated =
        replace_plugin_control_rules(&doc, &remove_indexes, &[plugin_id, &disable_rule], append_rule.as_deref())
            .map_err(mapped)?;

    let app_commit = app.clone();
    let endpoint = ctx.endpoint.clone();
    let workspace = ctx.workspace.clone();
    tokio::task::spawn_blocking(move || {
        let _held = (admitted, queue_guard);
        let prepared = fs::prepare(&doc, &updated).map_err(mapped)?;
        prepared.commit_checked(mapped, || guard_current(&app_commit, &endpoint, None, &workspace, principal.as_ref()))
    })
    .await
    .map_err(|_| Fail::Generic)??;

    let mut out_target = target.public();
    out_target.exists = true;
    Ok(ActivationMutationResponse { snapshot, rule, target: out_target, changed: true, reload_pending: true })
}

pub(in crate::plugin_controls) struct EditTarget<'a> {
    pub(in crate::plugin_controls) workspace_id: &'a str,
    pub(in crate::plugin_controls) location: &'a ControlLocation,
    pub(in crate::plugin_controls) scope: Scope,
    pub(in crate::plugin_controls) principal: Option<CancellationToken>,
    pub(in crate::plugin_controls) pinned_endpoint: Option<Arc<Endpoint>>,
    pub(in crate::plugin_controls) pinned_location: Option<PinnedLocation>,
}

/// Shared commit-admission state for `POST /plugin-sources` deadline arbitration:
/// - `COMMIT_PENDING`: neither timed out past grace nor admitted to rename.
/// - `COMMIT_ABORTED`: grace elapsed and timeout won; `rename` must not execute.
/// - `COMMIT_ADMITTED`: `rename` admitted under `guard_current`; timeout must not be published.
pub(in crate::plugin_controls) const COMMIT_PENDING: u8 = 0;
pub(in crate::plugin_controls) const COMMIT_ABORTED: u8 = 1;
pub(in crate::plugin_controls) const COMMIT_ADMITTED: u8 = 2;

/// Cancellable single-document edit for `POST /api/workspaces/:id/plugin-sources`.
pub(in crate::plugin_controls) async fn edit_config_document_cancellable<E, F>(
    app: &Shared,
    target_req: EditTarget<'_>,
    cancel: CancellationToken,
    deadline: Instant,
    commit_state: Arc<std::sync::atomic::AtomicU8>,
    map_fail: impl Fn(Fail) -> E + Send + Copy + 'static,
    timeout_err: impl Fn() -> E + Send + Copy + 'static,
    edit: F,
) -> Result<(), E>
where
    E: Send + 'static,
    F: FnOnce(&Document, &[PluginConfigEntry]) -> Result<jsonc::Text, E> + Send + 'static,
{
    let EditTarget { workspace_id, location, scope, principal, pinned_endpoint, pinned_location } = target_req;
    let queue_key = match scope {
        Scope::Global => format!("{workspace_id}\nglobal"),
        Scope::Project => fence::project_key(workspace_id, &location.directory),
    };
    let queue_guard = fence::serialize(queue_key).await;
    if cancel.is_cancelled() || Instant::now() >= deadline {
        return Err(timeout_err());
    }

    let ctx =
        read_targets_context(app, workspace_id, location, principal.as_ref(), Some(&cancel)).await.map_err(map_fail)?;
    if let Some(ref pinned) = pinned_endpoint {
        assert_current(app, pinned, &ctx.workspace, principal.as_ref()).map_err(map_fail)?;
    }
    if pinned_location.as_ref().is_some_and(|p| p.directory != ctx.location.directory || p.pin != ctx.location_pin) {
        return Err(map_fail(fail(Status::FORBIDDEN, "Location is not owned by this workspace")));
    }
    let target =
        ctx.targets.into_iter().find(|t| t.scope == scope).ok_or_else(|| {
            map_fail(fail(Status::SERVICE_UNAVAILABLE, "OpenCode configuration scope is unavailable"))
        })?;

    let owner = ownership::resolve(app, &ctx.workspace, &ctx.location.directory)
        .await
        .ok_or_else(|| map_fail(fail(Status::FORBIDDEN, "Location is not owned by an active worktree")))?;
    if pinned_location.as_ref().is_some_and(|p| p.directory != owner.directory) {
        return Err(map_fail(fail(Status::FORBIDDEN, "Location is not owned by this workspace")));
    }
    let admitted = fence::enter(&[fence::identity(&owner.checkout)])
        .ok_or_else(|| map_fail(fail(Status::CONFLICT, "Worktree deletion is in progress")))?;

    let app_commit = app.clone();
    let endpoint = ctx.endpoint;
    let workspace = ctx.workspace;
    tokio::task::spawn_blocking(move || {
        let _held = (admitted, queue_guard);
        if cancel.is_cancelled() || Instant::now() >= deadline {
            return Err(timeout_err());
        }
        check_pinned_location_sync(pinned_location.as_ref()).map_err(map_fail)?;
        let doc = fs::load(&target.io_path).map_err(|e| map_fail(mapped(e)))?;
        let plugins = document_plugins(&doc).map_err(|e| map_fail(mapped(e)))?;
        if let Some(ref pinned) = pinned_endpoint {
            assert_current(&app_commit, pinned, &workspace, principal.as_ref()).map_err(map_fail)?;
        }
        assert_current(&app_commit, &endpoint, &workspace, principal.as_ref()).map_err(map_fail)?;
        let updated = edit(&doc, &plugins)?;
        let mut prepared = fs::prepare(&doc, &updated).map_err(|e| map_fail(mapped(e)))?;
        prepared.commit_in_place(
            |e| map_fail(mapped(e)),
            || {
                check_pinned_location_sync(pinned_location.as_ref()).map_err(map_fail)?;
                guard_current(&app_commit, &endpoint, pinned_endpoint.as_ref(), &workspace, principal.as_ref())
                    .map_err(map_fail)
            },
            || {
                use std::sync::atomic::Ordering;
                if Instant::now() >= deadline {
                    let _ = commit_state.compare_exchange(
                        COMMIT_PENDING,
                        COMMIT_ABORTED,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                    return Err(timeout_err());
                }
                if commit_state
                    .compare_exchange(COMMIT_PENDING, COMMIT_ADMITTED, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    return Err(timeout_err());
                }
                Ok(())
            },
        )
    })
    .await
    .map_err(|_| map_fail(Fail::Generic))?
}

/// Multi-document prepared commit (`PluginControls.editPluginDocuments`) for `DELETE /plugin-sources`.
pub(in crate::plugin_controls) async fn edit_plugin_documents<E, F>(
    app: &Shared,
    target_req: EditTarget<'_>,
    expected_revision: &str,
    map_fail: impl Fn(Fail) -> E + Send + Copy + 'static,
    edit: F,
) -> Result<(), E>
where
    E: Send + 'static,
    F: FnOnce(&PluginDocumentsView<'_>) -> Result<Vec<(Scope, jsonc::Text)>, E>,
{
    let EditTarget { workspace_id, location, scope, principal, pinned_endpoint: _, pinned_location: _ } = target_req;
    // Global and Project queues are always held in that fixed order.
    let global_guard = fence::serialize(format!("{workspace_id}\nglobal")).await;
    let project_guard = fence::serialize(fence::project_key(workspace_id, &location.directory)).await;

    let mut ctx = read_context_with_versions(app, workspace_id, location, principal.as_ref(), None, false)
        .await
        .map_err(map_fail)?;
    if !ctx.targets.iter().any(|t| t.scope == scope) {
        return Err(map_fail(fail(Status::SERVICE_UNAVAILABLE, "OpenCode configuration scope is unavailable")));
    }

    let owner = ownership::resolve(app, &ctx.workspace, &ctx.location.directory)
        .await
        .ok_or_else(|| map_fail(fail(Status::FORBIDDEN, "Location is not owned by an active worktree")))?;
    let admitted = fence::enter(&[fence::identity(&owner.checkout)])
        .ok_or_else(|| map_fail(fail(Status::CONFLICT, "Worktree deletion is in progress")))?;

    verify_discovered_entrypoints(app, &mut ctx, principal.as_ref()).await.map_err(map_fail)?;

    let targets_to_load = ctx.targets.clone();
    let loaded_docs: Vec<(ResolvedTarget, Document)> = tokio::task::spawn_blocking(move || {
        targets_to_load.into_iter().map(|t| fs::load(&t.io_path).map(|d| (t, d))).collect::<Result<Vec<_>, _>>()
    })
    .await
    .map_err(|_| map_fail(Fail::Generic))?
    .map_err(|e| map_fail(mapped(e)))?;

    let confirmed = loaded_docs
        .iter()
        .find(|(t, _)| t.scope == scope)
        .ok_or_else(|| map_fail(fail(Status::SERVICE_UNAVAILABLE, "OpenCode configuration scope is unavailable")))?;
    let actual_rev = document_revision(workspace_id, &ctx.location, &confirmed.0, &ctx.endpoint, &confirmed.1);
    if !revision_eq(expected_revision, &actual_rev) {
        return Err(map_fail(fail(Status::CONFLICT, "OpenCode configuration changed since confirmation")));
    }

    ctx.discovery_loaders = compute_discovery_loaders(&ctx).await;
    assert_current(app, &ctx.endpoint, &ctx.workspace, principal.as_ref()).map_err(map_fail)?;

    let eval_ctx = ctx.eval_ctx();
    let base = snapshot_base(&eval_ctx).map_err(map_fail)?;
    let evaluated = evaluate_documents(&base, &eval_ctx, None);
    let applied = &evaluated.documents;
    let at_path = |item_path: Option<&str>, target_path: &str| -> bool {
        item_path.is_some_and(|p| ctx.style.same(p, target_path))
    };

    let mut view_targets = Vec::with_capacity(loaded_docs.len());
    for (target, doc) in &loaded_docs {
        let normalized = applied.iter().find(|d| at_path(d.path.as_deref(), &target.path));
        let raw_plugins = document_plugins(doc).map_err(|e| map_fail(mapped(e)))?;
        let consistent = doc.exists && normalized.is_some_and(|n| n.plugins == raw_plugins);
        let sources: Vec<ConfiguredSource> = evaluated
            .snapshot
            .configured
            .sources
            .iter()
            .filter(|s| at_path(s.path.as_deref(), &target.path))
            .cloned()
            .collect();
        let rules: Vec<ConfiguredRule> = evaluated
            .snapshot
            .configured
            .rules
            .iter()
            .filter(|r| at_path(r.path.as_deref(), &target.path))
            .cloned()
            .collect();
        view_targets.push(PluginDocumentsTarget {
            scope: target.scope,
            document: doc.clone(),
            raw_plugins,
            order: normalized.map(|n| n.order),
            consistent,
            sources,
            rules,
        });
    }

    let view = PluginDocumentsView {
        ctx: &ctx,
        all_sources: evaluated.snapshot.configured.sources,
        runtime: evaluated.snapshot.runtime,
        controls: evaluated.snapshot.controls,
        sequence: evaluated.sequence,
        documents: applied,
        targets: view_targets,
    };

    let updates = edit(&view)?;
    if updates.is_empty() {
        return Ok(());
    }

    // Prepare changed files in physical write-path order to prevent lock inversion.
    let mut plan: Vec<(Scope, Document, jsonc::Text)> = Vec::with_capacity(updates.len());
    for (upd_scope, updated) in updates {
        let (_, doc) = loaded_docs.iter().find(|(t, _)| t.scope == upd_scope).ok_or_else(|| {
            map_fail(fail(Status::SERVICE_UNAVAILABLE, "OpenCode configuration scope is unavailable"))
        })?;
        plan.push((upd_scope, doc.clone(), updated));
    }
    plan.sort_by(|a, b| a.1.write.cmp(&b.1.write));

    let app_commit = app.clone();
    let endpoint = ctx.endpoint.clone();
    let workspace = ctx.workspace.clone();
    tokio::task::spawn_blocking(move || {
        let _held = (admitted, project_guard, global_guard);
        let mut prepared: Vec<(Scope, fs::Prepared)> = Vec::with_capacity(plan.len());
        for (item_scope, doc, updated) in plan {
            assert_current(&app_commit, &endpoint, &workspace, principal.as_ref()).map_err(map_fail)?;
            let prep = fs::prepare(&doc, &updated).map_err(|e| map_fail(mapped(e)))?;
            prepared.push((item_scope, prep));
        }
        for (_, prep) in &prepared {
            prep.verify().map_err(|e| map_fail(mapped(e)))?;
        }
        // Safety commit order: dependent cleanup first, confirmed source document last.
        // Keep every `Prepared` (and its replacement lock) alive until the whole batch completes.
        prepared.sort_by_key(|(item_scope, _)| usize::from(*item_scope == scope));
        for (_, prep) in &mut prepared {
            prep.commit_in_place(
                |e| map_fail(mapped(e)),
                || guard_current(&app_commit, &endpoint, None, &workspace, principal.as_ref()).map_err(map_fail),
                || Ok(()),
            )?;
        }
        drop(prepared);
        Ok(())
    })
    .await
    .map_err(|_| map_fail(Fail::Generic))?
}
