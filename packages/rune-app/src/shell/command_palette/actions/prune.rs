use super::{Flight, PruneConfirm, PruneScanError, active_session_backend, can_prune};
use crate::{
    State,
    backend::Backend,
    platform,
    shell::{
        handle_unauthorized,
        notifications::{self, Category},
        shortcuts,
    },
    strings::{t, with_locale},
};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    message_actions::{
        CleanupOutcome, CleanupPlan, CleanupSelection, PruneBlocked, PruneUnavailable,
    },
    session_actions::is_unauthorized,
};
use rune::Tx;
use rune_theme_codenomad::{catalogue, shell::command_palette as theme};
use std::rc::Rc;

const FAILED_TITLE: &str = "commands.removeSessionTechnicalParts.failed.title";

fn prune_failure(
    s: &mut State,
    scope: &Rc<()>,
    title: &'static str,
    body: String,
    return_focus: Option<String>,
) {
    s.transcript_display
        .messages
        .report_session_prune_error(scope, title, body, return_focus);
}

pub(crate) fn run_remove_technical_parts(s: &mut State, return_focus: Option<String>, tx: &mut Tx) {
    if !can_prune(s) {
        return;
    }
    let Some(backend) = active_session_backend(s) else {
        return;
    };
    let scope = s.input_scope.clone();
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = match req_backend.preview_cleanup().await {
            Ok(plan) => Ok(plan),
            Err(err) => {
                if is_unauthorized(err.as_ref()) {
                    Err(PruneScanError::Unauthorized)
                } else if err.downcast_ref::<PruneUnavailable>().is_some() {
                    Err(PruneScanError::Unavailable)
                } else if let Some(blocked) = err.downcast_ref::<PruneBlocked>() {
                    Err(PruneScanError::Blocked(blocked.0.clone()))
                } else {
                    Err(PruneScanError::Failed(err.to_string()))
                }
            }
        };
        let _ = done_tx.send(result).await;
        wake();
    });
    s.command_palette.actions.flight = Some(Flight::PruneScan {
        scope,
        backend,
        return_focus,
        rx: done_rx,
    });
    tx.instant();
}

pub(in crate::shell::command_palette) fn cancel_prune(s: &mut State, tx: &mut Tx) {
    if s.command_palette
        .actions
        .prune_confirm
        .as_ref()
        .is_some_and(|c| c.submitting)
    {
        return;
    }
    let target = s
        .command_palette
        .actions
        .prune_confirm
        .take()
        .and_then(|c| c.return_focus);
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(in crate::shell::command_palette) fn confirm_prune(s: &mut State, tx: &mut Tx) {
    let valid = s
        .command_palette
        .actions
        .prune_confirm
        .as_ref()
        .is_some_and(|c| s.current_scope(&c.scope) && !c.submitting);
    if !valid {
        return;
    }
    let Some(confirm) = s.command_palette.actions.prune_confirm.as_mut() else {
        return;
    };
    let selection = confirm.selection;
    if !confirm.plan.as_ref().is_some_and(|p| p.selected(selection)) {
        return;
    }
    let Some(plan) = confirm.plan.take() else {
        return;
    };
    confirm.submitting = true;
    let scope = confirm.scope.clone();
    let backend = confirm.backend.clone();
    let return_focus = confirm.return_focus.clone();
    let req_backend = backend.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let outcome = req_backend.apply_cleanup(plan, selection).await;
        let _ = done_tx.send(outcome).await;
        wake();
    });
    s.command_palette.actions.cleanups.push(Flight::PruneApply {
        scope,
        backend,
        title: s.chat_title.trim().chars().take(180).collect(),
        return_focus,
        rx: done_rx,
    });
    tx.instant();
}

pub(super) fn poll_scan(
    s: &mut State,
    tx: &mut Tx,
    scope: Rc<()>,
    backend: Backend,
    return_focus: Option<String>,
    rx: Receiver<Result<CleanupPlan, PruneScanError>>,
) -> bool {
    match rx.try_recv() {
        Ok(Ok(plan)) => {
            if s.current_scope(&scope) {
                if let Some(plan) = plan.technical.as_ref().filter(|p| p.candidates.is_empty()) {
                    let loc = crate::settings::app_locale(s);
                    if plan.skipped > 0 {
                        let skipped = plan.skipped.to_string();
                        let body = catalogue::format(
                            loc,
                            "commands.removeSessionTechnicalParts.scanSkipped",
                            &[("count", &skipped)],
                        );
                        prune_failure(s, &scope, FAILED_TITLE, body, return_focus);
                    } else {
                        with_locale(loc, || {
                            notifications::emit(
                                s,
                                Category::Settings,
                                Some(
                                    t("commands.removeSessionTechnicalParts.empty.title")
                                        .to_owned(),
                                ),
                                t("commands.removeSessionTechnicalParts.empty.message"),
                            );
                        });
                        if let Some(target) = return_focus {
                            tx.return_focus(target, tx.focus_visible());
                        }
                    }
                } else if !shortcuts::modal_open(s) {
                    s.command_palette.actions.prune_confirm = Some(Box::new(PruneConfirm {
                        scope,
                        backend,
                        counts: plan
                            .technical
                            .as_ref()
                            .map(|p| (p.reasoning_count, p.tool_count, p.skipped)),
                        older_count: plan.older_count(),
                        plan: Some(plan),
                        selection: CleanupSelection::default(),
                        submitting: false,
                        return_focus,
                    }));
                    tx.focus_when_shown(theme::PRUNE_CANCEL, true);
                    tx.instant();
                } else if let Some(target) = return_focus {
                    tx.return_focus(target, tx.focus_visible());
                }
            }
            true
        }
        Ok(Err(err)) => {
            if matches!(err, PruneScanError::Unauthorized) {
                handle_unauthorized(s, &backend);
            } else if s.current_scope(&scope) {
                let loc = crate::settings::app_locale(s);
                let body = with_locale(loc, || match err {
                    PruneScanError::Blocked(reason) => t(match reason.as_str() {
                        "maintenance_required" => "session.pruning.maintenance_required",
                        "conflict" => "session.pruning.conflict",
                        "not_deletable" => "session.pruning.not_deletable",
                        "unsupported_storage" => "session.pruning.unsupported_storage",
                        _ => "session.pruning.unavailable",
                    })
                    .to_owned(),
                    PruneScanError::Failed(detail) if !detail.trim().is_empty() => detail,
                    _ => t("session.pruning.unavailable").to_owned(),
                });
                prune_failure(s, &scope, FAILED_TITLE, body, return_focus);
            }
            true
        }
        Err(TryRecvError::Empty) => {
            s.command_palette.actions.flight = Some(Flight::PruneScan {
                scope,
                backend,
                return_focus,
                rx,
            });
            false
        }
        Err(TryRecvError::Closed) => {
            if s.current_scope(&scope)
                && let Some(target) = return_focus
            {
                tx.return_focus(target, tx.focus_visible());
            }
            true
        }
    }
}

pub(super) fn poll_apply(
    s: &mut State,
    tx: &mut Tx,
    scope: Rc<()>,
    backend: Backend,
    title: String,
    return_focus: Option<String>,
    rx: Receiver<CleanupOutcome>,
) -> bool {
    match rx.try_recv() {
        Ok(outcome) => {
            let current = s.current_scope(&scope);
            if current {
                s.command_palette.actions.prune_confirm = None;
            }
            let unauthorized = outcome.error.as_deref().is_some_and(|e| is_unauthorized(e));
            // The stream may have returned us to the launcher before the
            // receipt arrives. Keep the deletion result outside that scope.
            let same_session = current
                || active_session_backend(s)
                    .is_some_and(|active| active.same_session_scope(&backend));
            if same_session || outcome.skipped > 0 || outcome.failed > 0 || outcome.error.is_some()
            {
                if same_session
                    && (outcome.trimmed > 0
                        || outcome.pruned > 0
                        || (outcome.error.is_some() && !unauthorized))
                {
                    crate::chat::message_actions::refresh_after_session_prune(s);
                }
                let loc = crate::settings::app_locale(s);
                let count =
                    |key, n: usize| catalogue::format(loc, key, &[("count", &n.to_string())]);
                let mut lines = Vec::new();
                if let Some(err) = outcome.error.as_deref() {
                    let reason = err.downcast_ref::<PruneBlocked>().map(|e| e.0.as_str());
                    lines.push(with_locale(loc, || {
                        t(match reason {
                            _ if outcome.trim_unconfirmed => "missions.cleanup.error.unconfirmed",
                            Some("conflict") => "commands.removeSessionTechnicalParts.changed",
                            Some("maintenance_required") => "session.pruning.maintenance_required",
                            Some("unsupported_storage") => "session.pruning.unsupported_storage",
                            _ => "session.pruning.unavailable",
                        })
                        .to_owned()
                    }));
                }
                if outcome.failed > 0 {
                    lines.push(count(
                        if outcome.failed == 1 {
                            "commands.removeSessionTechnicalParts.failed.message.one"
                        } else {
                            "commands.removeSessionTechnicalParts.failed.message.other"
                        },
                        outcome.failed,
                    ));
                }
                if outcome.skipped > 0 {
                    lines.push(count(
                        "commands.removeSessionTechnicalParts.scanSkipped",
                        outcome.skipped,
                    ));
                }
                if !lines.is_empty() && outcome.trimmed > 0 {
                    lines.insert(
                        0,
                        count(
                            "commands.removeSessionTechnicalParts.trimmed",
                            outcome.trimmed,
                        ),
                    );
                }
                let local = !current || unauthorized || outcome.trim_unconfirmed;
                if !local && (outcome.error.is_some() || outcome.failed > 0) {
                    // History already removed is not a failed removal.
                    let heading = if outcome.trimmed > 0 {
                        "commands.removeSessionTechnicalParts.label"
                    } else {
                        FAILED_TITLE
                    };
                    prune_failure(s, &scope, heading, lines.join("\n"), return_focus);
                } else {
                    if !lines.is_empty() {
                        let source = if title.is_empty() {
                            backend.session.clone()
                        } else {
                            format!("{title} · {}", backend.session)
                        };
                        notifications::local_error(s, &source, &lines.join("\n"));
                    } else if outcome.trimmed == 0 && outcome.pruned == 0 {
                        with_locale(loc, || {
                            notifications::emit(
                                s,
                                Category::Settings,
                                None,
                                t("commands.removeSessionTechnicalParts.empty.title"),
                            );
                        });
                    }
                    if current && let Some(target) = return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
            }
            if unauthorized {
                handle_unauthorized(s, &backend);
            }
            true
        }
        Err(TryRecvError::Empty) => {
            s.command_palette.actions.cleanups.push(Flight::PruneApply {
                scope,
                backend,
                title,
                return_focus,
                rx,
            });
            false
        }
        Err(TryRecvError::Closed) => {
            if s.current_scope(&scope) {
                s.command_palette.actions.prune_confirm = None;
                if let Some(target) = return_focus {
                    tx.return_focus(target, tx.focus_visible());
                }
            }
            true
        }
    }
}
