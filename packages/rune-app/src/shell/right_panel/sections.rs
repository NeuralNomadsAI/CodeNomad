use crate::{State, screen, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{info_trigger, status_panel};

use super::super::right_panel_customize::{
    self, CORE_STATUS_SECTION_IDS, SECTION_AUTOMATIONS, SECTION_BACKGROUND_PROCESSES, SECTION_GOAL,
    SECTION_JOBS, SECTION_MCP, SECTION_PERMISSIONS, SECTION_PLUGINS, SECTION_PROVIDER_USAGE,
    SECTION_TOKENS,
};

const TOKENS_INFO_KEY: &str = "tokens";

pub(in crate::shell) fn section_info_tip(
    s: &State,
    button_key: &'static str,
    info_id: &'static str,
    label: &str,
    help: &str,
) -> El {
    info_trigger::tip(
        label,
        help,
        s.status_services.open_info == Some(info_id),
        screen::action(&s.input_scope, move |s| {
            s.status_services.open_info = if s.status_services.open_info == Some(info_id) {
                None
            } else {
                Some(info_id)
            };
        }),
    )
    .key(button_key)
}

pub(in crate::shell) fn close_info_tip(s: &mut State, info_id: &'static str) {
    if s.status_services.open_info == Some(info_id) {
        s.status_services.open_info = None;
    }
}

fn section_id_from_key(section_key: &'static str) -> &'static str {
    match section_key {
        "status-goal" => SECTION_GOAL,
        "status-automations" => SECTION_AUTOMATIONS,
        "status-tokens" => SECTION_TOKENS,
        "status-permissions" => SECTION_PERMISSIONS,
        "status-provider-usage" | "status-usage" => SECTION_PROVIDER_USAGE,
        "status-background-processes" => SECTION_BACKGROUND_PROCESSES,
        "status-jobs" => SECTION_JOBS,
        "status-mcp" => SECTION_MCP,
        "status-plugins" => SECTION_PLUGINS,
        other => other.strip_prefix("status-").unwrap_or(other),
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::shell) fn status_section_with_header(
    s: &State,
    section_key: &'static str,
    title: &str,
    expanded: bool,
    header_extra: Option<El>,
    summary: Option<&str>,
    info: Option<El>,
    body: Option<El>,
    toggle: impl Fn(&mut State) + 'static,
) -> El {
    let section_id = section_id_from_key(section_key);
    let dragging = s
        .status_services
        .customize
        .section_drag
        .is_dragging(section_id);
    let grip_label = t("instanceShell.rightPanel.customize.dragToReorder");
    let scope_drag = s.input_scope.clone();
    let scope_key = s.input_scope.clone();

    let header = status_panel::status_section_header_with_extra(
        section_id,
        title,
        expanded,
        None,
        header_extra,
        summary,
        info,
        grip_label,
        dragging,
        move |s: &mut State, _tx: &mut Tx| toggle(s),
        move |s: &mut State, drag: status_panel::SectionDrag, _tx: &mut Tx| {
            if s.current_scope(&scope_drag) {
                let available = available_section_ids(s);
                let displayed =
                    right_panel_customize::current().ordered_visible_sections(&available);
                s.status_services
                    .customize
                    .handle_section_drag(section_id, &displayed, drag);
            }
        },
        move |s: &mut State, delta: i8, _tx: &mut Tx| {
            if s.current_scope(&scope_key) {
                let available = available_section_ids(s);
                let displayed =
                    right_panel_customize::current().ordered_visible_sections(&available);
                right_panel_customize::mutate(|cfg| {
                    cfg.move_status_section(&displayed, section_id, delta)
                });
            }
        },
    );
    status_panel::status_section_item(section_key, header, expanded.then_some(body).flatten())
}

fn available_section_ids(s: &State) -> Vec<&'static str> {
    status_sections(s).into_iter().map(|(id, _)| id).collect()
}

/// Sections listed in the Right-Panel Customization popover (includes supported sections even
/// when currently empty so the user can always reorder or hide/show them).
pub(super) fn customizable_section_ids(s: &State) -> Vec<&'static str> {
    let attached = project_status_attached(s);
    let has_session = !s.screen.is_launcher() && s.agent.is_some();
    let mut ids = Vec::with_capacity(CORE_STATUS_SECTION_IDS.len());
    if s.status_services.goal.supported_in_panel()
        || (attached && status_supports(s, codenomad_client::session_goal::CAPABILITY))
    {
        ids.push(SECTION_GOAL);
    }
    if s.status_services.automations.customizable() || has_session || attached {
        ids.push(SECTION_AUTOMATIONS);
    }
    if attached || has_session {
        ids.push(SECTION_TOKENS);
    }
    if status_supports(s, "conversation-permissions")
        || s.status_permissions.has_backend()
        || super::super::status_permissions::customizable_in_panel(s)
    {
        ids.push(SECTION_PERMISSIONS);
    }
    if s.status_usage.attached() || status_supports(s, "provider-usage") {
        ids.push(SECTION_PROVIDER_USAGE);
    }
    if s.status_services.background_shells.supported()
        || (attached && status_supports(s, "background-shells"))
    {
        ids.push(SECTION_BACKGROUND_PROCESSES);
    }
    if !s.status_services.jobs.is_unsupported()
        && (s.status_services.jobs.customizable() || has_session || attached)
    {
        ids.push(SECTION_JOBS);
    }
    if attached || s.status_services.attached() {
        ids.push(SECTION_MCP);
        ids.push(SECTION_PLUGINS);
    }
    ids
}

fn project_status_attached(s: &State) -> bool {
    s.status_services.attached() || s.status_usage.attached()
}

fn status_supports(s: &State, capability: &str) -> bool {
    s.status_services.supports(capability)
        || s.status_usage.supports(capability)
        || s.screen
            .launcher()
            .and_then(|launcher| launcher.connection.as_ref())
            .is_some_and(|backend| backend.client.supports(capability))
}

fn tokens_section(s: &State) -> Option<El> {
    let expanded = s.status_services.tokens_expanded;
    let title = t("instanceShell.rightPanel.sections.tokens");
    let (inline_chips, summary) = match crate::chat::usage::session_header_chips(s, expanded) {
        Some((chips, text)) => (Some(chips), Some(text)),
        None => (None, None),
    };
    let thread_body = crate::chat::usage::session_thread_body(s);
    if inline_chips.is_none() && thread_body.is_none() {
        return None;
    }
    let body = expanded.then_some(thread_body).flatten();
    let info = section_info_tip(
        s,
        "status-tokens-info",
        TOKENS_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.tokens.tooltip"),
    );
    let dragging = s
        .status_services
        .customize
        .section_drag
        .is_dragging(SECTION_TOKENS);
    let grip_label = t("instanceShell.rightPanel.customize.dragToReorder");
    let scope_drag = s.input_scope.clone();
    let scope_key = s.input_scope.clone();
    let toggle = screen::action(&s.input_scope, |s| {
        s.status_services.tokens_expanded = !s.status_services.tokens_expanded;
        close_info_tip(s, TOKENS_INFO_KEY);
    });
    let header = status_panel::status_section_header(
        SECTION_TOKENS,
        title,
        expanded,
        inline_chips,
        summary.as_deref(),
        Some(info),
        grip_label,
        dragging,
        move |s: &mut State, _tx: &mut Tx| toggle(s),
        move |s: &mut State, drag: status_panel::SectionDrag, _tx: &mut Tx| {
            if s.current_scope(&scope_drag) {
                let available = available_section_ids(s);
                let displayed =
                    right_panel_customize::current().ordered_visible_sections(&available);
                s.status_services
                    .customize
                    .handle_section_drag(SECTION_TOKENS, &displayed, drag);
            }
        },
        move |s: &mut State, delta: i8, _tx: &mut Tx| {
            if s.current_scope(&scope_key) {
                let available = available_section_ids(s);
                let displayed =
                    right_panel_customize::current().ordered_visible_sections(&available);
                right_panel_customize::mutate(|cfg| {
                    cfg.move_status_section(&displayed, SECTION_TOKENS, delta)
                });
            }
        },
    );
    Some(status_panel::status_section_item(
        "status-tokens",
        header,
        body,
    ))
}

pub(super) fn status_sections(s: &State) -> Vec<(&'static str, El)> {
    let attached = project_status_attached(s);
    let show_tokens = attached || (!s.screen.is_launcher() && s.agent.is_some());

    let mut section_entries: Vec<(&'static str, El)> = Vec::new();
    if let Some(el) = super::super::status_goal::view(s) {
        section_entries.push((SECTION_GOAL, el));
    }
    if let Some(el) = super::super::status_automations::view(s) {
        section_entries.push((SECTION_AUTOMATIONS, el));
    }
    if show_tokens && let Some(el) = tokens_section(s) {
        section_entries.push((SECTION_TOKENS, el));
    }
    if let Some(el) = super::super::status_permissions::view_in_panel(s, false) {
        section_entries.push((SECTION_PERMISSIONS, el));
    }
    if let Some(el) = super::super::status_usage::section(s) {
        section_entries.push((SECTION_PROVIDER_USAGE, el));
    }
    if let Some(el) = super::super::status_background_shells::view(s) {
        section_entries.push((SECTION_BACKGROUND_PROCESSES, el));
    }
    if let Some(el) = super::super::status_jobs::view(s) {
        section_entries.push((SECTION_JOBS, el));
    }
    if let Some(el) = super::super::status_services::view_mcp(s) {
        section_entries.push((SECTION_MCP, el));
    }
    if let Some(el) = super::super::status_services::view_plugins(s) {
        section_entries.push((SECTION_PLUGINS, el));
    }

    section_entries
}
