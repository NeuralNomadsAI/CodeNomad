use crate::{
    State, screen,
    strings::t,
    workspace::{self, RightPanelTab},
};
use rune::{El, col};
use rune_theme_codenomad::{Space, git_panel, layout::Layout, settings, shell, transcript};

const TOKENS_COLLAPSED_KEY: &str = "status-collapsed:tokens";
const TOKENS_INFO_KEY: &str = "status-info:tokens";
const BACKGROUND_COLLAPSED_KEY: &str = "status-collapsed:background-processes";
const BACKGROUND_INFO_KEY: &str = "status-info:background-processes";

pub(super) fn section_info_tip(
    s: &State,
    button_key: &'static str,
    toggle_key: &'static str,
    label: &str,
    help: &str,
) -> El {
    settings::info_tip(
        label,
        help,
        s.transcript_display.toggled(toggle_key),
        screen::action(&s.input_scope, move |s| {
            crate::chat::actions::Display::toggle(s, toggle_key);
        }),
    )
    .key(button_key)
}

pub(super) fn close_info_tip(s: &mut State, toggle_key: &str) {
    if s.transcript_display.toggled(toggle_key) {
        crate::chat::actions::Display::toggle(s, toggle_key);
    }
}

pub(super) fn status_section(
    section_key: &'static str,
    title: &str,
    expanded: bool,
    info: Option<El>,
    body: Option<El>,
    toggle: impl Fn(&mut State) + 'static,
) -> El {
    let mut section = col()
        .key(section_key)
        .full_width()
        .separate(Space::Xs)
        .child(transcript::io_section_header(
            "trigger".into(),
            title,
            expanded,
            info,
            toggle,
        ));
    if expanded && let Some(body) = body {
        section = section.child(body);
    }
    section
}

fn project_status_attached(s: &State) -> bool {
    s.status_services.attached() || s.status_usage.attached()
}

fn tokens_section(s: &State) -> El {
    let expanded = !s.transcript_display.toggled(TOKENS_COLLAPSED_KEY);
    let title = t("instanceShell.rightPanel.sections.tokens");
    let info = section_info_tip(
        s,
        "status-tokens-info",
        TOKENS_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.tokens.tooltip"),
    );
    let body = expanded.then(|| crate::chat::usage::session(s)).flatten();
    status_section(
        "status-tokens",
        title,
        expanded,
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            crate::chat::actions::Display::toggle(s, TOKENS_COLLAPSED_KEY);
            close_info_tip(s, TOKENS_INFO_KEY);
        }),
    )
}

fn background_processes_section(s: &State) -> El {
    let expanded = !s.transcript_display.toggled(BACKGROUND_COLLAPSED_KEY);
    let title = t("instanceShell.rightPanel.sections.backgroundProcesses");
    let info = section_info_tip(
        s,
        "status-background-processes-info",
        BACKGROUND_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.backgroundProcesses.tooltip"),
    );
    let body = expanded.then(|| {
        git_panel::note(t("instanceShell.backgroundProcesses.empty"), "status")
            .key("status-background-processes-empty")
    });
    status_section(
        "status-background-processes",
        title,
        expanded,
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            crate::chat::actions::Display::toggle(s, BACKGROUND_COLLAPSED_KEY);
            close_info_tip(s, BACKGROUND_INFO_KEY);
        }),
    )
}

pub fn view(s: &State, width: f32, touch: bool, floating: bool) -> El {
    let label = t("instanceShell.rightPanel.tabs.status");
    let names = [
        label,
        t("instanceShell.rightPanel.tabs.files"),
        t("instanceShell.rightPanel.tabs.missions"),
    ];
    let tabs = [
        RightPanelTab::Status,
        RightPanelTab::Files,
        RightPanelTab::Missions,
    ];
    let rows = if workspace::mission_supported(s) {
        3
    } else {
        2
    };
    let chosen = workspace::right_panel_tab(s);
    let picker = shell::panel_tabs(
        t("instanceShell.rightPanel.tabs.ariaLabel"),
        &names[..rows],
        tabs.iter().position(|tab| *tab == chosen).unwrap_or(0),
        {
            let owner = s.input_scope.clone();
            move |s: &mut State, index, tx: &mut rune::Tx| {
                if s.current_scope(&owner)
                    && let Some(tab) = tabs.get(index).copied()
                {
                    workspace::set_right_panel_tab(s, tab);
                    tx.instant();
                }
            }
        },
    )
    .key("right-panel-tabs");
    crate::chat::reading::track_other_scroller_hover(
        col()
            .full_width()
            .full_height()
            .child(shell::right_panel_header(floating, true, touch, picker))
            .child(match chosen {
                RightPanelTab::Files => {
                    crate::git::panel(s, width, crate::files::tree(s, width, touch)).remaining()
                }
                RightPanelTab::Missions => workspace::mission_panel(s).remaining(),
                RightPanelTab::Status => {
                    let status_scroll = s.tool_diff_preferences.right_panel_status_scroll.clone();
                    col()
                        .remaining()
                        .scroll(rune::ScrollSpec {
                            stick_bottom: false,
                        })
                        .on_scroll_offset(move |at| {
                            status_scroll.set((at.offset[1], at.max[1]));
                        })
                        .child({
                            let attached = project_status_attached(s);
                            let show_tokens = attached
                                || s.agent.as_ref().and_then(|agent| agent.usage).is_some();
                            col()
                                .full_width()
                                .pad(Space::Md)
                                .separate(Space::Sm)
                                .children(show_tokens.then(|| tokens_section(s)))
                                .children(super::status_permissions::view_in_panel(s, attached))
                                .children(super::status_usage::section(s))
                                .children(attached.then(|| background_processes_section(s)))
                                .children(super::status_services::view(s))
                        })
                }
            }),
        crate::chat::reading::HOVER_RIGHT_PANEL,
    )
}
