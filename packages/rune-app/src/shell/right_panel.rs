use crate::{
    State, screen,
    strings::t,
    workspace::{self, RightPanelTab},
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{info_trigger, layout::Layout, shell, status_panel};

use super::right_panel_customize::{
    self, CORE_STATUS_SECTION_IDS, SECTION_AUTOMATIONS, SECTION_BACKGROUND_PROCESSES, SECTION_GOAL,
    SECTION_MCP, SECTION_PERMISSIONS, SECTION_PLUGINS, SECTION_PROVIDER_USAGE, SECTION_TOKENS,
};

const TOKENS_INFO_KEY: &str = "tokens";

pub(super) fn section_info_tip(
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

pub(super) fn close_info_tip(s: &mut State, info_id: &'static str) {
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
        "status-mcp" => SECTION_MCP,
        "status-plugins" => SECTION_PLUGINS,
        other => other.strip_prefix("status-").unwrap_or(other),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn status_section_with_header(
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
    let dragging = s.status_services.customize.dragging_section == Some(section_id);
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
    status_panel::status_section_item_dragging(
        section_key,
        header,
        expanded.then_some(body).flatten(),
        dragging,
    )
}

fn available_section_ids(s: &State) -> Vec<&'static str> {
    status_sections(s).into_iter().map(|(id, _)| id).collect()
}

/// Sections listed in the Right-Panel Customization popover (includes supported sections even
/// when currently empty so the user can always reorder or hide/show them).
fn customizable_section_ids(s: &State) -> Vec<&'static str> {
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
    if status_supports(s, "conversation-permissions") || s.status_permissions.has_backend() {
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
    if attached || s.status_services.attached() {
        ids.push(SECTION_MCP);
        ids.push(SECTION_PLUGINS);
    }
    ids
}

/// The tab the right panel shows: the saved one, else the first visible one.
pub(crate) fn effective_active_tab(s: &State) -> RightPanelTab {
    let mut available_tabs = vec![RightPanelTab::Status, RightPanelTab::Files];
    if workspace::mission_supported(s) {
        available_tabs.push(RightPanelTab::Missions);
    }
    let visible_tabs = right_panel_customize::current().ordered_visible_tabs(&available_tabs);
    let chosen = workspace::right_panel_tab(s);
    if visible_tabs.contains(&chosen) {
        chosen
    } else {
        visible_tabs
            .first()
            .copied()
            .unwrap_or(RightPanelTab::Status)
    }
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
    let dragging = s.status_services.customize.dragging_section == Some(SECTION_TOKENS);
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
    Some(status_panel::status_section_item_dragging(
        "status-tokens",
        header,
        body,
        dragging,
    ))
}

pub fn view(s: &State, width: f32, touch: bool, floating: bool) -> El {
    let config = right_panel_customize::current();
    let mut available_tabs = vec![RightPanelTab::Status, RightPanelTab::Files];
    if workspace::mission_supported(s) {
        available_tabs.push(RightPanelTab::Missions);
    }
    let visible_tabs = config.ordered_visible_tabs(&available_tabs);
    let chosen = workspace::right_panel_tab(s);
    let active_tab = if visible_tabs.contains(&chosen) {
        chosen
    } else {
        visible_tabs
            .first()
            .copied()
            .unwrap_or(RightPanelTab::Status)
    };

    let raw_entries: Vec<(String, (String, TabEntry))> = {
        let core = visible_tabs.iter().copied().map(|tab| {
            (
                right_panel_customize::tab_id(tab).to_owned(),
                (
                    right_panel_customize::tab_label(tab).to_owned(),
                    TabEntry::Core(tab),
                ),
            )
        });
        #[cfg(not(target_arch = "wasm32"))]
        {
            core.chain(s.panel_scripts.enabled().map(|package| {
                (
                    package.id.clone(),
                    (package.name.clone(), TabEntry::Script(package.id.clone())),
                )
            }))
            .collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            core.collect()
        }
    };
    let ordered_entries = config.order_tab_entries(raw_entries);
    #[cfg(not(target_arch = "wasm32"))]
    let script_view = crate::panel_scripts::view(s);
    #[cfg(target_arch = "wasm32")]
    let script_view: Option<El> = None;
    #[cfg(not(target_arch = "wasm32"))]
    let active_script_id = s
        .panel_scripts
        .active
        .as_deref()
        .filter(|_| script_view.is_some());
    #[cfg(target_arch = "wasm32")]
    let active_script_id: Option<&str> = None;

    let tab_ids: Vec<String> = ordered_entries.iter().map(|(id, _)| id.clone()).collect();
    let tab_id_refs: Vec<&str> = tab_ids.iter().map(String::as_str).collect();
    let tab_labels: Vec<&str> = ordered_entries
        .iter()
        .map(|(_, (label, _))| label.as_str())
        .collect();
    let chosen_index = ordered_entries
        .iter()
        .position(|(_, (_, entry))| match entry {
            TabEntry::Core(tab) => active_script_id.is_none() && *tab == active_tab,
            #[cfg(not(target_arch = "wasm32"))]
            TabEntry::Script(id) => active_script_id == Some(id.as_str()),
        })
        .unwrap_or(0);
    let entries_for_click: Vec<TabEntry> = ordered_entries
        .iter()
        .map(|(_, (_, entry))| entry.clone())
        .collect();
    let displayed_ids_for_move = tab_ids.clone();
    let scope_move = s.input_scope.clone();
    let rtl = rune_theme_codenomad::catalogue::direction(crate::strings::locale()) == "rtl";
    let picker = shell::panel_tabs_interactive(
        t("instanceShell.rightPanel.tabs.ariaLabel"),
        &tab_labels,
        chosen_index,
        rtl,
        Some(shell::PanelTabsInteraction {
            state: &s.status_services.customize.tab_strip,
            state_mut: |s: &mut State| &mut s.status_services.customize.tab_strip,
            ids: &tab_id_refs,
            can_reorder: !touch,
            on_move: std::rc::Rc::new(move |s: &mut State, from, target, after, tx: &mut Tx| {
                if !s.current_scope(&scope_move) {
                    return;
                }
                let displayed: Vec<&str> =
                    displayed_ids_for_move.iter().map(String::as_str).collect();
                if right_panel_customize::mutate(|cfg| {
                    cfg.reorder_tab(&displayed, from, target, after)
                }) {
                    tx.instant();
                }
            }),
        }),
        {
            let owner = s.input_scope.clone();
            move |s: &mut State, index, tx: &mut Tx| {
                if !s.current_scope(&owner) {
                    return;
                }
                if let Some(entry) = entries_for_click.get(index) {
                    select_tab(s, entry, tx);
                }
                tx.instant();
            }
        },
    )
    .key("right-panel-tabs");

    let scope_customize = s.input_scope.clone();
    let customize_btn = status_panel::customize_trigger(
        t("instanceShell.rightPanel.customize.toggle"),
        s.status_services.customize.popover_open,
        touch,
        move |s: &mut State, _tx: &mut Tx| {
            if s.current_scope(&scope_customize) {
                if s.status_services.customize.popover_open {
                    s.status_services.close_customization();
                } else {
                    s.status_services.customize.popover_open = true;
                }
            }
        },
    );

    let active_status = script_view.is_none() && active_tab == RightPanelTab::Status;
    let mut sections = if active_status {
        status_sections(s)
    } else {
        Vec::new()
    };
    let available_sections: Vec<&'static str> = sections.iter().map(|(id, _)| *id).collect();
    let popover_sections = if s.status_services.customize.popover_open {
        customizable_section_ids(s)
    } else {
        Vec::new()
    };
    let popover =
        right_panel_customize::popover_view(s, width, touch, &available_tabs, &popover_sections);

    #[cfg(not(target_arch = "wasm32"))]
    let detach_btn = active_script_id.map(|_| {
        let scope_detach = s.input_scope.clone();
        status_panel::detach_trigger(
            t("panelExtensions.detach"),
            touch,
            move |s: &mut State, tx: &mut Tx| {
                if s.current_scope(&scope_detach) {
                    crate::panel_scripts::detach_active(s, tx);
                    tx.instant();
                }
            },
        )
    });
    #[cfg(target_arch = "wasm32")]
    let detach_btn: Option<El> = None;

    crate::chat::reading::track_other_scroller_hover(
        col()
            .full_width()
            .full_height()
            .child(status_panel::right_panel_header_with_action(
                floating,
                true,
                touch,
                customize_btn,
                picker,
                detach_btn,
            ))
            .child(match (script_view, active_tab) {
                (Some(script), _) => script.remaining(),
                (None, RightPanelTab::Files) => {
                    let tree = if crate::git::mode(s) == crate::git::Mode::Workspace {
                        crate::files::tree(s, width, touch)
                    } else {
                        rune::el()
                    };
                    crate::git::panel(s, width, tree).remaining()
                }
                (None, RightPanelTab::Missions) => workspace::mission_panel(s, touch).remaining(),
                (None, RightPanelTab::Status) => {
                    let status_scroll = s.tool_diff_preferences.right_panel_status_scroll.clone();
                    let ordered = config.ordered_visible_sections(&available_sections);
                    let drag_preview = s
                        .status_services
                        .customize
                        .dragging_section
                        .zip(s.status_services.customize.dragging_section_preview);
                    let mut section_els = Vec::with_capacity(ordered.len());
                    for wanted in ordered {
                        let Some(pos) = sections.iter().position(|(id, _)| *id == wanted) else {
                            continue;
                        };
                        section_els.push(sections.swap_remove(pos).1);
                    }
                    let drop_indicator = drag_preview
                        .and_then(|(_, (indicator_y, _))| indicator_y)
                        .map(status_panel::status_section_drop_indicator);
                    let drag_ghost = drag_preview.map(|(dragging_id, (_, ghost_y))| {
                        status_panel::status_section_drag_ghost(
                            right_panel_customize::section_label(dragging_id),
                            ghost_y,
                        )
                    });
                    let dragging_active = s
                        .status_services
                        .customize
                        .dragging_section
                        .zip(s.status_services.customize.dragging_section_pointer);
                    let mut sections_col = col().full_width().children(section_els);
                    if let Some((section_id, pointer)) = dragging_active {
                        sections_col = sections_col.on_layout_tx(move |_: &mut State, _, tx| {
                            tx.live_only();
                            tx.read_elements(move |s: &mut State, elements, tx| {
                                if s.status_services.customize.dragging_section == Some(section_id)
                                    && let Some(preview) = status_panel::section_drag_preview(
                                        elements, section_id, pointer,
                                    )
                                    && s.status_services.customize.dragging_section_preview
                                        != Some(preview)
                                {
                                    s.status_services.customize.dragging_section_preview =
                                        Some(preview);
                                    tx.instant();
                                } else {
                                    tx.live_only();
                                }
                            });
                        });
                    }
                    col()
                        .key("status-sections-viewport")
                        .remaining()
                        .child(
                            col()
                                .full_width()
                                .full_height()
                                .scroll(rune::ScrollSpec {
                                    stick_bottom: false,
                                })
                                .on_scroll_offset(move |at| {
                                    status_scroll.set((at.offset[1], at.max[1]));
                                })
                                .child(sections_col),
                        )
                        .children(drag_ghost)
                        .children(drop_indicator)
                }
            })
            .children(popover),
        crate::chat::reading::HOVER_RIGHT_PANEL,
    )
}

#[derive(Clone)]
enum TabEntry {
    Core(RightPanelTab),
    #[cfg(not(target_arch = "wasm32"))]
    Script(String),
}

fn select_tab(s: &mut State, entry: &TabEntry, _tx: &mut Tx) {
    match entry {
        TabEntry::Core(tab) => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                s.panel_scripts.active = None;
            }
            s.status_services.close_customization();
            workspace::set_right_panel_tab(s, *tab);
        }
        #[cfg(not(target_arch = "wasm32"))]
        TabEntry::Script(id) => {
            s.status_services.close_customization();
            if crate::panel_scripts::focus_if_detached(s, id) {
                return;
            }
            s.panel_scripts.active = Some(id.clone());
        }
    }
}

fn status_sections(s: &State) -> Vec<(&'static str, El)> {
    let attached = project_status_attached(s);
    let show_tokens = attached || (!s.screen.is_launcher() && s.agent.is_some());

    let mut section_entries: Vec<(&'static str, El)> = Vec::new();
    if let Some(el) = super::status_goal::view(s) {
        section_entries.push((SECTION_GOAL, el));
    }
    if let Some(el) = super::status_automations::view(s) {
        section_entries.push((SECTION_AUTOMATIONS, el));
    }
    if show_tokens && let Some(el) = tokens_section(s) {
        section_entries.push((SECTION_TOKENS, el));
    }
    if let Some(el) = super::status_permissions::view_in_panel(s, false) {
        section_entries.push((SECTION_PERMISSIONS, el));
    }
    if let Some(el) = super::status_usage::section(s) {
        section_entries.push((SECTION_PROVIDER_USAGE, el));
    }
    if let Some(el) = super::status_background_shells::view(s) {
        section_entries.push((SECTION_BACKGROUND_PROCESSES, el));
    }
    if let Some(el) = super::status_services::view_mcp(s) {
        section_entries.push((SECTION_MCP, el));
    }
    if let Some(el) = super::status_services::view_plugins(s) {
        section_entries.push((SECTION_PLUGINS, el));
    }

    section_entries
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::content::Usage;
    use crate::files::test_http::Http;
    use crate::platform;
    use codenomad_client::{
        agent_api::Model,
        automations::{AutomationAction, AutomationStatus, AutomationTrigger, SessionAutomation},
    };
    use rune::{Env, Runtime};
    use rune_theme_codenomad::layout;
    use serde_json::json;

    #[test]
    fn status_tab_renders_background_shells_and_collapses_tokens_with_summary() {
        right_panel_customize::reset();
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            s.show_chat();
            s.status_services.bind(&http.backend);
            s.status_usage.bind(&http.backend);
            s.agent = Some(crate::agent::Ui::new(crate::agent::start(
                http.backend.clone(),
                s.wake.clone(),
            )));
            s.status_services.background_shells.items =
                vec![codenomad_client::background_shells::ShellInfo {
                    id: "sh_demo".into(),
                    command: "npm run dev -- --port 3000".into(),
                    cwd: "/repo".into(),
                    shell: "/bin/bash".into(),
                    file: "/tmp/sh_demo.log".into(),
                    status: "running".into(),
                    pid: Some(42),
                    exit_code: None,
                    signal: None,
                    metadata: Default::default(),
                    started_at: Some(1_700_000_000_000),
                    completed_at: None,
                }];

            let render = |s: &State, cx: &mut rune::Cx<State>| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("en", || view(s, 360.0, false, false))
                })
            };
            let mut rt = Runtime::new(s, render, (360.0, 640.0), Env::new(true, 1.0));
            rt.frame(0.0);

            let elements = rt.elements();
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-tokens"))
            );
            // ST11: expanded Tokens puts all 4 session chips (Input, Output, Reasoning, Cost)
            // directly on the header title row, and omits the thread total row for a standalone session.
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-session-usage-chip-3")),
                "ST11: expanded Tokens header must render 4 inline session chips (including Reasoning)"
            );
            assert!(
                elements
                    .iter()
                    .all(|el| el.key.as_deref() != Some("status-thread-usage")),
                "ST11: standalone session without child sessions must not render thread totals row"
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("right-panel-customize-toggle")),
                "ST6: customize button must render in right-panel header"
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-background-processes")),
                "ST2: Status tab must render Background Shells section when supported"
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("background-shell-row-sh_demo")),
                "ST2: Background Shells section must render active shell rows"
            );
            assert!(
                elements
                    .iter()
                    .all(|el| el.key.as_deref() != Some("background-shells-refresh")),
                "ST18: Background Shells list must follow title directly without a standalone refresh toolbar row"
            );

            rt.update(|s, tx| {
                s.status_services.tokens_expanded = false;
                tx.instant();
            });
            rt.frame(1.0);
            let folded_elements = rt.elements();
            assert!(
                folded_elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-session-usage-strip")),
                "ST11: collapsed Tokens header must render single-line chip strip"
            );
            assert!(
                folded_elements
                    .iter()
                    .all(|el| el.key.as_deref() != Some("status-session-usage-chip-3")),
                "ST11: collapsed Tokens header hides Reasoning chip (only Input, Output, Cost)"
            );
            let folded_a11y = rt.accessibility_json().to_string();
            assert!(
                folded_a11y.contains("Tokens · "),
                "collapsed Tokens header should expose inline summary in accessible label: {folded_a11y}"
            );
        });
    }

    #[test]
    fn status_tab_renders_automations_included_cost_and_respects_custom_order_and_hidden_mcp() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            s.show_chat();
            s.status_services.bind(&http.backend);
            s.status_usage.bind(&http.backend);
            let mut agent =
                crate::agent::Ui::new(crate::agent::start(http.backend.clone(), s.wake.clone()));
            agent.models = vec![Model {
                reference: json!({"id": "gemini-4-neon", "providerID": "agy-agent"}),
                label: "agy-agent · Gemini 4 Neon".into(),
                included: true,
                limit: None,
            }];
            agent.current = Some(json!({"id": "gemini-4-neon", "providerID": "agy-agent"}));
            agent.usage = Some(Usage {
                input: 669_000,
                output: 31_000,
                reasoning: 32_000,
                cache_read: 0,
                cache_write: 0,
                cost: 0.0,
            });
            s.agent = Some(agent);

            // ST1: live + done automations
            s.status_services.automations.items = vec![
                SessionAutomation {
                    id: "aut_live_1".into(),
                    name: "Veille Rune Android".into(),
                    status: AutomationStatus::Active,
                    trigger: AutomationTrigger::Every {
                        every: "15 minutes".into(),
                        tz: None,
                    },
                    tz: "Europe/Paris".into(),
                    action: AutomationAction::Prompt {
                        prompt: "Check".into(),
                        target_session: None,
                        target_subagent: None,
                    },
                    run_count: 36,
                    next_due_at: None,
                    last_run_at: None,
                    last_outcome: None,
                    last_output: None,
                    expires: None,
                    state_json: None,
                    running: false,
                    created_at: 1000.0,
                    updated_at: 2000.0,
                },
                SessionAutomation {
                    id: "aut_done_1".into(),
                    name: "Ancienne veille".into(),
                    status: AutomationStatus::Done,
                    trigger: AutomationTrigger::At {
                        at: "in 5 minutes".into(),
                        tz: None,
                    },
                    tz: "Europe/Paris".into(),
                    action: AutomationAction::Prompt {
                        prompt: "Done".into(),
                        target_session: None,
                        target_subagent: None,
                    },
                    run_count: 1,
                    next_due_at: None,
                    last_run_at: Some(1500.0),
                    last_outcome: None,
                    last_output: None,
                    expires: None,
                    state_json: None,
                    running: false,
                    created_at: 1000.0,
                    updated_at: 1500.0,
                },
            ];

            // Populate one active plugin so the non-empty Plugins section renders for order verification.
            s.status_services.set_test_plugins(
                true,
                false,
                Some(codenomad_client::plugins::Snapshot {
                    directory: "/repo".into(),
                    controls_available: true,
                    targets: Vec::new(),
                    configured_sources: Vec::new(),
                    configured_rules: Vec::new(),
                    controls: Vec::new(),
                    runtime: vec![codenomad_client::plugins::RuntimeEntry {
                        key: "p1".into(),
                        managed_by_codenomad: false,
                        id: Some("p1".into()),
                        source: codenomad_client::plugins::RuntimeSource::Builtin,
                        gui_feature: false,
                        state: codenomad_client::plugins::RuntimeState::Active,
                    }],
                }),
            );

            // ST5: custom section order (plugins before tokens) and MCP hidden
            right_panel_customize::set_for_test(
                right_panel_customize::RightPanelCustomization::parse(
                    r#"{"statusSectionOrder":["plugins","tokens"],"hiddenStatusSectionIds":["mcp"]}"#,
                ),
            );

            let render = |s: &State, cx: &mut rune::Cx<State>| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("fr", || view(s, 360.0, false, false))
                })
            };
            let mut rt = Runtime::new(s, render, (360.0, 760.0), Env::new(true, 1.0));
            rt.frame(0.0);

            let a11y = rt.accessibility_json().to_string();
            assert!(
                a11y.contains("Veille Rune Android"),
                "ST1: active automation must render: {a11y}"
            );
            assert!(
                a11y.contains("Terminées (1)"),
                "ST1: collapsible done toggle must render: {a11y}"
            );
            assert!(
                a11y.contains("Inclus"),
                "ST3: subscription model cost must render Inclus: {a11y}"
            );

            let elements = rt.elements();
            assert!(
                !elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-mcp")),
                "ST5: hidden MCP section must not render"
            );
            let plugins_idx = elements
                .iter()
                .position(|el| el.key.as_deref() == Some("status-plugins"))
                .expect("plugins section");
            let tokens_idx = elements
                .iter()
                .position(|el| el.key.as_deref() == Some("status-tokens"))
                .expect("tokens section");
            assert!(
                plugins_idx < tokens_idx,
                "ST5: customized order must place plugins before tokens in tree order: {plugins_idx} vs {tokens_idx}"
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-grip-plugins")),
                "ST5: section header must expose drag/reorder grip handle"
            );
            right_panel_customize::reset();
        });
    }

    #[test]
    fn status_panel_matches_solid_st9_headers_and_st10_blue_active_badge_and_untruncated_run_count()
    {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            s.show_chat();
            s.phase = crate::Phase::Ready;
            s.status_services.bind(&http.backend);
            s.status_usage.bind(&http.backend);
            let mut agent =
                crate::agent::Ui::new(crate::agent::start(http.backend.clone(), s.wake.clone()));
            agent.usage = Some(Usage {
                input: 687_000,
                output: 2_000_000,
                reasoning: 776_000,
                cache_read: 0,
                cache_write: 0,
                cost: 0.0,
            });
            s.agent = Some(agent);
            s.status_services.automations.items = vec![SessionAutomation {
                id: "aut_live_1".into(),
                name: "Veille Rune Android (lot du 28/11, + #2717)".into(),
                status: AutomationStatus::Active,
                trigger: AutomationTrigger::Every {
                    every: "5 minutes".into(),
                    tz: Some("Europe/Paris".into()),
                },
                tz: "Europe/Paris".into(),
                action: AutomationAction::Prompt {
                    prompt: "Check".into(),
                    target_session: None,
                    target_subagent: None,
                },
                run_count: 363,
                next_due_at: Some(1_764_402_300_000.0),
                last_run_at: Some(1_764_402_000_000.0),
                last_outcome: None,
                last_output: None,
                expires: None,
                state_json: None,
                running: false,
                created_at: 1000.0,
                updated_at: 2000.0,
            }];
            s.status_services.set_test_plugins(
                true,
                false,
                Some(codenomad_client::plugins::Snapshot {
                    directory: "/repo".into(),
                    controls_available: true,
                    targets: Vec::new(),
                    configured_sources: Vec::new(),
                    configured_rules: Vec::new(),
                    controls: Vec::new(),
                    runtime: vec![codenomad_client::plugins::RuntimeEntry {
                        key: "p1".into(),
                        managed_by_codenomad: false,
                        id: Some("p1".into()),
                        source: codenomad_client::plugins::RuntimeSource::Builtin,
                        gui_feature: false,
                        state: codenomad_client::plugins::RuntimeState::Active,
                    }],
                }),
            );
            s.status_services.background_shells.items =
                vec![codenomad_client::background_shells::ShellInfo {
                    id: "sh_st9".into(),
                    command: "npm run dev".into(),
                    cwd: "/repo".into(),
                    shell: "/bin/bash".into(),
                    file: "/tmp/sh_st9.log".into(),
                    status: "running".into(),
                    pid: Some(42),
                    exit_code: None,
                    signal: None,
                    metadata: Default::default(),
                    started_at: Some(1_700_000_000_000),
                    completed_at: None,
                }];

            right_panel_customize::set_for_test(
                right_panel_customize::RightPanelCustomization::parse(
                    r#"{"statusSectionOrder":["permissions","provider-usage","tokens","plugins","background-processes"],"hiddenStatusSectionIds":["mcp"]}"#,
                ),
            );

            let render = |s: &State, cx: &mut rune::Cx<State>| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("fr", || view(s, 320.0, false, false))
                })
            };
            let mut rt = Runtime::new(s, render, (320.0, 760.0), Env::new(true, 1.0));
            rt.frame(0.0);

            let elements = rt.elements();

            // ST12: French Status Tokens displays `2.0M` and `$0.00` (never `2,0M` or `0,00 $US`).
            let all_texts: Vec<&str> = elements
                .iter()
                .filter_map(|el| el.text.as_deref())
                .collect();
            assert!(
                all_texts.contains(&"2.0M") && all_texts.contains(&"$0.00"),
                "ST12: French Tokens chips must format as `2.0M` and `$0.00`: {all_texts:?}"
            );

            // ST5/ST13: Pascal's Solid order renders with MCP hidden.
            assert!(
                elements
                    .iter()
                    .all(|el| el.key.as_deref() != Some("status-mcp")),
                "ST5/ST13: MCP must stay hidden"
            );
            let tokens_idx = elements
                .iter()
                .position(|el| el.key.as_deref() == Some("status-tokens"))
                .expect("tokens section");
            let plugins_idx = elements
                .iter()
                .position(|el| el.key.as_deref() == Some("status-plugins"))
                .expect("plugins section");
            let shells_idx = elements
                .iter()
                .position(|el| el.key.as_deref() == Some("status-background-processes"))
                .expect("shells section");
            assert!(
                tokens_idx < plugins_idx && plugins_idx < shells_idx,
                "ST5: expected tokens < plugins < shells, got {tokens_idx}, {plugins_idx}, {shells_idx}"
            );

            // ST9/ST15: section header is compact and flush (<= 34px tall, square corners, no boxed fill).
            let plugins_section = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("status-plugins"))
                .expect("plugins section container");
            let plugins_trigger = elements
                .iter()
                .find(|el| {
                    el.key.as_deref() == Some("trigger")
                        && el.path.starts_with(&format!("{}/", plugins_section.path))
                })
                .expect("plugins header trigger");
            assert_eq!(plugins_trigger.radius, 0.0, "ST9/ST15: header stays square");
            assert!(
                (36.0..=42.0).contains(&plugins_trigger.rect[3]),
                "BA36: Solid accordion header height expected in 36..=42px, got {:?}",
                plugins_trigger.rect
            );

            // ST10: Active badge uses blue accent neutral tint (b > g), not green, and run count
            // `363×` renders untruncated next to a long automation name at 320px width.
            let badge = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("automation-badge-aut_live_1"))
                .expect("active automation badge");
            assert!(
                badge.fill.b > badge.fill.g && badge.fill.b > badge.fill.r,
                "ST10: Active badge must be blue (badge-neutral-bg), got {:?}",
                badge.fill
            );
            let meta = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("automation-meta-aut_live_1"))
                .expect("automation meta text");
            let meta_text = meta.text.as_deref().unwrap_or_default();
            assert!(
                meta_text.contains("363×"),
                "ST10: automation meta must include `363×`, got {meta_text:?}"
            );
            assert!(
                meta.rect[2] >= 50.0,
                "ST10: automation meta must keep enough width to avoid truncating time + `363×`: {:?}",
                meta.rect
            );
            right_panel_customize::reset();
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn status_tab_hides_empty_sections_keeps_all_customizable_and_spaces_collapsed_summaries() {
        use codenomad_client::{
            automations::{
                AutomationAction, AutomationStatus, AutomationTrigger, SessionAutomation,
            },
            background_shells::ShellInfo,
            plugins::{
                RuntimeEntry, RuntimeSource, RuntimeState, Snapshot as PluginSnapshot,
                mcp::{McpServer, McpSnapshot, McpState},
            },
            provider_usage::Usage,
            session_goal::{Goal, GoalStatus},
        };
        use rune::{Env, Runtime};
        use rune_theme_codenomad::layout;
        use serde_json::json;

        crate::platform::block_on(async {
            right_panel_customize::reset();
            let http = Http::new().await;
            let mut b = http.backend.clone();
            b.session = "ses_clean".into();
            b.session_directory = Some("/repo".into());
            let attest = {
                let backend = b.clone();
                tokio::spawn(async move { backend.attest_server().await })
            };
            http.accept()
                .await
                .reply(
                    200,
                    json!({
                        "serverId": "fixture",
                        "apiContract": 1,
                        "capabilities": [
                            codenomad_client::session_goal::CAPABILITY,
                            "conversation-permissions",
                            "provider-usage",
                            "background-shells"
                        ]
                    }),
                )
                .await;
            attest.await.unwrap().unwrap();

            let mut empty = crate::init();
            empty.show_chat();
            empty.status_services.customize.popover_open = true;
            empty.status_services.bind(&b);
            empty.status_services.online(true);
            empty.status_usage.set_test_state(
                b.clone(),
                true,
                Some(
                    serde_json::from_value(json!({
                        "requestedProviderId": "acme",
                        "providerName": "Acme",
                        "supported": false,
                        "configured": true,
                        "ok": true,
                        "windows": {}
                    }))
                    .unwrap(),
                ),
            );
            empty.status_services.set_test_mcp(
                true,
                Some(McpSnapshot {
                    directory: "/repo".into(),
                    servers: Vec::new(),
                }),
            );
            empty.status_services.set_test_plugins(true, true, None);

            let render = |s: &State, cx: &mut rune::Cx<State>| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("en", || view(s, 360.0, false, false))
                })
            };
            let mut rt = Runtime::new(empty, render, (360.0, 900.0), Env::new(true, 1.0));
            rt.frame(0.0);
            let els = rt.elements();
            for hidden_key in [
                "status-goal",
                "status-automations",
                "status-tokens",
                "status-provider-usage",
                "status-background-processes",
                "status-mcp",
                "status-plugins",
            ] {
                assert!(
                    els.iter().all(|el| el.key.as_deref() != Some(hidden_key)),
                    "empty section `{hidden_key}` must stay hidden in Status tab"
                );
            }
            // Customize popover still exposes Goal, Automations, and all other customizable sections.
            for section_id in [
                SECTION_GOAL,
                SECTION_AUTOMATIONS,
                SECTION_TOKENS,
                SECTION_PERMISSIONS,
                SECTION_PROVIDER_USAGE,
                SECTION_BACKGROUND_PROCESSES,
                SECTION_MCP,
                SECTION_PLUGINS,
            ] {
                let row_key = format!("customize-section-{section_id}");
                assert!(
                    els.iter()
                        .any(|el| el.key.as_deref() == Some(row_key.as_str())),
                    "customize popover must keep section `{section_id}` configurable even when empty"
                );
            }

            // Now populate every section and collapse them all: verify each collapsed header shows
            // its summary cleanly spaced away from the section title.
            let mut pop = crate::init();
            pop.show_chat();
            let (mut reader, _lane) = crate::chat::reader::Reader::open();
            reader.install(false);
            pop.reader = Some(reader);
            pop.status_services.bind(&b);
            pop.status_services.online(true);
            pop.status_usage.set_test_state(
                b.clone(),
                false,
                Some(
                    serde_json::from_value::<Usage>(json!({
                        "requestedProviderId": "opencode-console",
                        "providerName": "OpenCode Console",
                        "supported": true,
                        "configured": true,
                        "ok": true,
                        "windows": {
                            "5h": { "usedPercent": 42.0, "resetAt": 1800000000000.0 }
                        }
                    }))
                    .unwrap(),
                ),
            );
            pop.status_services.goal.expanded = false;
            pop.status_services.goal.goal = Some(Goal {
                id: "goal_1".into(),
                objective: "Ship Status cleanup".into(),
                status: GoalStatus::Active,
                rounds: 2.0,
                max_rounds: 8.0,
                reason: None,
                updated_at: 1.0,
            });
            pop.status_services.automations.expanded = false;
            pop.status_services.automations.items = vec![
                SessionAutomation {
                    id: "aut_a".into(),
                    name: "Watcher".into(),
                    status: AutomationStatus::Active,
                    trigger: AutomationTrigger::Every {
                        every: "5m".into(),
                        tz: None,
                    },
                    tz: "UTC".into(),
                    action: AutomationAction::Prompt {
                        prompt: "Check".into(),
                        target_session: None,
                        target_subagent: None,
                    },
                    run_count: 1,
                    next_due_at: None,
                    last_run_at: None,
                    last_outcome: None,
                    last_output: None,
                    expires: None,
                    state_json: None,
                    running: false,
                    created_at: 1.0,
                    updated_at: 1.0,
                },
                SessionAutomation {
                    id: "aut_d".into(),
                    name: "Finished".into(),
                    status: AutomationStatus::Done,
                    trigger: AutomationTrigger::At {
                        at: "2026-12-01T00:00:00Z".into(),
                        tz: None,
                    },
                    tz: "UTC".into(),
                    action: AutomationAction::Shell {
                        command: "echo done".into(),
                    },
                    run_count: 1,
                    next_due_at: None,
                    last_run_at: None,
                    last_outcome: None,
                    last_output: None,
                    expires: None,
                    state_json: None,
                    running: false,
                    created_at: 1.0,
                    updated_at: 1.0,
                },
            ];
            pop.status_services.background_shells.expanded = false;
            pop.status_services.background_shells.items = vec![ShellInfo {
                id: "sh_1".into(),
                command: "npm run dev".into(),
                cwd: "/repo".into(),
                shell: "/bin/bash".into(),
                file: "/tmp/sh_1.log".into(),
                status: "running".into(),
                pid: Some(11),
                exit_code: None,
                signal: None,
                metadata: serde_json::Map::from_iter([("sessionID".into(), json!("ses_clean"))]),
                started_at: Some(1_700_000_000_000),
                completed_at: None,
            }];
            pop.status_services.set_test_mcp(
                false,
                Some(McpSnapshot {
                    directory: "/repo".into(),
                    servers: vec![
                        McpServer {
                            name: "docs".into(),
                            status: McpState::Running,
                        },
                        McpServer {
                            name: "db".into(),
                            status: McpState::Stopped,
                        },
                    ],
                }),
            );
            pop.status_services.set_test_plugins(
                false,
                false,
                Some(PluginSnapshot {
                    directory: "/repo".into(),
                    controls_available: true,
                    targets: Vec::new(),
                    configured_sources: Vec::new(),
                    configured_rules: Vec::new(),
                    controls: Vec::new(),
                    runtime: vec![RuntimeEntry {
                        key: "p1".into(),
                        managed_by_codenomad: false,
                        id: Some("p1".into()),
                        source: RuntimeSource::Package {
                            target: "@acme/alpha".into(),
                            version: Some("1.0.0".into()),
                            revision: None,
                            outdated: false,
                            updating: false,
                        },
                        gui_feature: false,
                        state: RuntimeState::Active,
                    }],
                }),
            );
            pop.status_permissions.set_test_expanded(false);

            let mut rt2 = Runtime::new(pop, render, (360.0, 900.0), Env::new(true, 1.0));
            rt2.frame(0.0);
            let els2 = rt2.elements();

            // Collapsed Usage shows its compact first quota bar in the header, spaced from title.
            let usage_bar = els2
                .iter()
                .find(|el| el.key.as_deref() == Some("status-usage-header-quota-bar"))
                .expect("collapsed Usage header must display the compact quota bar");
            let usage_sec = els2
                .iter()
                .find(|el| el.key.as_deref() == Some("status-provider-usage"))
                .expect("status-provider-usage section");
            let usage_prefix = format!("{}/", usage_sec.path);
            let usage_extra_prefix = format!(
                "{}/",
                els2.iter()
                    .find(|el| el.key.as_deref() == Some("status-section-extra-provider-usage"))
                    .expect("usage extra container")
                    .path
            );
            let usage_title = els2
                .iter()
                .find(|el| {
                    el.path.starts_with(&usage_prefix)
                        && el.text.is_some()
                        && !el.path.starts_with(&usage_extra_prefix)
                })
                .expect("usage title");
            assert!(
                usage_bar.rect[0] - (usage_title.rect[0] + usage_title.rect[2]) >= 8.0,
                "collapsed Usage quota bar must have breathing space from title"
            );

            // Collapsed Goal shows its pill + rounds summary, spaced from title.
            let goal_summary = els2
                .iter()
                .find(|el| el.key.as_deref() == Some("status-goal-collapsed-summary"))
                .expect("collapsed Goal header must display status pill + rounds");
            let goal_sec = els2
                .iter()
                .find(|el| el.key.as_deref() == Some("status-goal"))
                .expect("status-goal section");
            let goal_prefix = format!("{}/", goal_sec.path);
            let goal_extra_prefix = format!(
                "{}/",
                els2.iter()
                    .find(|el| el.key.as_deref() == Some("status-section-extra-goal"))
                    .expect("goal extra container")
                    .path
            );
            let goal_title = els2
                .iter()
                .find(|el| {
                    el.path.starts_with(&goal_prefix)
                        && el.text.is_some()
                        && !el.path.starts_with(&goal_extra_prefix)
                })
                .expect("goal title");
            assert!(
                goal_summary.rect[0] - (goal_title.rect[0] + goal_title.rect[2]) >= 8.0,
                "collapsed Goal summary must have breathing space from title"
            );

            // Verify every collapsed header summary has horizontal breathing space from its title.
            for (section_key, section_id, expected_summary) in [
                ("status-automations", SECTION_AUTOMATIONS, "1"),
                (
                    "status-background-processes",
                    SECTION_BACKGROUND_PROCESSES,
                    "1 Running",
                ),
                ("status-mcp", SECTION_MCP, "1/2"),
                ("status-plugins", SECTION_PLUGINS, "1"),
            ] {
                let sec = els2
                    .iter()
                    .find(|el| el.key.as_deref() == Some(section_key))
                    .unwrap_or_else(|| panic!("missing section `{section_key}`"));
                let summary_row_key = format!("status-section-summary-{section_id}");
                let summary_row = els2
                    .iter()
                    .find(|el| el.key.as_deref() == Some(summary_row_key.as_str()))
                    .unwrap_or_else(|| panic!("missing summary row `{summary_row_key}`"));
                let summary_prefix = format!("{}/", summary_row.path);
                let summary = els2
                    .iter()
                    .find(|el| el.path.starts_with(&summary_prefix) && el.text.is_some())
                    .unwrap_or_else(|| panic!("missing collapsed summary text in `{section_key}`"));
                let prefix = format!("{}/", sec.path);
                let title = els2
                    .iter()
                    .find(|el| {
                        el.path.starts_with(&prefix)
                            && el.text.is_some()
                            && !el.path.starts_with(&summary_prefix)
                    })
                    .unwrap_or_else(|| panic!("missing title in `{section_key}`"));
                assert!(
                    summary
                        .text
                        .as_deref()
                        .is_some_and(|text| text.contains(expected_summary)),
                    "`{section_key}` summary {:?} must contain `{expected_summary}`",
                    summary.text
                );
                let gap = summary.rect[0] - (title.rect[0] + title.rect[2]);
                assert!(
                    gap >= 8.0,
                    "`{section_key}` collapsed summary must have breathing space from title (gap={gap:.1}px)"
                );
            }
            right_panel_customize::reset();
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn selecting_script_tab_closes_customization_popover() {
        let mut s = crate::init();
        let mut backend =
            crate::backend::Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));
        let pkg = codenomad_client::panel_scripts::Package {
            id: "neuralnomads.audit".into(),
            name: "Audit Panel".into(),
            version: "0.1.0".into(),
            api_version: 1,
            digest: "d1".into(),
            author: "NeuralNomadsAI".into(),
            license: "MIT".into(),
            repository: "https://github.com/NeuralNomadsAI/CodeNomad-Panels".into(),
            description: String::new(),
            permissions: vec!["session.context".into()],
            enabled: true,
            integration_id: None,
        };
        let modules = vec![(
            "init.js".to_owned(),
            "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('Audit'); } };"
                .to_owned(),
        )];
        s.panel_scripts.start_for_test(&pkg, modules, &s.wake);

        let mut tx = Tx::default();
        s.status_services.customize.popover_open = true;
        select_tab(&mut s, &TabEntry::Script(pkg.id.clone()), &mut tx);
        assert_eq!(
            s.panel_scripts.active.as_deref(),
            Some("neuralnomads.audit")
        );
        assert!(!s.status_services.customize.popover_open);

        // Selecting a detached script tab also closes customization without stealing right-panel focus.
        crate::panel_scripts::detach_active(&mut s, &mut tx);
        assert_eq!(s.panel_scripts.active, None);
        s.status_services.customize.popover_open = true;
        select_tab(&mut s, &TabEntry::Script(pkg.id), &mut tx);
        assert_eq!(s.panel_scripts.active, None);
        assert!(!s.status_services.customize.popover_open);
    }
}
