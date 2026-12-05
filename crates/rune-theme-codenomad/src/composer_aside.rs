//! Ephemeral `/btw` side-question floating overlay window,
//! matching `PromptAsideWindow.tsx`, `DismissibleWindow`, and `styles/components/session-aside.css`.
use crate::{
    Space,
    composer::icons,
    field_kit,
    floating_window::{self, FloatingWindow, WindowDrag},
    form_controls, kit,
    layout::{self, Layout},
    tokens, window_control,
};
use rune::{El, KeyEvent, ScrollSpec, TextStyle, Tx, col, edit::TextEdit, row, text};
use std::rc::Rc;

type Action<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

pub struct Props<'a> {
    pub title: &'a str,
    pub description: &'a str,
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
    pub has_answer: bool,
    pub copy_failed: bool,
    pub viewport: [f32; 2],
    pub rtl: bool,
}

fn button_key<S: 'static>(
    action: Action<S>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    crate::primitives::enter_or_space_action(action)
}

fn label_style() -> TextStyle {
    crate::primitives::secondary_label_style()
}

fn title_style() -> TextStyle {
    crate::primitives::secondary_title_style()
}

fn divider() -> El {
    crate::primitives::horizontal_divider()
}

fn window_action<S: 'static>(
    key: &'static str,
    label: &str,
    help: Option<String>,
    disabled: bool,
    icon: Option<&'static rune::Icon>,
    press: Action<S>,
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
            .on_key(button_key(press));
    }
    btn.focus_ring(1.0, -1.0, kit.c.border_focus)
}

#[allow(clippy::too_many_arguments)]
pub fn overlay<S: 'static>(
    props: Props<'_>,
    answer_content: Option<El>,
    floating: &FloatingWindow,
    on_drag: impl Fn(&mut S, WindowDrag, &mut Tx) + 'static,
    on_edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    on_question_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_escape: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_ask: impl Fn(&mut S, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_copy: impl Fn(&mut S, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let field = &*field_kit(dark);
    let close_rc: Action<S> = Rc::new(on_close);
    let close_click = close_rc.clone();
    let mut close_btn = window_control::close_button(dark, false);
    if layout::touch_controls() {
        let size = t.length(crate::Length::TouchTarget).px();
        close_btn = close_btn.w(size).h(size);
    }
    let close_btn = close_btn
        .key("composer-btw-close")
        .role("button")
        .label(props.close_label)
        .help(props.close_label)
        .focusable(true)
        .hover(t.color("surface-interactive-hover"))
        .on_press_tx(move |s, tx| close_click(s, tx))
        .on_key(button_key(close_rc));

    let drag_title = floating_window::drag_surface(
        row()
            .key("composer-btw-drag")
            .grow(1.0)
            .min_w(0.0)
            .min_h(28.0)
            .center_y()
            .child(
                text(props.title)
                    .key("composer-btw-title")
                    .font(title_style())
                    .color(t.color("text-primary"))
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            ),
        on_drag,
    );

    let header = row()
        .key("composer-btw-header")
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .center_y()
        .separate(Space::Sm)
        .child(drag_title)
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
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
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

    if props.has_answer
        && let Some(rendered) = answer_content
    {
        body = body.child(divider()).child(
            col()
                .key("composer-btw-answer")
                .role("region")
                .label(props.answer_label)
                .focusable(true)
                .focus_ring(1.0, -1.0, k.c.border_focus)
                .w_full()
                .min_w(0.0)
                .pt(t.space(Space::Md).px())
                .child(rendered),
        );
    }

    let margin = t.space(Space::Md).px();
    let viewport_w = if props.viewport[0].is_finite() && props.viewport[0] > 0.0 {
        props.viewport[0]
    } else {
        960.0
    };
    let viewport_h = if props.viewport[1].is_finite() && props.viewport[1] > 0.0 {
        props.viewport[1]
    } else {
        720.0
    };
    let max_width = 36.0 * t.number("font-size-base").px();
    let width = max_width.min((viewport_w - 2.0 * margin).max(0.0));
    let default_top = (viewport_h * 0.15).round().max(margin);
    let default_left = if props.rtl {
        margin
    } else {
        (viewport_w - width - margin).max(margin)
    };
    let [left, top] = floating.pin_in(
        [default_left, default_top],
        [viewport_w, viewport_h],
        width,
        margin,
    );
    let max_height = (viewport_h * 0.75)
        .round()
        .min((viewport_h - 2.0 * margin).max(0.0));

    let dialog_description = if props.description.trim().is_empty() {
        props.title.to_owned()
    } else {
        props.description.to_owned()
    };
    let mut panel = floating
        .track_frame::<S>(
            col()
                .key("composer-btw-window")
                .role("dialog")
                .label(props.title)
                .description(dialog_description)
                .w(width)
                .max_w(width)
                .max_h(max_height)
                .min_w(0.0)
                .min_h(0.0)
                .shrink()
                .fill(t.color("surface-overlay"))
                .border(1.0, t.color("border-base"))
                .on_press(|_: &mut S| {})
                .on_key_preview(on_escape),
        )
        .child(header)
        .child(divider())
        .child(body);

    if props.has_answer {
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
        ));
        panel = panel.child(divider()).child(footer);
    }

    let elevated = k.elevate(panel, &k.elevation.floating);
    layer.push(elevated.pin(Some(left), Some(top), None, None).unmirrored());
}
