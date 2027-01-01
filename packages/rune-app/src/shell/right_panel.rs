mod sections;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(super) use sections::{close_info_tip, section_info_tip, status_section_with_header};

use crate::{
    State,
    strings::t,
    workspace::{self, RightPanelTab},
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{layout::Layout, shell, status_panel};

use super::right_panel_customize;
use sections::{customizable_section_ids, status_sections};

/// Resolves which core right-panel tab is active: the saved tab if visible, else the first visible tab.
pub(crate) fn resolve_active_tab(
    saved: Option<RightPanelTab>,
    mission_supported: bool,
) -> RightPanelTab {
    let mut available_tabs = vec![RightPanelTab::Status, RightPanelTab::Files];
    if mission_supported {
        available_tabs.push(RightPanelTab::Missions);
    }
    let visible_tabs = right_panel_customize::current().ordered_visible_tabs(&available_tabs);
    match saved {
        Some(chosen) if visible_tabs.contains(&chosen) => chosen,
        _ => visible_tabs
            .first()
            .copied()
            .unwrap_or(RightPanelTab::Status),
    }
}

/// The tab the right panel shows: the saved one, else the first visible one.
pub(crate) fn effective_active_tab(s: &State) -> RightPanelTab {
    if s.workspace.is_none() {
        return RightPanelTab::Status;
    }
    resolve_active_tab(
        workspace::saved_right_panel_tab(s),
        workspace::mission_supported(s),
    )
}

/// Activates an enabled running docked extension on a new project tab when it sits first
/// in the right-panel tab order and no core tab has been saved yet.
pub(super) fn sync_default_script(s: &mut State) {
    if s.workspace.is_none()
        || workspace::saved_right_panel_tab(s).is_some()
        || s.panel_scripts.active.is_some()
    {
        return;
    }
    let config = right_panel_customize::current();
    let mut available_tabs = vec![RightPanelTab::Status, RightPanelTab::Files];
    if workspace::mission_supported(s) {
        available_tabs.push(RightPanelTab::Missions);
    }
    let visible_tabs = config.ordered_visible_tabs(&available_tabs);
    let raw_entries: Vec<(String, Option<String>)> = visible_tabs
        .into_iter()
        .map(|tab| (right_panel_customize::tab_id(tab).to_owned(), None))
        .chain(
            s.panel_scripts
                .enabled()
                .filter(|package| s.panel_scripts.can_activate_default(&package.id))
                .map(|package| (package.id.clone(), Some(package.id.clone()))),
        )
        .collect();
    if let Some((_, Some(script_id))) = config.order_tab_entries(raw_entries).into_iter().next() {
        s.panel_scripts.active = Some(script_id);
    }
}

pub fn view(s: &State, width: f32, touch: bool, floating: bool) -> El {
    let config = right_panel_customize::current();
    let mut available_tabs = vec![RightPanelTab::Status, RightPanelTab::Files];
    if workspace::mission_supported(s) {
        available_tabs.push(RightPanelTab::Missions);
    }
    let visible_tabs = config.ordered_visible_tabs(&available_tabs);
    let active_tab = effective_active_tab(s);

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
        core.chain(s.panel_scripts.enabled().map(|package| {
            (
                package.id.clone(),
                (package.name.clone(), TabEntry::Script(package.id.clone())),
            )
        }))
        .collect()
    };
    let ordered_entries = config.order_tab_entries(raw_entries);
    let script_view = crate::panel_scripts::view(s);
    let active_script_id = s
        .panel_scripts
        .active
        .as_deref()
        .filter(|_| script_view.is_some());

    let tab_ids: Vec<String> = ordered_entries.iter().map(|(id, _)| id.clone()).collect();
    let tab_id_refs: Vec<&str> = tab_ids.iter().map(String::as_str).collect();
    let tab_labels: Vec<&str> = ordered_entries
        .iter()
        .map(|(_, (label, _))| label.as_str())
        .collect();
    let tab_badges: Vec<Option<String>> = ordered_entries
        .iter()
        .map(|(_, (_, entry))| match entry {
            TabEntry::Core(_) => None,
            TabEntry::Script(id) => s.panel_scripts.tab_badge(id),
        })
        .collect();
    let tab_badge_refs: Vec<Option<&str>> = tab_badges.iter().map(Option::as_deref).collect();
    let chosen_index = ordered_entries
        .iter()
        .position(|(_, (_, entry))| match entry {
            TabEntry::Core(tab) => active_script_id.is_none() && *tab == active_tab,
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
    let picker = shell::panel_tabs_interactive_with_badges(
        t("instanceShell.rightPanel.tabs.ariaLabel"),
        &tab_labels,
        Some(&tab_badge_refs),
        chosen_index,
        rtl,
        Some(shell::PanelTabsInteraction {
            state: &s.status_services.customize.tab_strip,
            state_mut: |s: &mut State| &mut s.status_services.customize.tab_strip,
            ids: &tab_id_refs,
            can_reorder: true,
            finger: touch || s.shell.touch(),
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
    let popover = right_panel_customize::popover_view(
        s,
        width,
        floating,
        touch,
        &available_tabs,
        &popover_sections,
    );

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

    crate::scroll_hover::track_other_scroller_hover(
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
                    if s.git.owner.is_some() {
                        let (tree, overlays) = if crate::git::mode(s) == crate::git::Mode::Workspace
                        {
                            crate::files::tree_with_overlays(s, width, touch)
                        } else {
                            (rune::el(), Vec::new())
                        };
                        crate::git::panel(s, width, tree, overlays).remaining()
                    } else {
                        crate::files::tree(s, width, touch).remaining()
                    }
                }
                (None, RightPanelTab::Missions) => workspace::mission_panel(s, touch).remaining(),
                (None, RightPanelTab::Status) => {
                    let status_scroll = s.tool_diff_preferences.right_panel_status_scroll.clone();
                    let ordered = config.ordered_visible_sections(&available_sections);
                    let mut section_els = Vec::with_capacity(ordered.len());
                    for wanted in ordered {
                        let Some(pos) = sections.iter().position(|(id, _)| *id == wanted) else {
                            continue;
                        };
                        section_els.push(sections.swap_remove(pos));
                    }
                    status_panel::status_sections_viewport(
                        &s.status_services.customize.section_drag,
                        |s: &mut State| &mut s.status_services.customize.section_drag,
                        section_els,
                        move |offset, max| status_scroll.set((offset, max)),
                    )
                    .remaining()
                }
            })
            .children(popover),
        crate::scroll_hover::HOVER_RIGHT_PANEL,
    )
}

#[derive(Clone)]
enum TabEntry {
    Core(RightPanelTab),
    Script(String),
}

fn select_tab(s: &mut State, entry: &TabEntry, _tx: &mut Tx) {
    match entry {
        TabEntry::Core(tab) => {
            s.panel_scripts.active = None;
            s.status_services.close_customization();
            workspace::set_right_panel_tab(s, *tab);
        }
        TabEntry::Script(id) => {
            s.status_services.close_customization();
            #[cfg(not(target_arch = "wasm32"))]
            if crate::panel_scripts::focus_if_detached(s, id) {
                return;
            }
            s.panel_scripts.active = Some(id.clone());
        }
    }
}
