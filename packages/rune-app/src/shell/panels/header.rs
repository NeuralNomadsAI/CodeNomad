use super::super::{command_palette, connection, sidebar};
use super::header_menu;
use crate::{State, strings};
use rune::{El, text};
use rune_theme_codenomad::{
    catalogue, layout, shell,
    shell::notices::sidebar::{SessionBadgeKind, session_status_pill},
};

pub(super) fn is_compact_mobile_at(s: &State, center_width: f32, touch: bool) -> bool {
    (center_width > 0.0 && center_width < 480.0) || (touch && s.shell.portrait)
}

pub(super) fn header_actions_collapsed_at(
    s: &State,
    center_width: f32,
    reserve_left: bool,
    reserve_right: bool,
    touch: bool,
) -> bool {
    if is_compact_mobile_at(s, center_width, touch) {
        return true;
    }
    if center_width <= 0.0 {
        return false;
    }
    let inset_w = |reserved: bool| {
        if reserved {
            if touch { 56.0 } else { 44.0 }
        } else {
            12.0
        }
    };
    let row_budget = (center_width - inset_w(reserve_left) - inset_w(reserve_right)).max(0.0);
    let threshold = if header_status_pill(s, false).is_some() {
        460.0
    } else {
        380.0
    };
    row_budget < threshold
}

impl super::Panels {
    pub(crate) fn header_mounted(&self, s: &State) -> bool {
        s.screen.launcher().is_some_and(|l| l.project.is_some())
            || !s.chat_title.is_empty()
            || s.files.is_some()
    }

    pub(crate) fn context_avail_tokens(&self, s: &State) -> Option<u64> {
        context_avail_tokens(s)
    }
}

fn header_status_pill(s: &State, wide: bool) -> Option<El> {
    if s.screen.is_launcher() {
        return None;
    }
    let render_locale = strings::locale();
    let row_status = crate::workspace::active_session(s)
        .and_then(|id| crate::workspace::session_badge_state(s, id));
    let (kind, label, tooltip): (
        SessionBadgeKind,
        std::borrow::Cow<'static, str>,
        Option<String>,
    ) = if matches!(
        row_status,
        Some(crate::workspace::SessionRowStatus::NeedsPermission)
    ) || s.agent.as_ref().is_some_and(|a| a.has_own_permissions())
    {
        (
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.needsPermission")),
            None,
        )
    } else if matches!(
        row_status,
        Some(crate::workspace::SessionRowStatus::NeedsInput)
    ) || s.agent.as_ref().is_some_and(|a| a.has_own_forms())
    {
        (
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.needsInput")),
            None,
        )
    } else if let Some(crate::workspace::SessionRowStatus::Retrying {
        seconds,
        attempt,
        ref details,
    }) = row_status
    {
        let text = if seconds > 0 {
            std::borrow::Cow::Owned(sidebar::format_retrying_in(render_locale, seconds))
        } else {
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.retrying"))
        };
        let text = if details.quota && seconds > 0 {
            let duration = if wide {
                text.into_owned()
            } else {
                sidebar::retry_duration(seconds)
            };
            std::borrow::Cow::Owned(format!(
                "{} · {duration}",
                strings::t("sessionList.status.quota")
            ))
        } else {
            text
        };
        let message = &details.message;
        let tip = (!message.is_empty() || attempt > 0).then(|| {
            catalogue::format(
                render_locale,
                "sessionList.status.retryTooltip",
                &[("message", message), ("attempt", &attempt.to_string())],
            )
        });
        (SessionBadgeKind::Retrying, text, tip)
    } else if s.phase.reconnecting() {
        (
            SessionBadgeKind::Retrying,
            std::borrow::Cow::Borrowed(strings::t("rune.reconnecting")),
            None,
        )
    } else if matches!(
        row_status,
        Some(crate::workspace::SessionRowStatus::Compacting)
    ) {
        (
            SessionBadgeKind::Compacting,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.compacting")),
            None,
        )
    } else if s.phase == crate::Phase::Streaming
        || s.agent.as_ref().is_some_and(|a| a.online && a.running)
    {
        (
            SessionBadgeKind::Working,
            std::borrow::Cow::Borrowed(strings::t("sessionList.status.working")),
            None,
        )
    } else {
        match row_status {
            Some(crate::workspace::SessionRowStatus::Working) => (
                SessionBadgeKind::Working,
                std::borrow::Cow::Borrowed(strings::t("sessionList.status.working")),
                None,
            ),
            Some(crate::workspace::SessionRowStatus::Interrupted) => (
                SessionBadgeKind::Interrupted,
                std::borrow::Cow::Borrowed(strings::t("sessionList.status.interrupted")),
                None,
            ),
            Some(crate::workspace::SessionRowStatus::Idle) => (
                SessionBadgeKind::Idle,
                std::borrow::Cow::Borrowed(strings::t("sessionList.status.idle")),
                None,
            ),
            Some(
                crate::workspace::SessionRowStatus::NeedsPermission
                | crate::workspace::SessionRowStatus::NeedsInput
                | crate::workspace::SessionRowStatus::Retrying { .. }
                | crate::workspace::SessionRowStatus::Compacting,
            )
            | None => return None,
        }
    };
    Some(session_status_pill::<State>(
        "session-header-status",
        kind,
        label.as_ref(),
        tooltip.as_deref(),
        None,
        None,
    ))
}

pub(super) fn header(
    s: &State,
    project: bool,
    docked: [Option<f32>; 2],
    touch: bool,
    center_width: f32,
    mobile_two_row: bool,
    collapsed_actions: bool,
) -> El {
    let title = if let Some((_, title)) = crate::launcher::pending_selection(s) {
        title
    } else if s.chat_title.is_empty() && project {
        crate::workspace::active_project_title(s).unwrap_or_else(|| {
            s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .map_or("", |p| &p.path)
        })
    } else {
        &s.chat_title
    };
    let left_open = project && s.shell.visible(0);
    let active_conversation = crate::workspace::active_session(s).is_some()
        || s.agent.is_some()
        || !s.chat_title.is_empty();
    let reserve = |i: usize| project && docked[i].is_none();
    let reserve_left = reserve(0);
    let reserve_right = reserve(1);
    let inset_w = |reserved: bool| {
        if reserved {
            if touch { 56.0 } else { 44.0 }
        } else {
            12.0
        }
    };
    let row_budget = if center_width > 0.0 {
        (center_width - inset_w(reserve_left) - inset_w(reserve_right)).max(0.0)
    } else {
        0.0
    };
    let retry = connection_retry(s);

    if mobile_two_row {
        let (meter_density, show_connection_label) = if row_budget == 0.0 {
            (shell::ContextMeterDensity::DialOnly, false)
        } else if row_budget >= 310.0 && retry.is_none() {
            (shell::ContextMeterDensity::Full, true)
        } else if row_budget >= 290.0 {
            (shell::ContextMeterDensity::Compact, retry.is_none())
        } else {
            (shell::ContextMeterDensity::DialOnly, false)
        };
        let mut top_actions = Vec::with_capacity(6);
        if project || active_conversation {
            top_actions.push(context_meter(s, meter_density, touch));
        }
        top_actions.push(shell::spacer().key("session-header-spacer-left"));
        if let Some(pill) = header_status_pill(s, false) {
            top_actions.push(pill);
            top_actions.push(shell::spacer().key("session-header-spacer-right"));
        }
        top_actions.push(header_menu::trigger(s, touch));
        top_actions.push(shell::connection_indicator(
            connection_dot(s),
            connection(s),
            show_connection_label,
        ));
        if let Some(retry) = retry {
            top_actions.push(retry);
        }
        let heading_text = if !title.is_empty() {
            title
        } else if project || active_conversation {
            strings::t("sessionList.session.untitled")
        } else {
            ""
        };
        let title_row = (!heading_text.is_empty())
            .then(|| shell::header_active_title(heading_text).key("chat-title"));
        return shell::header_two_row(reserve_left, reserve_right, touch, top_actions, title_row)
            .key("session-header");
    }

    let (meter_density, show_connection_label) = if row_budget == 0.0 {
        if touch {
            (shell::ContextMeterDensity::DialOnly, false)
        } else {
            (shell::ContextMeterDensity::Full, true)
        }
    } else if row_budget >= 410.0 && !touch {
        (shell::ContextMeterDensity::Full, true)
    } else if row_budget >= 340.0 {
        (shell::ContextMeterDensity::Full, false)
    } else if row_budget >= 290.0 {
        (shell::ContextMeterDensity::Compact, false)
    } else {
        (shell::ContextMeterDensity::DialOnly, false)
    };
    let meter = (project || active_conversation).then(|| context_meter(s, meter_density, touch));
    let show_center_title = !left_open && !title.is_empty();
    let title_row = show_center_title.then(|| shell::header_active_title(title).key("chat-title"));
    let status_pill = header_status_pill(s, !crate::breakpoints::is_narrow_viewport(row_budget));
    let mut actions = Vec::with_capacity(10);
    if let Some(meter) = meter {
        actions.push(meter);
    }
    actions.push(shell::spacer().key("session-header-spacer-left"));
    if let Some(pill) = status_pill {
        actions.push(pill);
        actions.push(shell::spacer().key("session-header-spacer-right"));
    }
    if collapsed_actions {
        actions.push(header_menu::trigger(s, touch));
    } else {
        // Mounting the inline actions removes the overflow trigger.
        actions.push(
            command_palette::trigger(s, touch).on_mount(|s: &mut State, tx| {
                if s.shell.header_menu_open || s.shell.pending_header_palette {
                    header_menu::close(s);
                    s.shell.pending_header_palette = false;
                    tx.instant();
                } else {
                    tx.live_only();
                }
            }),
        );
        if let Some(search) = crate::timeline::search::trigger(s) {
            actions.push(search);
        }
        if let Some(preview_btn) = crate::preview::view::header_toggle(s, touch) {
            actions.push(preview_btn);
        }
        if let Some(filters) = crate::settings::transcript_filters::trigger(s, touch) {
            actions.push(filters);
        }
        // Keep the empty slot so the row gap before the connection indicator stays unchanged.
        actions.push(rune::el());
    }
    actions.push(shell::connection_indicator(
        connection_dot(s),
        connection(s),
        show_connection_label,
    ));
    if let Some(retry) = retry {
        actions.push(retry);
    }
    if title_row.is_some() {
        shell::header_two_row(reserve_left, reserve_right, touch, actions, title_row)
            .key("session-header")
    } else {
        shell::header(reserve_left, reserve_right, touch, actions).key("session-header")
    }
}

fn context_avail_tokens(s: &State) -> Option<u64> {
    s.agent.as_ref().and_then(|agent| {
        let current = agent.current.as_ref()?;
        let provider = current["providerID"].as_str();
        let id = current["id"].as_str();
        let variant = current["variant"].as_str();
        let from_catalog = provider.zip(id).and_then(|(provider, id)| {
            let exact = agent.models.iter().find(|model| {
                model.reference["providerID"].as_str() == Some(provider)
                    && model.reference["id"].as_str() == Some(id)
                    && model.reference["variant"].as_str() == variant
            });
            exact
                .or_else(|| {
                    agent.models.iter().find(|model| {
                        model.reference["providerID"].as_str() == Some(provider)
                            && model.reference["id"].as_str() == Some(id)
                            && model.reference.get("variant").is_none()
                    })
                })
                .and_then(|model| model.limit.and_then(|limit| limit.available()))
        });
        from_catalog.or_else(|| {
            crate::agent_api::ModelLimit {
                input: current["limit"]["input"].as_u64(),
                context: current["limit"]["context"].as_u64(),
                output: None,
            }
            .available()
        })
    })
}

fn context_meter(s: &State, density: shell::ContextMeterDensity, touch: bool) -> El {
    let (used, avail) = if s.screen.is_launcher() {
        (0, None)
    } else {
        let used = s
            .messages
            .iter()
            .rev()
            .filter(|row| row.role == "assistant")
            .filter_map(|row| row.usage)
            .map(|u| {
                u.input
                    .saturating_add(u.cache_read)
                    .saturating_add(u.cache_write)
                    .saturating_add(u.output)
                    .saturating_add(u.reasoning)
            })
            .find(|&tokens| tokens > 0)
            .unwrap_or(0);
        let avail = context_avail_tokens(s).or_else(|| {
            s.reader
                .as_ref()
                .and_then(|reader| reader.cached_context_avail)
        });
        (used, avail)
    };
    let locale = strings::format_locale();
    let used_label = strings::t("instanceShell.metrics.usedLabel");
    let avail_label = strings::t("instanceShell.metrics.availableLabel");
    let used_compact = rune_theme_codenomad::usage::numbers::compact(locale, used);
    let used_exact = rune_theme_codenomad::usage::numbers::exact(locale, used);
    let (avail_compact, avail_exact) = match avail {
        Some(limit) => (
            rune_theme_codenomad::usage::numbers::compact(locale, limit),
            rune_theme_codenomad::usage::numbers::exact(locale, limit),
        ),
        None => ("--".to_owned(), "--".to_owned()),
    };
    let ratio = avail.map(|limit| (used as f32 / limit.max(1) as f32).min(1.0));
    let tooltip = match ratio {
        Some(value) => format!(
            "{used_label}: {used_exact} / {avail_label}: {avail_exact} ({}%)",
            (value * 100.0).round() as u32
        ),
        None => format!("{used_label}: {used_exact} / {avail_label}: {avail_exact}"),
    };
    if super::super::context_inspector::can_open(s) {
        let scope = s.input_scope.clone();
        shell::context_meter_button(
            used_label,
            &used_compact,
            avail_label,
            &avail_compact,
            ratio,
            density,
            &tooltip,
            strings::t("contextUsage.actions.open"),
            super::super::context_inspector::is_open(s),
            touch,
            crate::screen::action_tx(&scope, super::super::context_inspector::toggle),
        )
    } else {
        shell::context_meter(
            used_label,
            &used_compact,
            avail_label,
            &avail_compact,
            ratio,
            density,
            &tooltip,
        )
    }
}

fn connection_dot(s: &State) -> shell::ServiceDot {
    match s.phase {
        crate::Phase::Loading if s.loading_from_connected_workspace && !s.stream_offline => {
            shell::ServiceDot::Ready
        }
        crate::Phase::Ready | crate::Phase::Streaming => shell::ServiceDot::Ready,
        crate::Phase::Loading
        | crate::Phase::Reconnecting
        | crate::Phase::StreamDisconnected { .. } => shell::ServiceDot::Pending,
        crate::Phase::Failed => shell::ServiceDot::Error,
        #[cfg(target_arch = "wasm32")]
        crate::Phase::WorkspaceMissing => shell::ServiceDot::Pending,
        #[cfg(target_arch = "wasm32")]
        crate::Phase::RestoreFailed => shell::ServiceDot::Error,
    }
}

fn connection_retry(s: &State) -> Option<El> {
    let failed = s.phase == crate::Phase::Failed;
    #[cfg(target_arch = "wasm32")]
    let failed = failed || s.phase == crate::Phase::RestoreFailed;
    failed.then(|| {
        layout::button_tx(
            strings::t("sessionList.loadError.retry"),
            false,
            crate::screen::action_tx(&s.input_scope, crate::retry_connection),
        )
        .key("connection-retry")
    })
}

pub(super) fn connection_warning(s: &State) -> Option<El> {
    #[cfg(target_arch = "wasm32")]
    if s.phase == crate::Phase::WorkspaceMissing {
        return Some(text(connection(s)).role("status"));
    }
    match &s.phase {
        phase if phase.reconnecting() => Some(text(connection(s)).role("status")),
        _ => connection_retry(s),
    }
}
