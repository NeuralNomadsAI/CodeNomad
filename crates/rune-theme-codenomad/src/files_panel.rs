//! Shared Files right-panel viewport primitives used by Workspace and Git modes.
use crate::{
    layout::{self, Layout, dark},
    list_row::{DESKTOP_ROW_MIN_HEIGHT, TOUCH_ROW_MIN_HEIGHT},
    primitives::{ScrollBookmark, scroll},
    tokens,
};
use rune::{El, Key, ScrollSpec, Tx, col};

pub const PANEL_KEY: &str = "git-panel";

fn panel_height(rect: [f32; 4]) -> f32 {
    rect[3]
}

/// Minimum height reserved for the active Files list viewport (at most two rows, bounded by the
/// panel's own height so revealing the list inside `git-panel` never clips its top or bottom).
fn list_min_height() -> f32 {
    let row = if layout::touch_controls() {
        TOUCH_ROW_MIN_HEIGHT
    } else {
        DESKTOP_ROW_MIN_HEIGHT
    };
    let base = row * 2.0;
    match rune::memo::layout_with(PANEL_KEY, panel_height) {
        Some(height) if height.is_finite() && height > 0.0 => base.min(height),
        _ => base,
    }
}

/// Permanent native vertical scroller for the Files panel, active only when its chrome plus the
/// bounded list floor overflows the available height.
pub fn panel() -> El {
    col()
        .full_width()
        .full_height()
        .min_h(0.0)
        .fill(tokens(dark()).color("surface-secondary"))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

pub fn with_overlays(panel: El, overlays: Vec<El>) -> El {
    rune_kit::root(panel.hover_scrollbar(), overlays)
}

/// Flex column inside `git-panel` that grows to fill remaining height at normal sizes while
/// preserving its children's natural minimum height (`bars + list_min_height`) when tight.
pub fn pane_column() -> El {
    col().full_width().grow(1.0)
}

/// Wraps a Workspace checkout surface: flows directly inside `git-panel` when hosted, or retains
/// its own overlay root when rendered without an enclosing `git-panel`.
pub fn checkout_container(surface: El, local_overlays: Vec<El>, hosted: bool) -> El {
    if hosted {
        pane_column().child(surface)
    } else {
        crate::workspace_tree::with_actions(surface, local_overlays)
    }
}

fn reveal_viewport(tx: &mut Tx, key: &'static str) {
    tx.scroll_into_view_in(PANEL_KEY, key);
}

/// Permanent inner mode viewport with its own `ScrollBookmark`, bounded minimum height and
/// automatic outer-panel reveal on focus entry and internal keyboard navigation.
pub fn saved_scroll<S: 'static>(key: &'static str, bookmark: &ScrollBookmark) -> El {
    bookmark
        .apply::<S>(scroll(), key)
        .min_h(list_min_height())
        .on_focus_within_change_any(move |within, tx| {
            if within {
                reveal_viewport(tx, key);
                if let Some(path) = tx.focused_path() {
                    tx.scroll_into_view_in(key, path);
                }
            }
        })
        .on_key_preview(move |_: &mut S, ev, tx| {
            if !ev.mods.ctrl
                && !ev.mods.alt
                && !ev.mods.meta
                && matches!(
                    ev.key,
                    Key::Tab
                        | Key::Up
                        | Key::Down
                        | Key::Left
                        | Key::Right
                        | Key::Home
                        | Key::End
                        | Key::PageUp
                        | Key::PageDown
                )
            {
                reveal_viewport(tx, key);
            }
            false
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_panel;
    use rune::{Env, KeyEvent, Mods, Runtime};

    #[test]
    fn nested_scrollers_keep_rows_and_bar_reachable_under_touch_and_soft_keyboard() {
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
                layout::render(cx, |cx| {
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
                    let list = saved_scroll::<Test>("git-changes-body", &s.bookmark)
                        .children((0..20).map(|n| {
                            layout::button(&format!("row {n}"), false, move |s: &mut Test| {
                                if n == 0 {
                                    s.first_clicks += 1;
                                } else if n == 19 {
                                    s.last_clicks += 1;
                                }
                            })
                            .key(format!("row-{n}"))
                        }))
                        .hover_scrollbar();
                    let root = panel()
                        .key(PANEL_KEY)
                        .child(top)
                        .child(mode_bar)
                        .child(list);
                    layout::web_root(
                        git_panel::dock(with_overlays(root, Vec::new()), 340.0),
                        None,
                        cx.keyboard_inset(),
                    )
                })
            },
            (340.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.set_touch_controls(true);
        rt.set_keyboard_inset(240.0);
        rt.frame(0.0);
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

        // Tabbing from the top bar into the list reaches the first row inside the shrunk viewport.
        rt.update(|_, tx| tx.focus("git-mode-segment1", true));
        rt.frame(0.0);
        tab(&mut rt, false);
        assert_eq!(rt.presented_focus_key(), Some("row-0"));
        rt.click("row-0");
        assert_eq!(rt.state.first_clicks, 1);

        // Internal Tab across the list reveals and activates the last row inside the shrunk area.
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
