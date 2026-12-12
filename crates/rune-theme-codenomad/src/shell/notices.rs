mod history;
pub mod sidebar;
pub mod worktrees;
pub use history::{
    DateGroup, Filter, HistoryAction, HistoryChrome, HistoryItem, Variant, actions_toolbar,
    empty_state, filter_bar, group_section, history, history_item, is_mobile_viewport,
};

use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, TextStyle, Tx, col, row, text};

pub const ANCHOR: &str = "notification-history-toggle";

pub fn bell<S: 'static>(
    label: &'static str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bell_button(label, unread, open, touch, skip_tab, false, invoke)
}

pub fn compact_bell<S: 'static>(
    label: &'static str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bell_button(label, unread, open, touch, skip_tab, true, invoke)
}

fn bell_button<S: 'static>(
    label: &'static str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    compact: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let name = unread
        .as_ref()
        .map_or_else(|| label.into(), |(_, count)| format!("{label} · {count}"));
    let button = if compact {
        crate::tabs::bar_action_button_compact(
            &super::icons::BELL,
            &name,
            label,
            touch,
            open,
            invoke,
        )
    } else {
        crate::tabs::bar_action_button(&super::icons::BELL, &name, label, touch, open, invoke)
    }
    .tab_index(if skip_tab { -1 } else { 0 })
    .key(ANCHOR);
    // Rune resolves `.pin(left, top, right, bottom)` logically inside RTL subtrees, so pinning
    // `right = 2` matches CSS `inset-inline-end: 2px` in both LTR and RTL.
    row()
        .center_y()
        .child(button)
        .children(unread.map(|(count, _)| {
            text(count)
                .key("notification-bell-badge")
                .font(TextStyle::new(9.0, 700.0).lh(9.0))
                .color(t.color("accent-primary"))
                .pin(None, Some(2.0), Some(2.0), None)
                .inert()
                .a11y_hidden()
        }))
}

pub fn title(title: &str) -> El {
    text(title)
        .text_role(TextRole::Button)
        .wrap_anywhere()
        .max_lines(2)
}

pub fn record(
    title: El,
    body: &str,
    toolbar: El,
    bubble_height: Option<f32>,
    skip_tab: bool,
) -> El {
    col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(tokens(layout::dark()).color("surface-overlay"))
        .child(title)
        .child(if let Some(height) = bubble_height {
            col()
                .key("notification-text")
                .focusable(true)
                .tab_index(if skip_tab { -1 } else { 0 })
                .max_h((height * 0.15).max(32.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(text(body).wrap_anywhere().role("status"))
                .hover_scrollbar()
        } else {
            text(body).wrap_anywhere()
        })
        .child(toolbar)
}

pub fn bubbles(cards: impl IntoIterator<Item = El>, viewport: f32) -> El {
    super::floating_notice(
        col()
            .w(viewport.min(320.0))
            .separate(Space::Sm)
            .children(cards),
    )
}
