use super::*;
pub use crate::icons::PAPERCLIP;
use crate::{
    icon_button::{IconButton, IconButtonProfile},
    icons::{CHECK, CHEVRON_DOWN, CHEVRON_UP, COPY},
    search_field::{FieldSize, SearchField},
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

fn header_icon_button<S: 'static>(dark: bool, button: IconButton<S>) -> IconButton<S> {
    let t = tokens(dark);
    let side = t
        .length(if crate::layout::touch_controls() {
            Length::TouchTarget
        } else {
            Length::ControlSmall
        })
        .px();
    button.profile(IconButtonProfile::CanvasToolbar).size(side)
}

pub fn copy_button<S: 'static>(
    dark: bool,
    label: &str,
    copied: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let button = if copied {
        IconButton::action(&CHECK, label).rest_ink(tokens(dark).color("status-success"))
    } else {
        IconButton::action(&COPY, label)
    };
    header_icon_button(dark, button).build_copy(dark, press)
}

pub fn search_button<S: 'static>(
    dark: bool,
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(dark, IconButton::disclosure(&SEARCH, label, active))
        .on_press_tx(press)
        .build_for(dark)
}

pub fn attach_button<S: 'static>(
    dark: bool,
    label: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(dark, IconButton::action(&PAPERCLIP, label))
        .on_press_tx(press)
        .build_for(dark)
}

fn is_step_enter(key: &rune::KeyEvent) -> bool {
    key.key == rune::Key::Enter
        && !key.mods.ctrl
        && !key.mods.cmd
        && !key.mods.alt
        && !key.mods.logo
}

fn is_plain_escape(key: &rune::KeyEvent) -> bool {
    key.key == rune::Key::Escape && key.mods == rune::Mods::default()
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
    clear_label: &str,
    edit: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    on_change: impl Fn(&mut S, &mut Tx) + 'static,
    on_prev: impl Fn(&mut S, &mut Tx) + 'static,
    on_next: impl Fn(&mut S, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark);
    let border = t.metric("readerHeader", "borderBottomWidth").px();
    let small = t.text(TextRole::Small);
    let edit = Rc::new(edit);
    let key_edit = Rc::clone(&edit);
    let clear_edit = Rc::clone(&edit);
    let bar_key_edit = Rc::clone(&edit);
    let bar_up_edit = Rc::clone(&edit);
    let on_change = Rc::new(on_change);
    let clear_change = Rc::clone(&on_change);
    let on_prev = Rc::new(on_prev);
    let on_next = Rc::new(on_next);
    let on_close = Rc::new(on_close);
    let key_prev = on_prev.clone();
    let key_next = on_next.clone();
    let key_close = on_close.clone();
    let bar_close = on_close.clone();

    let input = crate::layout::hinted_field(query, placeholder)
        .label(placeholder)
        .input_mode(rune::InputMode::Search)
        .autofill(rune::Autofill::Off)
        .on_edit(move |s: &mut S| edit(s))
        .on_change(move |s: &mut S, tx| on_change(s, tx))
        .on_key(move |s: &mut S, key, tx| {
            if key_edit(s).is_composing() {
                return false;
            }
            if is_plain_escape(key) {
                if !tx.key_repeat() {
                    key_close(s, tx);
                }
                return true;
            }
            if is_step_enter(key) {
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
        });

    let prev_btn = header_icon_button(dark, IconButton::action(&CHEVRON_UP, prev_label))
        .disabled(!has_matches)
        .on_press_tx(move |s, tx| on_prev(s, tx))
        .build_for(dark)
        .keeps_text_selection()
        .key("file-search-prev");
    let next_btn = header_icon_button(dark, IconButton::action(&CHEVRON_DOWN, next_label))
        .disabled(!has_matches)
        .on_press_tx(move |s, tx| on_next(s, tx))
        .build_for(dark)
        .keeps_text_selection()
        .key("file-search-next");
    let close_btn = crate::window_control::close_button(
        crate::window_control::CloseKind::Toolbar,
        close_label,
        move |s, tx| on_close(s, tx),
    )
    .key("file-search-close");

    let status = (!count_label.is_empty()).then(|| {
        rune::text(count_label)
            .key("file-search-count")
            .role("status")
            .font(small.features("'tnum' 1"))
            .color(t.color("text-muted"))
            .shrink()
    });

    let search = SearchField::boxed(input, "file-search-input")
        .dark(dark)
        .field_size(FieldSize::Compact)
        .clear_button(!query.text.is_empty(), clear_label, move |s: &mut S, tx| {
            *clear_edit(s) = TextEdit::new("");
            clear_change(s, tx);
            tx.focus("file-search-input", tx.focus_visible());
        })
        .status_opt(status)
        .navigation(prev_btn, next_btn)
        .trailing(close_btn)
        .row_gap(Space::Sm)
        .build();

    rune::row()
        .key("file-search-bar")
        .role("search")
        .label(placeholder)
        .items_center()
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, border, 0.0], t.color("border-divider"))
        .border_layout()
        .on_key(move |s: &mut S, key, tx| {
            if bar_key_edit(s).is_composing() {
                return false;
            }
            if is_plain_escape(key) {
                if !tx.key_repeat() {
                    bar_close(s, tx);
                }
                return true;
            }
            false
        })
        .on_key_up(move |s: &mut S, key, tx| {
            if bar_up_edit(s).is_composing() {
                return false;
            }
            (tx.focus_within("file-search-input") && is_step_enter(key))
                || (tx.focus_within("file-search-bar") && is_plain_escape(key))
        })
        .child(search)
}
pub fn wrap_button<S: 'static>(
    dark: bool,
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    header_icon_button(dark, IconButton::toggle(&WRAP, label, active))
        .on_press_tx(press)
        .build_for(dark)
}
