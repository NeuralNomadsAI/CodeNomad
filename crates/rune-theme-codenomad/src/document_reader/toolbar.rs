use super::*;
pub use crate::icons::PAPERCLIP;
use crate::{
    icon_button::IconButton,
    icons::{CHECK, CHEVRON_DOWN, CHEVRON_UP, COPY, X_MARK as CLOSE},
    primitives::{BorderedIconButtonSpec, bordered_icon_button},
};
use rune::{TextEdit, Tx};
use std::rc::Rc;

// Lucide glyphs, the source of the Files controls.
const WRAP: Icon = Icon {
    name: "lucide-wrap-text",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18M3 12h15a3 3 0 1 1 0 6h-4m2-2-2 2 2 2M3 18h7"/></g>"#,
};
const SEARCH: Icon = Icon {
    name: "lucide-search",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/></g>"#,
};

fn header_icon_button<S: 'static>(
    dark: bool,
    button: IconButton<S>,
    ink_role: Option<&'static str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark);
    bordered_icon_button(
        button,
        BorderedIconButtonSpec {
            dark,
            side: t.length(Length::IconButton).px(),
            glyph_size: t.length(Length::Icon).px(),
            border_width: t.metric("windowIconFocus", "outlineWidth").px(),
            idle_fill_role: "surface-canvas",
            ink_role,
            disabled,
        },
        press,
    )
}

pub fn copy_button<S: 'static>(
    dark: bool,
    label: &str,
    copied: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(
        dark,
        IconButton::action(if copied { &CHECK } else { &COPY }, label),
        copied.then_some("status-success"),
        false,
        press,
    )
}

pub fn search_button<S: 'static>(
    dark: bool,
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(
        dark,
        IconButton::disclosure(&SEARCH, label, active),
        None,
        false,
        press,
    )
}

pub fn attach_button<S: 'static>(
    dark: bool,
    label: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(
        dark,
        IconButton::action(&PAPERCLIP, label),
        None,
        false,
        press,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn search_bar<S: 'static>(
    dark: bool,
    query: &TextEdit,
    placeholder: &str,
    count_label: &str,
    has_matches: bool,
    prev_label: &str,
    next_label: &str,
    close_label: &str,
    edit: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    on_change: impl Fn(&mut S, &mut Tx) + 'static,
    on_prev: impl Fn(&mut S, &mut Tx) + 'static,
    on_next: impl Fn(&mut S, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark);
    let border = t.metric("readerHeader", "borderBottomWidth").px();
    let small = t.text(TextRole::Small);
    let field_h = small.line_px() + 2.0 * t.space(Space::Xs).px();
    let on_prev = Rc::new(on_prev);
    let on_next = Rc::new(on_next);
    let on_close = Rc::new(on_close);
    let key_prev = on_prev.clone();
    let key_next = on_next.clone();
    let key_close = on_close.clone();

    let input = rune::col()
        .grow(1.0)
        .min_w(0.0)
        .border(border, t.color("border-base"))
        .border_layout()
        .child(
            crate::layout::hinted_field(query, placeholder)
                .label(placeholder)
                .text_style(small)
                .height(field_h)
                .input_mode(rune::InputMode::Search)
                .autofill(rune::Autofill::Off)
                .on_edit(edit)
                .on_change(on_change)
                .on_key(move |s: &mut S, key, tx| {
                    if key.key == rune::Key::Escape && key.mods == rune::Mods::default() {
                        key_close(s, tx);
                        return true;
                    }
                    if key.key == rune::Key::Enter
                        && !key.mods.ctrl
                        && !key.mods.cmd
                        && !key.mods.alt
                    {
                        if !tx.key_repeat() {
                            if key.mods.shift {
                                key_prev(s, tx);
                            } else {
                                key_next(s, tx);
                            }
                        }
                        return true;
                    }
                    false
                })
                .build(&crate::field_kit(dark))
                .key("file-search-input"),
        );

    rune::row()
        .key("file-search-bar")
        .role("search")
        .label(placeholder)
        .items_center()
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-divider"))
        .border_layout()
        .child(input)
        .child(
            rune::text(count_label)
                .key("file-search-count")
                .font(small)
                .color(t.color("text-muted"))
                .shrink(),
        )
        .child(
            header_icon_button(
                dark,
                IconButton::action(&CHEVRON_UP, prev_label),
                None,
                !has_matches,
                move |s, tx| on_prev(s, tx),
            )
            .key("file-search-prev"),
        )
        .child(
            header_icon_button(
                dark,
                IconButton::action(&CHEVRON_DOWN, next_label),
                None,
                !has_matches,
                move |s, tx| on_next(s, tx),
            )
            .key("file-search-next"),
        )
        .child(
            header_icon_button(
                dark,
                IconButton::action(&CLOSE, close_label),
                None,
                false,
                move |s, tx| on_close(s, tx),
            )
            .key("file-search-close"),
        )
}
pub fn wrap_button<S: 'static>(
    dark: bool,
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(
        dark,
        IconButton::toggle(&WRAP, label, active),
        None,
        false,
        press,
    )
}
