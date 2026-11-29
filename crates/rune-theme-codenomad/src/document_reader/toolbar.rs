use super::*;
use rune::{TextEdit, Tx};
use std::rc::Rc;

// Lucide glyphs, the source of the Files controls.
const WRAP: Icon = Icon {
    name: "lucide-wrap-text",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18M3 12h15a3 3 0 1 1 0 6h-4m2-2-2 2 2 2M3 18h7"/></g>"#,
};
const COPY: Icon = Icon {
    name: "lucide-copy",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></g>"#,
};
const CHECK: Icon = Icon {
    name: "lucide-check",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></g>"#,
};
const SEARCH: Icon = Icon {
    name: "lucide-search",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/></g>"#,
};
const CHEVRON_UP: Icon = Icon {
    name: "lucide-chevron-up",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m18 15-6-6-6 6"/></g>"#,
};
const CHEVRON_DOWN: Icon = Icon {
    name: "lucide-chevron-down",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></g>"#,
};
const CLOSE: Icon = Icon {
    name: "lucide-x",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></g>"#,
};
pub static PAPERCLIP: Icon = Icon {
    name: "lucide-paperclip",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/></g>"#,
};

fn header_icon_button<S: 'static>(
    dark: bool,
    glyph: &'static Icon,
    label: &str,
    active: Option<bool>,
    ink_role: Option<&'static str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark);
    let side = t.length(Length::IconButton).px();
    let outline = t.metric("windowIconFocus", "outlineWidth").px();
    let pressed = active == Some(true) && !disabled;
    let fill = t.color(if pressed {
        "icon-toggle-active-bg"
    } else {
        "surface-canvas"
    });
    let ink = t.color(if let Some(role) = ink_role {
        role
    } else if pressed {
        "text-primary"
    } else {
        "icon-button-color"
    });
    let mut button = rune::row()
        .size(side, side)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .focusable(!disabled)
        .disabled(disabled)
        .fill(fill)
        .border(outline, t.color("border-base"))
        .border_layout()
        .focus_ring(
            outline,
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .child(
            rune::icon(glyph, t.length(Length::Icon).px())
                .color(ink)
                .a11y_hidden(),
        );
    if let Some(checked) = active {
        button = button.checked(checked);
    }
    if disabled {
        button.opacity(0.55)
    } else {
        let press = Rc::new(press);
        let enter = press.clone();
        button
            .hover(t.color(if pressed {
                "icon-toggle-active-bg"
            } else {
                "surface-hover"
            }))
            .on_key(move |s: &mut S, key, tx| {
                if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    enter(s, tx);
                }
                true
            })
            .on_press_tx(move |s, tx| press(s, tx))
    }
}

pub fn copy_button<S: 'static>(
    dark: bool,
    label: &str,
    copied: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(
        dark,
        if copied { &CHECK } else { &COPY },
        label,
        None,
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
    header_icon_button(dark, &SEARCH, label, Some(active), None, false, press)
}

pub fn attach_button<S: 'static>(
    dark: bool,
    label: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(dark, &PAPERCLIP, label, None, None, false, press)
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
                &CHEVRON_UP,
                prev_label,
                None,
                None,
                !has_matches,
                move |s, tx| on_prev(s, tx),
            )
            .key("file-search-prev"),
        )
        .child(
            header_icon_button(
                dark,
                &CHEVRON_DOWN,
                next_label,
                None,
                None,
                !has_matches,
                move |s, tx| on_next(s, tx),
            )
            .key("file-search-next"),
        )
        .child(
            header_icon_button(
                dark,
                &CLOSE,
                close_label,
                None,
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
    header_icon_button(dark, &WRAP, label, Some(active), None, false, press)
}
