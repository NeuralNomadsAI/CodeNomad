use crate::{
    State, screen,
    strings::t,
    workspace::{self, RightPanelTab},
};
use rune::{El, col};
use rune_theme_codenomad::{Space, layout::Layout, settings, shell, transcript};

const TOKENS_INFO_KEY: &str = "tokens";

pub(super) fn section_info_tip(
    s: &State,
    button_key: &'static str,
    info_id: &'static str,
    label: &str,
    help: &str,
) -> El {
    settings::info_tip(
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

fn status_supports(s: &State, capability: &str) -> bool {
    s.status_services.supports(capability)
        || s.status_usage.supports(capability)
        || s.screen
            .launcher()
            .and_then(|launcher| launcher.connection.as_ref())
            .is_some_and(|backend| backend.client.supports(capability))
}

fn tokens_section(s: &State) -> El {
    let expanded = s.status_services.tokens_expanded;
    let title = t("instanceShell.rightPanel.sections.tokens");
    let heading = if expanded {
        title.to_owned()
    } else if let Some(summary) = crate::chat::usage::session_summary(s) {
        format!("{title} · {summary}")
    } else {
        title.to_owned()
    };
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
        &heading,
        expanded,
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            s.status_services.tokens_expanded = !s.status_services.tokens_expanded;
            close_info_tip(s, TOKENS_INFO_KEY);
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
                            let show_tokens =
                                attached || (!s.screen.is_launcher() && s.agent.is_some());
                            let show_empty_permissions = attached
                                && s.screen.is_launcher()
                                && status_supports(s, "conversation-permissions");
                            col()
                                .full_width()
                                .pad(Space::Md)
                                .separate(Space::Sm)
                                .children(show_tokens.then(|| tokens_section(s)))
                                .children(super::status_permissions::view_in_panel(
                                    s,
                                    show_empty_permissions,
                                ))
                                .children(super::status_usage::section(s))
                                .children(super::status_services::view(s))
                        })
                }
            }),
        crate::chat::reading::HOVER_RIGHT_PANEL,
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::files::test_http::Http;
    use crate::platform;
    use rune::{Env, Runtime};
    use rune_theme_codenomad::layout;

    #[test]
    fn status_tab_omits_background_shells_stub_and_collapses_tokens_with_summary() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            s.show_chat();
            s.status_services.attach(Some(&http.backend));
            s.status_usage.bind(&http.backend);
            s.agent = Some(crate::agent::Ui::new(crate::agent::start(
                http.backend.clone(),
                s.wake.clone(),
            )));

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
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-session-usage"))
            );
            assert!(
                !elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-background-processes")),
                "Status tab must not render a fake background-shells load error without a reader"
            );

            rt.update(|s, tx| {
                s.status_services.tokens_expanded = false;
                tx.instant();
            });
            rt.frame(1.0);
            let folded_a11y = rt.accessibility_json().to_string();
            assert!(
                !folded_a11y.contains("status-session-usage"),
                "collapsed Tokens section must hide session usage body: {folded_a11y}"
            );
            assert!(
                folded_a11y.contains("Tokens · "),
                "collapsed Tokens header should show the inline summary: {folded_a11y}"
            );
        });
    }
}
