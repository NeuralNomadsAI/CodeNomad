pub use crate::icons::PAPERCLIP;
use crate::{
    Length, Space, field_kit,
    icon_button::{IconButton, IconButtonProfile},
    icons::COPY,
    tokens,
    window_control::{CloseKind, close_button},
};
use rune::{El, Icon, TextEdit, Tx};
use rune_kit::{ControlSize, FindBar, FindBarAppearance, FindBarStatusPlacement};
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
    label: &str,
    copied: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = crate::layout::dark();
    header_icon_button(dark, IconButton::action(&COPY, label).copied(copied))
        .build_copy(dark, press)
}

pub fn search_button<S: 'static>(
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = crate::layout::dark();
    header_icon_button(dark, IconButton::disclosure(&SEARCH, label, active))
        .on_press_tx(press)
        .build_for(dark)
}

pub fn attach_button<S: 'static>(label: &str, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    let dark = crate::layout::dark();
    header_icon_button(dark, IconButton::action(&PAPERCLIP, label))
        .on_press_tx(press)
        .build_for(dark)
}

#[allow(clippy::too_many_arguments)]
pub fn search_bar<S: 'static>(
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
    let dark = crate::layout::dark();
    let touch = crate::layout::touch_controls();
    let t = tokens(dark);
    let k = field_kit(dark);
    let border = t.metric("readerHeader", "borderBottomWidth").px();
    let control_size = if touch {
        ControlSize::ExtraLarge
    } else {
        ControlSize::Small
    };
    let [danger_hover, danger_press, danger_ink] = crate::tokens::danger_icon_colors();
    let edit = Rc::new(edit);
    let clear_edit = Rc::clone(&edit);
    let on_change = Rc::new(on_change);
    let clear_change = Rc::clone(&on_change);
    let on_prev = Rc::new(on_prev);
    let on_next = Rc::new(on_next);
    let enter_prev = Rc::clone(&on_prev);
    let enter_next = Rc::clone(&on_next);

    let mut bar = FindBar::new(query)
        .appearance(FindBarAppearance::Inline)
        .boxed_input(true)
        .control_size(control_size)
        .autofill(crate::search_field::QUERY_AUTOFILL)
        .width(None)
        .status_placement(FindBarStatusPlacement::Beside)
        .status_text(count_label)
        .matches(None, usize::from(has_matches))
        .label(placeholder)
        .placeholder(placeholder)
        .input_label(placeholder)
        .previous_label(prev_label)
        .next_label(next_label)
        .close_label(close_label)
        .key("file-search-bar")
        .input_key("file-search-input")
        .status_key("file-search-count")
        .previous_key("file-search-prev")
        .next_key("file-search-next")
        .close_key("file-search-close")
        .close_skin_with(move |skin| {
            skin.hover(danger_hover)
                .pressed(danger_press)
                .icon_hover(danger_ink)
                .icon_pressed(danger_ink)
        })
        .on_edit(move |s: &mut S| edit(s))
        .on_change(move |s: &mut S, tx| on_change(s, tx))
        .on_step(move |s: &mut S, forward, tx| {
            if forward {
                on_next(s, tx);
            } else {
                on_prev(s, tx);
            }
        })
        .on_enter(move |s: &mut S, forward, tx| {
            if !tx.key_repeat() {
                if forward {
                    enter_next(s, tx);
                } else {
                    enter_prev(s, tx);
                }
            }
            true
        })
        .on_close(on_close);
    if !query.text.is_empty() {
        bar = bar.input_trailing(
            close_button(CloseKind::Clear, clear_label, move |s: &mut S, tx| {
                *clear_edit(s) = TextEdit::new("");
                clear_change(s, tx);
                tx.focus("file-search-input", tx.focus_visible());
            })
            .key("file-search-input-clear"),
        );
    }
    let edge = if k.forced.is_some() {
        k.c.text_base
    } else {
        t.color("border-divider")
    };
    bar.build(&k)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, border, 0.0], edge)
        .border_layout()
}
pub fn wrap_button<S: 'static>(
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = crate::layout::dark();
    header_icon_button(dark, IconButton::toggle(&WRAP, label, active))
        .on_press_tx(press)
        .build_for(dark)
}
