//! Shared Files right-panel viewport primitives used by Workspace and Git modes.
use crate::{
    layout::{self, Layout, dark},
    list_row::{DESKTOP_ROW_MIN_HEIGHT, TOUCH_ROW_MIN_HEIGHT},
    primitives::{ScrollBookmark, scroll},
    tokens,
};
use rune::{El, ScrollSpec, Tx, col};

pub const PANEL_KEY: &str = "git-panel";

const LIST_KEYS: [&str; 5] = [
    "workspace-tree-scroll",
    "workspace-content-search-scroll",
    "git-changes-body",
    "git-history-list",
    "git-history-detail",
];
const INIT_KEY: &str = "git-init-empty";

fn vertical_span(rect: [f32; 4]) -> (f32, f32) {
    (rect[1], rect[3])
}

fn top_edge(rect: [f32; 4]) -> f32 {
    rect[1]
}

fn bottom_edge(rect: [f32; 4]) -> f32 {
    rect[1] + rect[3]
}

fn min_list_height() -> f32 {
    let row = if layout::touch_controls() {
        TOUCH_ROW_MIN_HEIGHT
    } else {
        DESKTOP_ROW_MIN_HEIGHT
    };
    row * 2.0
}

fn visible_vertical_band(panel_y: f32, panel_h: f32) -> (f32, f32) {
    let panel_bottom = panel_y + panel_h;
    let [_, vis_y, _, vis_h] = crate::theme_context::visible_viewport();
    if vis_y.is_finite() && vis_h.is_finite() && vis_h > 0.0 {
        let vis_top = vis_y.max(0.0);
        let vis_bottom = vis_top + vis_h;
        (panel_y.max(vis_top), panel_bottom.min(vis_bottom))
    } else {
        (panel_y, panel_bottom)
    }
}

/// Whether the outer Files panel scrolls as a single vertical viewport because the visible
/// space below its chrome cannot fit two panel rows (or an uninitialized panel's content).
pub fn scrolls_panel() -> bool {
    let Some((panel_y, panel_h)) = rune::memo::layout_with(PANEL_KEY, vertical_span) else {
        return false;
    };
    if !panel_y.is_finite() || !panel_h.is_finite() || panel_h <= 0.0 {
        return false;
    }
    let (vis_top, vis_bottom) = visible_vertical_band(panel_y, panel_h);
    if let Some(list_top) = LIST_KEYS
        .iter()
        .find_map(|key| rune::memo::layout_with(key, top_edge))
        && list_top.is_finite()
    {
        let available = (vis_bottom - list_top.max(vis_top)).max(0.0);
        return available < min_list_height();
    }
    if let Some(init_bottom) = rune::memo::layout_with(INIT_KEY, bottom_edge) {
        return init_bottom.is_finite() && init_bottom > vis_bottom + 0.5;
    }
    false
}

pub fn panel(scroll_panel: bool) -> El {
    let base = col()
        .full_width()
        .full_height()
        .min_h(0.0)
        .fill(tokens(dark()).color("surface-secondary"));
    if scroll_panel {
        base.scroll(ScrollSpec {
            stick_bottom: false,
        })
    } else {
        base
    }
}

pub fn with_overlays(panel: El, overlays: Vec<El>, scroll_panel: bool) -> El {
    let surface = if scroll_panel {
        panel.hover_scrollbar()
    } else {
        layout::plain_scroll_area(panel)
    };
    rune_kit::root(surface, overlays)
}

/// Column inside the Files panel that takes remaining height when inner lists scroll and
/// expands to natural content height when the outer Files panel scrolls as one viewport.
pub fn body_column(scroll_panel: bool) -> El {
    if scroll_panel {
        col().full_width()
    } else {
        col().full_width().remaining()
    }
}

/// Wraps a Workspace checkout surface: flows directly inside the outer Files panel when hosted,
/// or retains its own overlay root when rendered without an enclosing `git-panel`.
pub fn checkout_container(
    surface: El,
    local_overlays: Vec<El>,
    hosted: bool,
    scroll_panel: bool,
) -> El {
    if hosted {
        body_column(scroll_panel).child(surface)
    } else {
        crate::workspace_tree::with_actions(surface, local_overlays)
    }
}

/// Inner mode viewport: scrolls independently at normal heights and becomes an auto-height
/// column (keeping the same `*-scroll-area` tree path) when the outer panel scrolls.
pub fn saved_scroll<S: 'static>(
    key: &'static str,
    bookmark: &ScrollBookmark,
    scroll_panel: bool,
) -> El {
    if scroll_panel {
        col().full_width().key(key)
    } else {
        bookmark.apply::<S>(scroll(), key)
    }
}

pub fn viewport(el: El, scroll_panel: bool) -> El {
    if scroll_panel {
        layout::plain_scroll_area(el)
    } else {
        el.hover_scrollbar()
    }
}

pub fn reveal_item(tx: &mut Tx, key: impl Into<String>) {
    tx.scroll_into_view(key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_panel;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    #[test]
    fn single_scroller_keeps_rows_and_bar_reachable_under_touch_and_keyboard() {
        struct Test {
            bookmark: ScrollBookmark,
            first_clicks: usize,
            last_clicks: usize,
            bar_clicks: usize,
        }
        let state = Test {
            bookmark: ScrollBookmark::default(),
            first_clicks: 0,
            last_clicks: 0,
            bar_clicks: 0,
        };
        let mut rt = Runtime::new(
            state,
            |s, cx| {
                layout::render(cx, |_| {
                    let scroll_panel = scrolls_panel();
                    let top = git_panel::context().key("git-context").child(
                        layout::action_row()
                            .child(git_panel::branch("repo".into()).key("git-branch"))
                            .child(
                                git_panel::header_icon_button(
                                    &git_panel::REFRESH_CW,
                                    "Refresh",
                                    false,
                                    None,
                                    |s: &mut Test, _| s.bar_clicks += 1,
                                )
                                .key("git-refresh"),
                            ),
                    );
                    let mode_bar = git_panel::tools().key("git-tools").child(
                        git_panel::fit_modes(
                            &["Workspace", "Changes", "Commits"],
                            "Files",
                            Some(1),
                            340.0,
                            |_: &mut Test, _, _| {},
                        )
                        .key("git-mode"),
                    );
                    let list = viewport(
                        saved_scroll::<Test>("git-changes-body", &s.bookmark, scroll_panel)
                            .children((0..20).map(|n| {
                                layout::button(&format!("row {n}"), false, move |s: &mut Test| {
                                    if n == 0 {
                                        s.first_clicks += 1;
                                    } else if n == 19 {
                                        s.last_clicks += 1;
                                    }
                                })
                                .key(format!("row-{n}"))
                            })),
                        scroll_panel,
                    );
                    let root = panel(scroll_panel)
                        .key(PANEL_KEY)
                        .child(top)
                        .child(mode_bar)
                        .child(list);
                    git_panel::dock(with_overlays(root, Vec::new(), scroll_panel), 340.0)
                })
            },
            (340.0, 400.0),
            Env::new(true, 1.0),
        );
        rt.set_touch_controls(true);
        rt.set_keyboard_inset(240.0);
        rt.frame(0.0);

        let tab = |rt: &mut Runtime<Test>, shift: bool| {
            let ev = KeyEvent {
                key: Key::Tab,
                mods: Mods {
                    shift,
                    ..Mods::default()
                },
            };
            rt.key(ev.clone());
            rt.key_up(ev);
            rt.frame(0.0);
        };

        // Tabbing from the top bar into the list reaches the first row without clipping it.
        rt.update(|_, tx| tx.focus("git-mode-segment1", true));
        rt.frame(0.0);
        tab(&mut rt, false);
        assert_eq!(rt.presented_focus_key(), Some("row-0"));
        rt.click("row-0");
        assert_eq!(rt.state.first_clicks, 1);

        // Internal Tab across the list reveals the last row via the single outer scroller.
        for _ in 0..19 {
            tab(&mut rt, false);
        }
        assert_eq!(rt.presented_focus_key(), Some("row-19"));
        rt.click("row-19");
        assert_eq!(rt.state.last_clicks, 1);

        // Shift+Tab back to the top bar reveals and activates the bar control again.
        for _ in 0..21 {
            tab(&mut rt, true);
        }
        assert_eq!(rt.presented_focus_key(), Some("git-refresh"));
        rt.click("git-refresh");
        assert_eq!(rt.state.bar_clicks, 1);
    }
}
