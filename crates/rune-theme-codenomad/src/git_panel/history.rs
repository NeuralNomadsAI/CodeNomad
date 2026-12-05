use super::{ARROW_LEFT, BRANCH, COMMIT, band, clipped};
use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Tx, col, icon, row, text};

pub fn history_row<S: 'static>(
    name: String,
    content: El,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    history_action(name, &COMMIT, 2.0, false, content, disabled, press)
}

pub fn history_back<S: 'static>(
    name: &str,
    press: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    history_action(
        name.into(),
        &ARROW_LEFT,
        0.0,
        true,
        text(name).text_role(TextRole::Small),
        false,
        press,
    )
}

fn history_action<S: 'static>(
    name: String,
    glyph: &'static rune::Icon,
    icon_top: f32,
    mirror_in_rtl: bool,
    content: El,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    let t = tokens(dark());
    let metric = |name| t.metric("gitHistoryRow", name).px();
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let mut glyph_el = icon(glyph, t.length(crate::Length::Icon).px()).color(t.color("text-muted"));
    if mirror_in_rtl {
        glyph_el = glyph_el.mirror_in_rtl();
    }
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
        .child(col().pt(icon_top).child(glyph_el).a11y_hidden())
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
