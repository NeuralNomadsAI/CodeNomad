#[path = "../git_panel_controls.rs"]
mod controls;
#[path = "../git_panel_icons.rs"]
pub(crate) mod icons;

mod changes;
mod commit;
mod diff;
mod history;
#[cfg(test)]
mod tests;

pub use crate::primitives::{ScrollBookmark, scroll};
pub use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE, REFRESH_CW};
pub use changes::{
    change_section_button, file_item, file_listbox, file_row, file_row_actions, filter_bar,
    panel_more_button, stage_action_button,
};
pub use commit::{
    DISCARD_CANCEL, DISCARD_CONFIRM, DISCARD_DIALOG, bulk_action_box, commit_box, commit_input,
    discard_confirmation,
};
pub use controls::*;
pub use diff::{
    changes, chrome, diff_body, diff_heading, diff_notice, diff_subtitle, diff_title,
    header_icon_button, header_icon_button_with_help, note,
};
pub use history::{
    branch, count, history_back, history_meta, history_refs, history_row, history_subject,
    history_summary,
};
pub use icons::{
    ARROW_LEFT, COLUMNS, FOLD_VERTICAL, GIT_BRANCH as BRANCH, GIT_COMMIT_HORIZONTAL as COMMIT,
    MINUS, MORE_HORIZONTAL, PLUS, ROWS, UNFOLD_VERTICAL, WRAP_TEXT,
};

use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, ScrollSpec, Tx, col};

pub const PANEL_KEY: &str = "git-panel";
const BODY_KEY: &str = "git-panel-body";

pub(crate) fn selector_width(panel: f32) -> f32 {
    crate::primitives::panel_inner_width(panel)
}

fn body_min_height() -> f32 {
    let row = if crate::layout::touch_controls() {
        crate::list_row::TOUCH_ROW_MIN_HEIGHT
    } else {
        crate::list_row::DESKTOP_ROW_MIN_HEIGHT
    };
    row * 3.0 + crate::interruption::history_minimum(true)
}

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

pub fn dock(panel: El, width: f32) -> El {
    panel.w(width).min_w(width).max_w(width)
}

pub fn with_overlays(panel: El, overlays: Vec<El>) -> El {
    rune_kit::root(panel.hover_scrollbar(), overlays)
}

pub fn reveal_viewport(tx: &mut Tx, viewport_key: &str) {
    tx.scroll_into_view_in(PANEL_KEY, viewport_key);
}

fn reveal_on_focus(el: El, target: &'static str) -> El {
    el.on_focus_within_change_any(move |within, tx| {
        tx.live_only();
        if within && tx.focus_visible() {
            reveal_viewport(tx, target);
            if let Some(path) = tx.focused_path() {
                tx.scroll_into_view(path.to_owned());
            }
        }
    })
}

pub fn body(content: El) -> El {
    reveal_on_focus(
        col()
            .key(BODY_KEY)
            .full_width()
            .remaining()
            .min_h(body_min_height())
            .child(content),
        BODY_KEY,
    )
}

pub fn saved_scroll<S: 'static>(key: &'static str, bookmark: &ScrollBookmark) -> El {
    reveal_on_focus(crate::primitives::saved_scroll::<S>(key, bookmark), key)
}

pub fn conversation_column() -> El {
    col().remaining().shrink()
}

pub(crate) fn clipped(value: impl Into<String>, role: TextRole) -> El {
    crate::primitives::clipped(value, role)
}

pub fn context() -> El {
    crate::primitives::panel_band()
}

pub fn tools() -> El {
    band("gitTools").items_start()
}

fn band(component: &str) -> El {
    let t = tokens(dark());
    let px = t.metric(component, "paddingLeft").px();
    let py = t.metric(component, "paddingTop").px();
    let border = t.metric(component, "borderBottomWidth").px();
    col()
        .full_width()
        .px(px)
        .py(py)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-base"))
        .border_layout()
}

pub fn section(last: bool) -> El {
    let group = col().full_width().items_stretch();
    if last {
        group
    } else {
        let t = tokens(dark());
        let border = t.metric("gitContext", "borderBottomWidth").px();
        group
            .border_sides([0.0, 0.0, border, 0.0], t.color("border-divider"))
            .border_layout()
    }
}
