use super::Glyph;
use crate::{
    Space, TextRole,
    icon_button::{ButtonIntent, IconButton},
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Tx, col, row, text};

pub fn header_icon_button<S: 'static>(
    glyph: &'static Glyph,
    name: impl Into<String>,
    disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    crate::primitives::bordered_icon_button(
        IconButton::new(glyph, name, ButtonIntent::value_toggle(active)),
        crate::primitives::BorderedIconButtonSpec {
            dark,
            side: t.length(crate::Length::IconButton).px(),
            glyph_size: t.length(crate::Length::Icon).px(),
            border_width: t.metric("gitContext", "borderBottomWidth").px(),
            idle_fill_role: "surface-canvas",
            ink_role: None,
            disabled,
        },
        press,
    )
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
