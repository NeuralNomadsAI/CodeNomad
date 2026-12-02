use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use std::{cell::Cell, rc::Rc};
#[path = "git_panel_controls.rs"]
mod controls;
pub use controls::*;

pub use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE, REFRESH_CW};
#[path = "git_panel_icons.rs"]
mod icons;
pub use icons::{
    ARROW_LEFT, COLUMNS, FOLD_VERTICAL, GIT_BRANCH as BRANCH, GIT_COMMIT_HORIZONTAL as COMMIT,
    MINUS, MORE_HORIZONTAL, PLUS, ROWS, UNFOLD_VERTICAL, WRAP_TEXT,
};

#[rustfmt::skip]
pub static UNDO_2: rune::Icon = rune::Icon {
    name: "lucide-undo-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"/></g>"#,
};

pub const DISCARD_DIALOG: &str = "git-discard-dialog";
pub const DISCARD_CANCEL: &str = "git-discard-cancel";
pub const DISCARD_CONFIRM: &str = "git-discard-confirm";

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
    text(value).text_role(role).truncate()
}

pub fn header() -> El {
    col().full_width().pad(Space::Md).separate(Space::Sm)
}

pub fn context() -> El {
    band("gitContext")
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

pub fn scroll() -> El {
    col().full_width().remaining().scroll(ScrollSpec {
        stick_bottom: false,
    })
}

#[derive(Default)]
pub struct ScrollBookmark(Rc<Cell<(f32, bool)>>);

impl ScrollBookmark {
    pub fn retain_for_remount(&self) {
        self.0.set((self.0.get().0, true));
    }

    pub fn apply<S: 'static>(&self, viewport: El, key: &'static str) -> El {
        let save = self.0.clone();
        let restore = self.0.clone();
        viewport
            .key(key)
            .on_scroll_offset(move |position| {
                if !save.get().1 {
                    save.set((position.offset[1], false));
                }
            })
            .on_layout_tx(move |_: &mut S, _, tx| {
                let (offset, queued) = restore.get();
                if queued {
                    restore.set((offset, false));
                    tx.scroll_to_instant(key, 0.0, offset);
                }
            })
    }
}

pub fn saved_scroll<S: 'static>(key: &'static str, bookmark: &ScrollBookmark) -> El {
    bookmark.apply::<S>(scroll(), key)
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

pub fn file_row(selected: bool) -> El {
    let t = tokens(dark());
    let body = row()
        .full_width()
        .items_center()
        .hover_group()
        .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT);
    if selected {
        body.fill(t.color("selection-neutral-bg"))
    } else {
        body.hover(t.color("surface-hover-overlay"))
    }
}

pub fn bordered_control(el: El) -> El {
    let t = tokens(dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    el.border(border, t.color("border-base")).border_layout()
}

pub fn file_row_actions(reveal: bool) -> El {
    let t = tokens(dark());
    row()
        .items_center()
        .pr(t.space(Space::Xs).px())
        .gap(t.metric("fileRowActions", "gap").px())
        .motion(rune::Spring::NONE)
        .group_opacity(if reveal { 1.0 } else { 0.0 }, 1.0)
}

pub fn change_section_button<S: 'static>(
    name: &str,
    count: usize,
    open: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title = |property| t.metric("gitSectionTitle", property).px();
    let chip = |property| t.metric("gitSectionCount", property).px();
    let title_font =
        rune::TextStyle::new(title("fontSize"), title("fontWeight")).lh(title("lineHeight"));
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = format!("{name} · {count}");
    let ink = t.color("text-secondary");
    let counter = text(count.to_string())
        .font(
            rune::TextStyle::new(chip("fontSize"), t.number("font-weight-regular").px())
                .lh(chip("lineHeight")),
        )
        .color(t.color("text-muted"))
        .fill(t.color("surface-inset"))
        .radius(t.number("chip-radius").px())
        .opacity(chip("opacity"))
        .px(chip("paddingLeft"))
        .py(chip("paddingTop"))
        .border(chip("borderTopWidth"), t.color("border-base"))
        .border_layout()
        .a11y_hidden();
    let press = Rc::new(press);
    let key_press = press.clone();
    row()
        .full_width()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .items_center()
        .gap(t.metric("gitSection", "columnGap").px())
        .hover(t.color("surface-hover"))
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .role("button")
        .label(label)
        .expanded(open)
        .focusable(true)
        .child(crate::disclosure::chevron(open, t.length(crate::Length::Icon).px()).color(ink))
        .child(
            text(name.to_uppercase())
                .key("git-section-title")
                .font(title_font)
                .color(ink)
                .truncate()
                .remaining()
                .a11y_hidden(),
        )
        .child(counter)
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(move |s: &mut S, key, tx| {
            if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                key_press(s, tx);
            }
            true
        })
}

pub fn commit_box() -> El {
    let t = tokens(dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-base"))
        .border_layout()
}

pub fn panel_more_button<S: 'static>(
    label: impl Into<String>,
    help: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = label.into();
    let mut button = row()
        .full_width()
        .justify_center()
        .items_center()
        .pad(Space::Sm)
        .role("button")
        .label(label.clone())
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .truncate()
                .content_direction()
                .a11y_hidden(),
        );
    if let Some(help) = help {
        button = button.help(help);
    }
    if disabled {
        button.opacity(0.5)
    } else {
        let press = Rc::new(press);
        let key_press = press.clone();
        button
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                if !activate || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    key_press(s, tx);
                }
                true
            })
    }
}

pub fn stage_action_button<S: 'static>(
    action: impl Into<String>,
    path: Option<&str>,
    help: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let action = action.into();
    let accessible = match path {
        Some(path) => format!("{action} · {path}"),
        None => action.clone(),
    };
    let ink = t.color("text-secondary");
    let mut verb = text(action)
        .key("git-stage-action-verb")
        .text_role(TextRole::Small)
        .color(ink)
        .truncate()
        .content_direction()
        .a11y_hidden();
    if path.is_none() {
        verb = verb.shrink().min_w(0.0);
    }
    let mut content = row()
        .items_center()
        .justify_center()
        .w_full()
        .shrink()
        .min_w(0.0)
        .child(verb);
    if let Some(path) = path {
        content = content
            .child(
                text(" · ")
                    .text_role(TextRole::Small)
                    .color(ink)
                    .a11y_hidden(),
            )
            .child(
                text(path)
                    .key("git-stage-action-path")
                    .text_role(TextRole::Small)
                    .color(ink)
                    .truncate()
                    .shrink()
                    .min_w(0.0)
                    .literal_direction()
                    .a11y_hidden(),
            );
    }
    let mut button = row()
        .full_width()
        .justify_center()
        .items_center()
        .pad(Space::Sm)
        .fill(rune::Color::TRANSPARENT)
        .role("button")
        .label(accessible)
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(content);
    if let Some(help) = help {
        button = button.help(help);
    }
    if disabled {
        button.opacity(0.5)
    } else {
        let press = Rc::new(press);
        let key_press = press.clone();
        button
            .cursor(rune::Cursor::Pointer)
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                if !activate || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    key_press(s, tx);
                }
                true
            })
    }
}

#[allow(clippy::too_many_arguments)]
pub fn file_item<S: 'static>(
    path: String,
    kind: String,
    colored_status: bool,
    counts: Option<(u64, u64)>,
    help: String,
    disabled: bool,
    selected: bool,
    multi_select: bool,
    click: impl Fn(&mut S, rune::Mods, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let small = t.text(TextRole::Small);
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = counts.map_or_else(
        || format!("{kind} {path}"),
        |(a, d)| format!("{kind} {path} +{a} −{d}"),
    );
    let status_ink = if colored_status {
        match kind.as_str() {
            "A" => t.color("status-success"),
            "D" => t.color("status-error"),
            _ => t.color("text-muted"),
        }
    } else {
        t.color("text-muted")
    };
    let mut item = row()
        .remaining()
        .shrink()
        .min_w(0.0)
        .min_h(t.length(crate::Length::TouchCompact).px())
        .items_center()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .role("button")
        .label(label)
        .help(help)
        .focusable(!disabled)
        .disabled(disabled)
        .checked(selected)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(
            text(kind)
                .w(t.length(crate::Length::Icon).px())
                .font(small.mono())
                .color(status_ink)
                .a11y_hidden(),
        )
        .child(
            text(path)
                .font(small)
                .color(t.color("text-primary"))
                .truncate()
                .remaining()
                .shrink()
                .min_w(0.0)
                .literal_direction()
                .a11y_hidden(),
        )
        .child(counts.map_or_else(rune::el, |(plus, minus)| {
            changes(plus, minus)
                .opacity(t.metric("gitCount", "opacity").px())
                .a11y_hidden()
        }));
    if disabled {
        item.opacity(0.5)
    } else {
        let click = Rc::new(click);
        let key_click = click.clone();
        item = item
            .on_press_tx(move |s, tx| click(s, tx.mods(), tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                let allowed_mods = if multi_select {
                    !key.mods.alt
                } else {
                    key.mods == rune::Mods::default()
                };
                if !activate || !allowed_mods {
                    return false;
                }
                if !tx.key_repeat() {
                    key_click(s, key.mods, tx);
                }
                true
            });
        item
    }
}

pub fn filter_bar(input: El) -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .child(input)
}

pub fn filter_input<S: 'static>(
    value: &rune::edit::TextEdit,
    label: &str,
    edit: impl for<'a> Fn(&'a mut S) -> &'a mut rune::edit::TextEdit + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let small = t.text(TextRole::Small);
    let height = small.line_px() + 2.0 * t.space(Space::Xs).px();
    bordered_control(
        crate::layout::hinted_field(value, label)
            .label(label)
            .text_style(small)
            .height(height)
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(edit)
            .build(&crate::field_kit(dark)),
    )
    .key("git-filter")
}

pub fn commit_input<S: 'static>(
    draft: &rune::edit::TextEdit,
    label: &str,
    edit: impl for<'a> Fn(&'a mut S) -> &'a mut rune::edit::TextEdit + 'static,
    submit_label: &str,
    submit_disabled: bool,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let mut btn_kit = crate::kit(dark).clone();
    btn_kit.c.bg_button_neutral = t.color("surface-canvas");
    btn_kit.c.hover = t.color("surface-hover");
    btn_kit.c.pressed = t.color("surface-hover");
    let submit_btn = bordered_control(
        rune_kit::Button::new(submit_label)
            .variant(rune_kit::ButtonVariant::Neutral)
            .control_size(rune_kit::ControlSize::Small)
            .disabled(submit_disabled)
            .on_press_tx(submit)
            .build(&btn_kit),
    )
    .key("git-commit");
    let mut area_kit = crate::field_kit(dark).clone();
    area_kit.metrics.text_area = Some(rune_kit::TextAreaMetrics {
        style: t.text(TextRole::Label),
        padding: t.space(Space::Xs).px(),
    });
    bordered_control(
        crate::layout::textarea(draft)
            .label(label)
            .placeholder(label)
            .auto_grow(1, 6)
            .on_edit(edit)
            .trailing(submit_btn)
            .build(&area_kit),
    )
    .key("git-commit-message")
}

pub fn header_icon_button<S: 'static>(
    glyph: &'static Glyph,
    name: impl Into<String>,
    disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let side = t.length(crate::Length::IconButton).px();
    let border = t.metric("gitContext", "borderBottomWidth").px();
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let is_active = active == Some(true) && !disabled;
    let (fill, hover) = if is_active {
        t.icon_toggle_active_fills()
    } else {
        (t.color("surface-canvas"), t.color("surface-hover"))
    };
    let name = name.into();
    let mut button = row()
        .size(side, side)
        .center()
        .role("button")
        .label(name.clone())
        .help(name)
        .focusable(!disabled)
        .disabled(disabled)
        .fill(fill)
        .border(border, t.color("border-base"))
        .border_layout()
        .focus_ring(
            focus_width,
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .child(
            icon(glyph, t.length(crate::Length::Icon).px())
                .color(t.color(if is_active {
                    "text-primary"
                } else {
                    "icon-button-color"
                }))
                .a11y_hidden(),
        );
    if let Some(on) = active {
        button = button.checked(on);
    }
    if disabled {
        button.opacity(0.55)
    } else {
        let press = Rc::new(press);
        let key_press = press.clone();
        button
            .hover(hover)
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(move |s: &mut S, key, tx| {
                if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    key_press(s, tx);
                }
                true
            })
    }
}

pub fn diff_close_button<S: 'static>(
    name: impl Into<String>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(&crate::window_control::CLOSE, name, false, None, press)
}

pub fn diff_title(path: impl Into<String>) -> El {
    let t = tokens(dark());
    let font = rune::TextStyle::new(
        t.metric("readerTitle", "fontSize").px(),
        t.metric("readerTitle", "fontWeight").px(),
    )
    .lh(t.metric("readerTitle", "lineHeight").px());
    text(path)
        .font(font)
        .color(t.color("text-primary"))
        .truncate()
        .literal_direction()
}

pub fn diff_subtitle(label: impl Into<String>) -> El {
    let t = tokens(dark());
    let font = rune::TextStyle::new(
        t.metric("readerDirectory", "fontSize").px(),
        t.metric("readerDirectory", "fontWeight").px(),
    )
    .lh(t.metric("readerDirectory", "lineHeight").px());
    text(label)
        .font(font)
        .color(t.color("text-muted"))
        .truncate()
        .content_direction()
}

pub fn diff_body<S: 'static>(
    state: &S,
    key: String,
    get: impl Fn(&S) -> &crate::git_diff::DiffState + 'static,
    get_mut: impl Fn(&mut S) -> &mut crate::git_diff::DiffState + 'static,
    comment: Option<crate::git_diff::LineAction<S>>,
) -> El {
    // rune-kit DiffView always emits a 44 pt Row::File header and sticky overlay; clear its
    // inner content and clip it above the viewport until rune-kit exposes a headerless option.
    const KIT_FILE_HEADER_H: f32 = 44.0;
    let kit = crate::kit(dark());
    let locale = crate::catalogue::render_locale(|| "en");
    let code_font = rune::TextStyle {
        size: 12.0,
        line_height: 18.0,
        ..kit.ty.mono
    };
    let view = rune_kit::diff::DiffView::new(get, get_mut)
        .key(key)
        .code_font(code_font)
        .file_header(|_, _, _| rune::el())
        .labels(crate::git_diff::diff_labels(locale));
    let view = match comment {
        Some(comment) => view.on_comment(move |s, lines, tx| comment(s, lines, tx)),
        None => view,
    };
    col()
        .full_width()
        .remaining()
        .clip_rounded(0.0)
        .child(view.build(state, &kit).pin(
            Some(0.0),
            Some(-KIT_FILE_HEADER_H),
            Some(0.0),
            Some(0.0),
        ))
}

pub fn history_row<S: 'static>(
    name: String,
    content: El,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    history_action(name, &COMMIT, 2.0, content, disabled, press)
}

pub fn history_back<S: 'static>(
    name: &str,
    press: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    history_action(
        name.into(),
        &ARROW_LEFT,
        0.0,
        text(name).text_role(TextRole::Small),
        false,
        press,
    )
}

fn history_action<S: 'static>(
    name: String,
    glyph: &'static rune::Icon,
    icon_top: f32,
    content: El,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    let t = tokens(dark());
    let metric = |name| t.metric("gitHistoryRow", name).px();
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let body = row()
        .full_width()
        .px(metric("paddingLeft"))
        .py(metric("paddingTop"))
        .gap(metric("columnGap"))
        .border_sides(
            [0.0, 0.0, metric("borderBottomWidth"), 0.0],
            t.color("border-base"),
        )
        .border_layout()
        .hover(t.color("surface-hover"))
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .role("button")
        .label(name)
        .focusable(!disabled)
        .disabled(disabled)
        .child(
            col()
                .pt(icon_top)
                .child(icon(glyph, t.length(crate::Length::Icon).px()).color(t.color("text-muted")))
                .a11y_hidden(),
        )
        .child(content.remaining().shrink().min_w(0.0).a11y_hidden());
    if disabled {
        body
    } else {
        let enter = press.clone();
        body.on_press_tx(press)
            .on_key(move |state: &mut S, key, tx| {
                if key.key != rune::Key::Enter {
                    return false;
                }
                enter(state, tx);
                true
            })
    }
}

pub fn history_subject(subject: String) -> El {
    let t = tokens(dark());
    // Solid `.git-panel` sets `--font-size-sm` (12 px); `.git-history-row strong` inherits 12 px
    // with `--font-weight-medium` (500) and `--line-height-normal` (18 px).
    let size = t.number("font-size-sm").px();
    let font = rune::TextStyle::new(size, t.number("font-weight-medium").px())
        .lh(size * t.number("line-height-normal").px());
    text(subject)
        .font(font)
        .color(t.color("text-primary"))
        .wrap_anywhere()
        .content_direction()
}

pub fn history_summary(id: &str, message: &str, count: String) -> El {
    let t = tokens(dark());
    let small = t.text(TextRole::Small);
    let body_size = t.number("font-size-sm").px();
    let body = rune::TextStyle::new(body_size, t.number("font-weight-regular").px())
        .lh(body_size * t.number("line-height-normal").px());
    let muted = t.color("text-muted");
    band("gitCommitSummary")
        .child(
            text(id.chars().take(8).collect::<String>())
                .font(small.mono())
                .color(muted),
        )
        .child(
            text(message)
                .font(body)
                .color(t.color("text-primary"))
                .wrap_anywhere()
                .content_direction(),
        )
        .child(text(count).font(small).color(muted))
}

pub fn history_refs(refs: String) -> El {
    clipped(refs, TextRole::Small).color(tokens(dark()).color("accent-primary"))
}

pub fn history_meta(author: String, short: String) -> El {
    let t = tokens(dark());
    let ink = t.color("text-muted");
    row()
        .full_width()
        .separate(Space::Sm)
        .child(clipped(author, TextRole::Small).color(ink).remaining())
        .child(text(short).font(t.text(TextRole::Small).mono()).color(ink))
}

pub fn count(label: String) -> El {
    let t = tokens(dark());
    text(label)
        .text_role(TextRole::Small)
        .color(t.color("text-muted"))
        .opacity(t.metric("gitCount", "opacity").px())
}

pub fn branch(name: String) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let font = rune::TextStyle::new(size, t.number("font-weight-bold").px())
        .lh(size * t.number("line-height-normal").px());
    let mut label = text(name.clone()).font(font).truncate().content_direction();
    if !name.is_empty() {
        label = label.help(name);
    }
    row()
        .remaining()
        .items_center()
        .separate(Space::Sm)
        .child(
            icon(&BRANCH, t.length(crate::Length::Icon).px())
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(label)
}

pub fn chrome() -> El {
    let t = tokens(dark());
    let border = t.metric("readerHeader", "borderBottomWidth").px();
    row()
        .full_width()
        .items_center()
        .flex_wrap()
        .separate(Space::Xs)
        .pad(Space::Sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-divider"))
        .border_layout()
}

pub fn diff_notice(label: impl Into<String>) -> El {
    let t = tokens(dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    text(label)
        .role("status")
        .text_role(TextRole::Label)
        .color(t.color("text-secondary"))
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-base"))
        .border_layout()
        .wrap()
}

pub fn note(label: impl Into<String>, role: &'static str) -> El {
    let token = if role == "alert" {
        "status-error"
    } else {
        "text-muted"
    };
    text(label)
        .role(role)
        .text_role(TextRole::Small)
        .color(tokens(dark()).color(token))
        .full_width()
        .pad(Space::Md)
        .wrap()
}

pub fn changes(additions: u64, deletions: u64) -> El {
    let t = tokens(dark());
    let small = t.text(TextRole::Small);
    let bold =
        rune::TextStyle::new(small.size, t.number("font-weight-bold").px()).lh(small.line_px());
    row()
        .separate(Space::Xs)
        .child(
            text(format!("+{additions}"))
                .font(bold)
                .color(t.color("status-success")),
        )
        .child(
            text(format!("−{deletions}"))
                .font(bold)
                .color(t.color("status-error")),
        )
}

pub fn amend_toggle<S: 'static>(
    label: impl Into<String>,
    checked: bool,
    disabled: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let k = crate::kit(is_dark);
    let border = t.metric("gitContext", "borderBottomWidth").px();
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = label.into();
    let (box_fill, box_border) = if disabled {
        (t.color("surface-inset"), t.color("border-base"))
    } else if checked {
        (t.color("accent-primary"), t.color("accent-primary"))
    } else {
        (t.color("surface-control"), t.color("border-base"))
    };
    let indicator = rune::el()
        .size(14.0, 14.0)
        .center()
        .radius(0.0)
        .fill(box_fill)
        .border(border, box_border)
        .border_layout()
        .child(
            icon(k.glyph.check, 10.0)
                .color(t.color("text-on-accent"))
                .opacity(if checked { 1.0 } else { 0.0 }),
        )
        .a11y_hidden();
    let text_color = if disabled {
        t.color("text-muted")
    } else if checked {
        t.color("text-primary")
    } else {
        t.color("text-secondary")
    };
    let mut control = row()
        .full_width()
        .items_center()
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .role("checkbox")
        .label(label.clone())
        .checked(checked)
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(indicator)
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(text_color)
                .truncate()
                .remaining()
                .shrink()
                .min_w(0.0)
                .content_direction()
                .a11y_hidden(),
        );
    if disabled {
        control.opacity(0.55)
    } else {
        let toggle = Rc::new(toggle);
        let key_toggle = toggle.clone();
        control = control
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| toggle(s, tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                if !activate || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    key_toggle(s, tx);
                }
                true
            });
        control
    }
}

#[allow(clippy::too_many_arguments)]
pub fn discard_confirmation<S: 'static>(
    title: &str,
    message: &str,
    scope: &str,
    paths: &[String],
    cancel_label: &str,
    confirm_label: &str,
    busy: bool,
    confirm_disabled: bool,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    const MAX_VISIBLE_PATHS: usize = 8;
    let is_dark = dark();
    let t = tokens(is_dark);
    let k = crate::kit(is_dark);
    let border = t.metric("gitContext", "borderBottomWidth").px();
    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let esc_cancel = on_cancel.clone();
    let dismiss_cancel = on_cancel;
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();
    let cancel_btn = crate::layout::button_tx(cancel_label, busy, move |s, tx| cancel_press(s, tx))
        .key(DISCARD_CANCEL)
        .autofocus();
    let disable_confirm = busy || confirm_disabled;
    let confirm_btn = {
        let btn = rune_kit::Button::new(confirm_label)
            .variant(rune_kit::ButtonVariant::Danger)
            .disabled(disable_confirm)
            .on_press_tx(move |s, tx| confirm_press(s, tx))
            .build(&k)
            .key(DISCARD_CONFIRM);
        if disable_confirm {
            btn
        } else {
            btn.on_key(crate::layout::enter_action(on_confirm))
        }
    };
    let small = t.text(TextRole::Small);
    let mut path_list = col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(t.color("surface-inset"))
        .border(border, t.color("border-base"))
        .border_layout()
        .child(
            text(scope)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .content_direction(),
        );
    for path in paths.iter().take(MAX_VISIBLE_PATHS) {
        path_list = path_list.child(
            text(path)
                .font(small.mono())
                .color(t.color("text-primary"))
                .truncate()
                .literal_direction(),
        );
    }
    if paths.len() > MAX_VISIBLE_PATHS {
        path_list = path_list.child(
            text(format!("+{}", paths.len() - MAX_VISIBLE_PATHS))
                .font(small.mono())
                .color(t.color("text-muted")),
        );
    }
    let header = row()
        .full_width()
        .center_y()
        .pad(Space::Sm)
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate(),
        );
    let body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Md)
        .child(
            text(message)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(path_list)
        .child(
            row()
                .full_width()
                .flex_wrap()
                .justify_end()
                .separate(Space::Sm)
                .child(cancel_btn)
                .child(confirm_btn),
        );
    let card = col()
        .key(DISCARD_DIALOG)
        .role("alertdialog")
        .label(title)
        .full_width()
        .max_w(420.0)
        .fill(t.color("surface-overlay"))
        .border(border, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body)
        .on_key(move |s: &mut S, key, tx| {
            if key.key == rune::Key::Escape && key.mods == rune::Mods::default() {
                if !tx.key_repeat() && !busy {
                    esc_cancel(s, tx);
                }
                return true;
            }
            if key.key == rune::Key::Enter && key.mods == rune::Mods::default() {
                // Reflex Enter on the dialog never discards unless Confirm itself handled it.
                return true;
            }
            false
        })
        .modal_tx(true, move |s, tx| {
            if !busy {
                dismiss_cancel(s, tx);
            }
        });
    col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .pad(Space::Sm)
        .fill(t.color("overlay-scrim"))
        .child(card)
        .raise()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_returns_to_last_offset_after_the_view_unmounts() {
        #[derive(Default)]
        struct Test {
            bookmark: ScrollBookmark,
            hidden: bool,
        }
        fn view(test: &Test, _: &mut rune::Cx<Test>) -> El {
            let mut root = col().full_width().full_height().child(
                crate::layout::button("toggle", false, |test: &mut Test| {
                    if !test.hidden {
                        test.bookmark.retain_for_remount();
                    }
                    test.hidden = !test.hidden;
                })
                .key("toggle"),
            );
            if !test.hidden {
                root = root.child(
                    saved_scroll::<Test>("list", &test.bookmark)
                        .children((0..100).map(|n| text(format!("entry {n}")))),
                );
            }
            root
        }
        let mut rt = rune::Runtime::new(
            Test::default(),
            view,
            (340.0, 300.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.set_wheel_glide(false);
        rt.wheel(160.0, 170.0, -420.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        let offset = rt.state.bookmark.0.get().0;
        assert!(offset > 100.0, "offset {offset}");
        for _ in 0..2 {
            let (x, y) = rt.find("toggle").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
        }
        assert!(!rt.state.hidden);
        assert_eq!(rt.state.bookmark.0.get(), (offset, false));
    }

    #[test]
    fn chrome_branch_section_and_diff_notice_follow_light_and_dark_tokens() {
        fn find_node<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
            if node.get("key").and_then(|v| v.as_str()) == Some(key) {
                return Some(node);
            }
            node.get("children")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .find_map(|child| find_node(child, key))
        }

        for dark in [false, true] {
            let mut rt = rune::Runtime::new(
                dark,
                |&dark, cx| {
                    crate::layout::render_with_dark(cx, dark, |_| {
                        col()
                            .full_width()
                            .child(chrome().key("chrome"))
                            .child(branch("feat/rust-server".into()).key("branch"))
                            .child(diff_notice("Whitespace only").key("notice"))
                            .child(section(false).key("section-mid"))
                            .child(section(true).key("section-last"))
                    })
                },
                (420.0, 280.0),
                rune::Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let t = tokens(dark);
            let elements = rt.elements();

            let chrome_el = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("chrome"))
                .expect("chrome element");
            assert_eq!(chrome_el.fill, t.color("surface-chrome"));
            assert_eq!(chrome_el.border_color, Some(t.color("border-divider")));

            let branch_el = elements
                .iter()
                .find(|el| el.help.as_deref() == Some("feat/rust-server"))
                .expect("branch title with tooltip for truncated names");
            assert_eq!(t.number("font-size-sm").px(), 12.0);
            assert_eq!(t.number("font-weight-bold").px(), 700.0);
            assert!(
                branch_el.rect[3]
                    >= t.number("font-size-sm").px() * t.number("line-height-normal").px() - 0.5,
                "branch title height must match 12px line height"
            );

            let notice_el = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("notice"))
                .expect("diff_notice element");
            assert_eq!(t.text(TextRole::Label).size, t.number("font-size-sm").px());
            assert_eq!(notice_el.text_color, Some(t.color("text-secondary")));
            assert_eq!(notice_el.border_color, Some(t.color("border-base")));
            let expected_notice_min_h =
                t.text(TextRole::Label).line_px() + 2.0 * t.space(Space::Sm).px();
            assert!(
                notice_el.rect[3] >= expected_notice_min_h,
                "diff_notice height {} must match 12px TextRole::Label + padding ({expected_notice_min_h})",
                notice_el.rect[3]
            );
            let a11y = rt.accessibility_json();
            let notice_node = find_node(&a11y, "notice").expect("notice a11y node");
            assert_eq!(notice_node["role"], "status");
            assert_eq!(notice_node["name"], "Whitespace only");

            let mid_section = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("section-mid"))
                .expect("non-last section");
            assert_eq!(mid_section.border_color, Some(t.color("border-divider")));

            let last_section = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("section-last"))
                .expect("last section");
            assert_eq!(
                last_section.border_color, None,
                "last section must omit bottom border matching Solid last:border-b-0"
            );
        }
    }

    #[test]
    fn stage_action_button_renders_secondary_verb_and_path_with_border() {
        for dark in [false, true] {
            let mut rt = rune::Runtime::new(
                dark,
                |&dark, cx| {
                    crate::layout::render_with_dark(cx, dark, |_| {
                        col()
                            .full_width()
                            .child(
                                stage_action_button(
                                    "Stage file",
                                    Some("src/main.rs"),
                                    Some("src/main.rs".into()),
                                    false,
                                    |_: &mut bool, _| {},
                                )
                                .key("single-stage"),
                            )
                            .child(
                                stage_action_button(
                                    "Stage file",
                                    Some("src/main.rs"),
                                    Some("src/main.rs".into()),
                                    true,
                                    |_: &mut bool, _| {},
                                )
                                .key("disabled-stage"),
                            )
                            .child(
                                panel_more_button("Load more", None, false, |_: &mut bool, _| {})
                                    .key("load-more"),
                            )
                    })
                },
                (340.0, 200.0),
                rune::Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let t = tokens(dark);
            let elements = rt.elements();

            let btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("single-stage"))
                .expect("single-stage button");
            assert_eq!(btn.fill, rune::Color::TRANSPARENT);
            assert_eq!(btn.border_color, None);

            let verb = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("git-stage-action-verb"))
                .expect("action verb");
            assert_eq!(
                verb.text_color,
                Some(t.color("text-secondary")),
                "stage action verb must use secondary ink in dark={dark}"
            );

            let path = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("git-stage-action-path"))
                .expect("muted file path");
            assert_eq!(
                path.text_color,
                Some(t.color("text-secondary")),
                "stage action file path must use muted/secondary ink (not blue accent) in dark={dark}"
            );
            assert_ne!(path.text_color, Some(t.color("accent-primary")));

            let disabled_btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("disabled-stage"))
                .expect("disabled-stage button");
            assert!((disabled_btn.opacity - 0.5).abs() < 0.01);

            let more = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("load-more"))
                .expect("load-more button");
            assert_eq!(more.border_color, None);
        }
    }

    #[test]
    fn history_subject_and_worktree_picker_follow_solid_typography_and_surface_tokens() {
        for dark in [false, true] {
            for open in [false, true] {
                let mut rt = rune::Runtime::new(
                    (dark, open),
                    |&(dark, open), cx| {
                        let labels = vec![
                            "CodeNomad · dev".to_string(),
                            "wt-1 · HEAD détachée".to_string(),
                        ];
                        crate::layout::render_with_dark(cx, dark, |_| {
                            let mut overlay = Vec::new();
                            let picker = worktree_picker(
                                &labels,
                                Some("CodeNomad · dev"),
                                "Worktree",
                                Some("D:/CodeNomad"),
                                360.0,
                                open,
                                false,
                                |_: &mut (bool, bool)| {},
                                |_: &mut (bool, bool)| {},
                                |_: &mut (bool, bool), _, _| {},
                                &mut overlay,
                            );
                            let mut root = col()
                                .full_width()
                                .child(
                                    history_subject("feat: real bench parity".into())
                                        .key("subject"),
                                )
                                .child(picker);
                            for layer in overlay {
                                root = root.child(layer);
                            }
                            root
                        })
                    },
                    (360.0, 320.0),
                    rune::Env::new(dark, 1.0),
                );
                rt.frame(0.0);
                let t = tokens(dark);
                let elements = rt.elements();

                let subject = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some("subject"))
                    .expect("history_subject");
                assert_eq!(t.number("font-size-sm").px(), 12.0);
                assert_eq!(t.number("font-weight-medium").px(), 500.0);
                assert_eq!(subject.text_color, Some(t.color("text-primary")));
                let expected_subject_lh =
                    t.number("font-size-sm").px() * t.number("line-height-normal").px();
                assert!(
                    (subject.rect[3] - expected_subject_lh).abs() <= 1.0,
                    "commit subject height {} must match 12px line height ({expected_subject_lh})",
                    subject.rect[3]
                );

                let trigger = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some("git-worktree-trigger"))
                    .expect("git-worktree-trigger");
                if !open {
                    assert_eq!(trigger.fill, t.color("surface-control"));
                }
                assert_eq!(
                    trigger.border_color, None,
                    "worktree trigger relies on SelectAppearance::Field inset ring without a duplicate outer border"
                );
                let trigger_label = elements
                    .iter()
                    .find(|el| {
                        el.text.as_deref() == Some("CodeNomad · dev")
                            && el.path.contains("/git-worktree-trigger/")
                    })
                    .expect("worktree trigger label");
                assert_eq!(
                    trigger_label.text_color,
                    Some(t.color("text-muted")),
                    "worktree trigger ink must stay muted both closed and open (dark={dark}, open={open})"
                );
                assert!(
                    trigger_label.rect[3] <= t.text(TextRole::Small).line_px() + 1.0,
                    "worktree trigger height {} must stay at 11px TextRole::Small",
                    trigger_label.rect[3]
                );

                if open {
                    let option_label = elements
                        .iter()
                        .find(|el| {
                            el.text.as_deref() == Some("wt-1 · HEAD détachée")
                                && el.path.contains("/git-worktree-content/")
                        })
                        .expect("open worktree option label");
                    assert_eq!(
                        option_label.text_color,
                        Some(t.color("text-primary")),
                        "open worktree options must use text-primary (dark={dark})"
                    );
                    assert!(
                        option_label.rect[3] >= t.text(TextRole::Body).line_px() - 1.0,
                        "open worktree option height {} must reflect 13px TextRole::Body ({})",
                        option_label.rect[3],
                        t.text(TextRole::Body).line_px()
                    );
                }
            }
        }
    }

    #[test]
    fn worktree_menu_is_440px_wide_with_full_path_copy_and_delete() {
        let mut rt = rune::Runtime::new(
            (),
            |_, cx| {
                crate::layout::render_with_dark(cx, true, |_| {
                    let mut overlays = Vec::new();
                    let ctx = crate::composer::WorktreeBarContext {
                        prefix: "Worktree:".into(),
                        show_prefix: true,
                        compact_icon_only: false,
                        is_root: false,
                        workspace_label: "Workspace".into(),
                    };
                    let entries = [
                        WorktreeMenuEntry {
                            slug: "root",
                            label: "Workspace",
                            directory: "D:\\CodeNomad",
                            display_path: ".",
                            selected: false,
                            removable: false,
                            selectable: true,
                        },
                        WorktreeMenuEntry {
                            slug: "wt-1",
                            label: "rune/visual-parity-batch2",
                            directory: "D:\\CodeNomad\\.codenomad\\worktrees\\rune-chat-b6-b9-c5",
                            display_path: ".codenomad/worktrees/rune-chat-b6-b9-c5",
                            selected: true,
                            removable: true,
                            selectable: true,
                        },
                    ];
                    let trigger = crate::composer::with_worktree_bar(ctx, || {
                        session_worktree_bar(
                            WorktreeMenuProps {
                                entries: &entries,
                                current_label: Some("rune/visual-parity-batch2"),
                                unavailable: "Unavailable",
                                create_label: "New worktree",
                                create_description: "From current branch",
                                create_disabled: false,
                                copy_label: "Copy path",
                                open_in_file_manager_label: "Open in file manager",
                                can_open_in_file_manager: false,
                                delete_label: "Delete worktree",
                                viewport_width: 720.0,
                                open: true,
                                disabled: false,
                            },
                            |_: &mut ()| {},
                            |_: &mut ()| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _, _, _| {},
                            |_: &mut (), _, _| {},
                            &mut overlays,
                        )
                        .unwrap()
                    })
                    .unwrap();
                    let mut root = col().w_full().h_full().child(trigger);
                    for layer in overlays {
                        root = root.child(layer);
                    }
                    root
                })
            },
            (720.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let menu = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(crate::composer::WORKTREE_MENU))
            .expect("BA47: worktree menu mounted");
        assert!(
            menu.rect[2] >= 440.0,
            "BA47: worktree menu must be >= 440px wide, got {}",
            menu.rect[2]
        );
        assert!(
            elements
                .iter()
                .any(|el| el.text.as_deref() == Some(".codenomad/worktrees/rune-chat-b6-b9-c5")),
            "BA69: relative worktree path must be rendered"
        );
        let row = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-worktree-row-wt-1"))
            .expect("BA69: worktree row");
        assert!(
            row.rect[3] >= 59.0,
            "BA69: worktree row must be >= 59px tall, got {}",
            row.rect[3]
        );
        let copy_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-worktree-copy-wt-1"))
            .expect("BA47: copy path action must be rendered on worktree entry");
        let delete_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-worktree-delete-wt-1"))
            .expect("BA47: delete action must be rendered on removable worktree entry");
        assert!(
            delete_btn.rect[1] < copy_btn.rect[1]
                && (delete_btn.rect[0] - copy_btn.rect[0]).abs() < 2.0,
            "BA69: delete button must be stacked vertically above copy button (delete={:?}, copy={:?})",
            delete_btn.rect,
            copy_btn.rect
        );

        // Narrow 360px viewport clamps the menu width to stay inside the viewport,
        // and disabling the trigger preserves the selected branch label.
        let mut narrow = rune::Runtime::new(
            (),
            |_, cx| {
                crate::layout::render(cx, |_| {
                    let mut overlays = Vec::new();
                    let ctx = crate::composer::WorktreeBarContext {
                        prefix: "Worktree".into(),
                        show_prefix: true,
                        compact_icon_only: false,
                        is_root: false,
                        workspace_label: "Workspace".into(),
                    };
                    let entries = [WorktreeMenuEntry {
                        slug: "wt-1",
                        label: "rune/visual-parity-batch2",
                        directory: "D:\\CodeNomad\\.codenomad\\worktrees\\rune-chat-b6-b9-c5",
                        display_path: ".codenomad/worktrees/rune-chat-b6-b9-c5",
                        selected: true,
                        removable: true,
                        selectable: true,
                    }];
                    let trigger_open = crate::composer::with_worktree_bar(ctx.clone(), || {
                        session_worktree_bar(
                            WorktreeMenuProps {
                                entries: &entries,
                                current_label: Some("rune/visual-parity-batch2"),
                                unavailable: "Unavailable",
                                create_label: "New worktree",
                                create_description: "From current branch",
                                create_disabled: false,
                                copy_label: "Copy path",
                                open_in_file_manager_label: "Open in file manager",
                                can_open_in_file_manager: false,
                                delete_label: "Delete worktree",
                                viewport_width: 360.0,
                                open: true,
                                disabled: false,
                            },
                            |_: &mut ()| {},
                            |_: &mut ()| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _, _, _| {},
                            |_: &mut (), _, _| {},
                            &mut overlays,
                        )
                        .unwrap()
                    })
                    .unwrap();
                    let mut disabled_overlays = Vec::new();
                    let trigger_disabled = crate::composer::with_worktree_bar(ctx, || {
                        session_worktree_bar(
                            WorktreeMenuProps {
                                entries: &entries,
                                current_label: Some("rune/visual-parity-batch2"),
                                unavailable: "Unavailable",
                                create_label: "New worktree",
                                create_description: "From current branch",
                                create_disabled: false,
                                copy_label: "Copy path",
                                open_in_file_manager_label: "Open in file manager",
                                can_open_in_file_manager: false,
                                delete_label: "Delete worktree",
                                viewport_width: 360.0,
                                open: false,
                                disabled: true,
                            },
                            |_: &mut ()| {},
                            |_: &mut ()| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _, _, _| {},
                            |_: &mut (), _, _| {},
                            &mut disabled_overlays,
                        )
                        .unwrap()
                    })
                    .unwrap();
                    let mut root = col()
                        .w_full()
                        .h_full()
                        .child(trigger_open)
                        .child(trigger_disabled);
                    for layer in overlays {
                        root = root.child(layer);
                    }
                    root
                })
            },
            (360.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        narrow.frame(0.0);
        let narrow_els = narrow.elements();
        let narrow_menu = narrow_els
            .iter()
            .find(|el| el.key.as_deref() == Some(crate::composer::WORKTREE_MENU))
            .expect("narrow worktree menu");
        assert!(
            narrow_menu.rect[2] <= 345.0,
            "worktree menu must clamp to narrow viewport, got {}",
            narrow_menu.rect[2]
        );
        assert!(
            narrow_els
                .iter()
                .all(|el| el.text.as_deref() != Some("Unavailable")),
            "disabled trigger with current_label must not flicker to Unavailable"
        );
    }
}
