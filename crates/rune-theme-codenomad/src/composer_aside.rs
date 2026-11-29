//! Ephemeral `/btw` side-question floating window anchored above the composer,
//! matching `PromptAsideWindow.tsx` and `styles/components/session-aside.css`.
use crate::{
    Space,
    composer::icons,
    field_kit, form_controls,
    layout::{self, Layout},
    markdown, tokens, window_control,
};
use rune::{
    El, Key, KeyEvent, Mods, ScrollSpec, TextStyle, Tx, col, edit::TextEdit, el, row, text,
};
use std::rc::Rc;

type Action<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

pub struct Props<'a> {
    pub title: &'a str,
    pub close_label: &'a str,
    pub question_label: &'a str,
    pub ask_label: &'a str,
    pub ask_help: String,
    pub loading_label: &'a str,
    pub cancel_label: &'a str,
    pub answer_label: &'a str,
    pub copy_label: &'a str,
    pub copy_failed_label: &'a str,
    pub question: &'a TextEdit,
    pub can_ask: bool,
    pub pending: bool,
    pub error: Option<&'a str>,
    pub answer: &'a str,
    pub copy_failed: bool,
    pub compact: bool,
}

fn button_key<S: 'static>(
    action: Action<S>,
    close: Action<S>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        if event.key == Key::Escape {
            if !tx.key_repeat() {
                close(s, tx);
            }
            return true;
        }
        let activate = event.key == Key::Enter || matches!(&event.key, Key::Text(ch) if ch == " ");
        if activate {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
        false
    }
}

fn label_style() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-regular").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

fn title_style() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-semibold").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

fn divider() -> El {
    let t = tokens(layout::dark());
    el().w_full().h(1.0).fill(t.color("border-divider"))
}

fn window_action<S: 'static>(
    key: &'static str,
    label: &str,
    help: Option<String>,
    disabled: bool,
    icon: Option<&'static rune::Icon>,
    press: Action<S>,
    close: Action<S>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let mut inner = row().center_y().separate(Space::Xs);
    if let Some(glyph) = icon {
        inner = inner.child(
            rune::icon(glyph, 14.0)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .a11y_hidden(),
        );
    }
    inner = inner.child(
        text(label)
            .font(label_style())
            .color(if disabled {
                t.color("text-muted")
            } else {
                t.color("text-primary")
            })
            .a11y_hidden(),
    );
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .min_h(t.length(crate::Length::Control).px())
        .px(t.space(Space::Sm).px())
        .center_y()
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .motion(rune::Spring::NONE)
        .child(inner);
    if let Some(tip) = help {
        btn = btn.help(tip);
    }
    if disabled {
        btn = btn.opacity(t.metric("actionMenuDisabled", "opacity").px());
    } else {
        let click = press.clone();
        btn = btn
            .hover(t.color("surface-interactive-hover"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(button_key(press, close));
    }
    btn.focus_ring(1.0, -1.0, kit.c.border_focus)
}

#[allow(clippy::too_many_arguments)]
pub fn window<S: 'static>(
    props: Props<'_>,
    on_edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    on_question_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_ask: impl Fn(&mut S, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_copy: impl Fn(&mut S, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let field = &*field_kit(dark);
    let close_rc: Action<S> = Rc::new(on_close);
    let close_click = close_rc.clone();
    let close_btn = window_control::close_button(dark, false)
        .key("composer-btw-close")
        .role("button")
        .label(props.close_label)
        .help(props.close_label)
        .focusable(true)
        .hover(t.color("surface-interactive-hover"))
        .on_press_tx(move |s, tx| close_click(s, tx))
        .on_key(button_key(close_rc.clone(), close_rc.clone()));

    let header = row()
        .key("composer-btw-header")
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .center_y()
        .separate(Space::Sm)
        .child(
            text(props.title)
                .key("composer-btw-title")
                .font(title_style())
                .color(t.color("text-primary"))
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(close_btn);

    let question_field = layout::textarea(props.question)
        .label(props.question_label)
        .disabled(props.pending)
        .auto_grow(3, 6)
        .on_edit(on_edit)
        .on_key(on_question_key)
        .build(field)
        .key("composer-btw-question");

    let actions = if props.pending {
        row()
            .key("composer-btw-actions")
            .w_full()
            .justify_end()
            .center_y()
            .separate(Space::Sm)
            .child(
                text(props.loading_label)
                    .key("composer-btw-loading")
                    .role("status")
                    .font(label_style())
                    .color(t.color("text-muted")),
            )
            .child(window_action(
                "composer-btw-cancel",
                props.cancel_label,
                None,
                false,
                None,
                Rc::new(on_cancel),
                close_rc.clone(),
            ))
    } else {
        row()
            .key("composer-btw-actions")
            .w_full()
            .justify_end()
            .center_y()
            .separate(Space::Sm)
            .child(window_action(
                "composer-btw-ask",
                props.ask_label,
                Some(props.ask_help),
                !props.can_ask,
                None,
                Rc::new(on_ask),
                close_rc.clone(),
            ))
    };

    let mut body = col()
        .key("composer-btw-body")
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .shrink()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .separate(Space::Sm)
        .child(
            text(props.question_label)
                .font(label_style())
                .color(t.color("text-secondary")),
        )
        .child(question_field)
        .child(actions);

    if let Some(error) = props.error {
        body = body.child(form_controls::field_error("composer-btw-error", error));
    }

    let has_answer = !props.answer.is_empty();
    if has_answer {
        let rendered = markdown::prose::<S>(
            props.answer,
            false,
            false,
            true,
            None,
            |_, _, _| {},
            |_, _, _, _| {},
            |_| None,
            |_, _| false,
            |el, _| el,
            |el, _| el,
        );
        let max_answer_h = if props.compact { 160.0 } else { 240.0 };
        body = body.child(divider()).child(
            col()
                .key("composer-btw-answer")
                .role("region")
                .label(props.answer_label)
                .w_full()
                .min_w(0.0)
                .min_h(0.0)
                .max_h(max_answer_h)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rendered),
        );
    }

    let max_width = 36.0 * t.number("font-size-base").px();
    let mut panel = col()
        .key("composer-btw-window")
        .role("dialog")
        .label(props.title)
        .w_full()
        .max_w(max_width)
        .min_w(0.0)
        .min_h(0.0)
        .shrink()
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .child(header)
        .child(divider())
        .child(body);

    if has_answer {
        let mut footer = row()
            .key("composer-btw-footer")
            .w_full()
            .min_w(0.0)
            .px(t.space(Space::Md).px())
            .py(t.space(Space::Sm).px())
            .justify_end()
            .center_y()
            .separate(Space::Sm);
        if props.copy_failed {
            footer = footer.child(form_controls::field_error(
                "composer-btw-copy-error",
                props.copy_failed_label,
            ));
        }
        footer = footer.child(window_action(
            "composer-btw-copy",
            props.copy_label,
            None,
            false,
            Some(&icons::COPY),
            Rc::new(on_copy),
            close_rc,
        ));
        panel = panel.child(divider()).child(footer);
    }

    let pad_x = t
        .space(if props.compact { Space::Sm } else { Space::Md })
        .px();
    col()
        .key("composer-btw-anchor")
        .w_full()
        .min_w(0.0)
        .px(pad_x)
        .pt(t.space(Space::Xs).px())
        .pb(t.space(Space::Xs).px())
        .items_end()
        .child(panel)
}

pub fn stack_above_composer(aside: Option<El>, composer: El) -> El {
    match aside {
        Some(window) => col()
            .key("composer-with-aside")
            .w_full()
            .min_w(0.0)
            .child(window)
            .child(composer),
        None => composer,
    }
}
