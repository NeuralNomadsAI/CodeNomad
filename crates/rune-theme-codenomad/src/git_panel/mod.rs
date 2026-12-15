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

pub use crate::primitives::{ScrollBookmark, saved_scroll, scroll};
pub use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE, REFRESH_CW};
pub use changes::{
    change_section_button, file_item, file_row, file_row_actions, filter_bar, panel_more_button,
    stage_action_button,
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
use rune::{El, col};

#[rustfmt::skip]
pub static UNDO_2: rune::Icon = rune::Icon {
    name: "lucide-undo-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"/></g>"#,
};

pub fn selector_width(panel: f32) -> f32 {
    panel - 2.0 * tokens(dark()).space(Space::Md).px()
}

pub fn panel() -> El {
    col()
        .full_height()
        .fill(tokens(dark()).color("surface-secondary"))
}

pub fn dock(panel: El, width: f32) -> El {
    panel.w(width).min_w(width).max_w(width)
}

pub fn with_overlays(panel: El, overlays: Vec<El>) -> El {
    rune_kit::root(panel, overlays)
}

pub fn conversation_column() -> El {
    col().remaining().shrink()
}

pub fn clipped(value: impl Into<String>, role: TextRole) -> El {
    crate::primitives::clipped(value, role)
}

pub fn clipped_path(path: impl Into<String>) -> El {
    crate::primitives::clipped_path(path)
}

pub fn header() -> El {
    col().full_width().pad(Space::Md).separate(Space::Sm)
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

pub fn bordered_control(el: El) -> El {
    let t = tokens(dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    el.border(border, t.color("border-base")).border_layout()
}
