use super::Glyph;
use crate::{
    Space, TextRole,
    icon_button::{ButtonIntent, IconButton},
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Tx, row, text};

pub fn header_icon_button<S: 'static>(
    glyph: &'static Glyph,
    name: impl Into<String>,
    disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button_with_help(glyph, name, None, disabled, active, press)
}

pub fn header_icon_button_with_help<S: 'static>(
    glyph: &'static Glyph,
    name: impl Into<String>,
    help: Option<String>,
    disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut button = IconButton::new(glyph, name, ButtonIntent::value_toggle(active))
        .profile(crate::icon_button::IconButtonProfile::CanvasToolbar)
        .disabled(disabled)
        .focusable_when_disabled(help.is_some())
        .on_press_tx(press);
    if let Some(help) = help {
        button = button.help(help.clone()).description(help);
    }
    button.build()
}

pub fn diff_heading(title: El, subtitle: El) -> El {
    rune::col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .separate(Space::Xs)
        .child(title)
        .child(subtitle)
}

pub fn diff_title(path: impl Into<String>) -> El {
    let t = tokens(dark());
    let font = rune::TextStyle::new(
        t.metric("readerTitle", "fontSize").px(),
        t.metric("readerTitle", "fontWeight").px(),
    )
    .lh(t.metric("readerTitle", "lineHeight").px());
    text(path.into())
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
    text(label.into())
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
    let kit = crate::kit(dark());
    let locale = crate::catalogue::render_locale(|| "en");
    let code_font = rune::TextStyle {
        size: 12.0,
        line_height: 18.0,
        ..kit.ty.mono
    };
    let view = rune_kit::diff::DiffView::new(get, get_mut)
        .key(key)
        .scroll_bar_styled(crate::layout::scroll_bar_style())
        .syntax_theme(crate::git_diff::diff_syntax_theme(&kit))
        .code_font(code_font)
        .header_height(0.0)
        .labels(crate::git_diff::diff_labels(locale));
    let view = match comment {
        Some(comment) => view.on_comment(move |s, lines, tx| comment(s, lines, tx)),
        None => view,
    };
    view.build(state, &kit)
}

pub fn chrome() -> El {
    let t = tokens(dark());
    let border = t.metric("readerHeader", "borderBottomWidth").px();
    row()
        .full_width()
        .items_center()
        .separate(Space::Xs)
        .pad(Space::Sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-divider"))
        .border_layout()
}

pub fn diff_notice(label: impl Into<String>) -> El {
    let t = tokens(dark());
    let border = t.metric("gitContext", "borderBottomWidth").px();
    crate::feedback::Feedback::banner(crate::feedback::FeedbackTone::Info, label)
        .text_role(TextRole::Label)
        .padded(Space::Sm)
        .bottom_border(border, "border-base")
        .fill_token("surface-canvas")
        .build()
        .border_layout()
}

pub fn note(label: impl Into<String>, role: &'static str) -> El {
    let tone = if role == "alert" {
        crate::feedback::FeedbackTone::Error
    } else {
        crate::feedback::FeedbackTone::Neutral
    };
    crate::feedback::Feedback::inline(tone, label)
        .role(role)
        .padded(Space::Md)
        .build()
}

pub(crate) fn changes_count_style(t: &crate::Tokens) -> rune::TextStyle {
    let small = t.text(TextRole::Small);
    rune::TextStyle::new(small.size, t.number("font-weight-bold").px()).lh(small.line_px())
}

pub fn changes(additions: u64, deletions: u64) -> El {
    let t = tokens(dark());
    let bold = changes_count_style(t);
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
