//! Ephemeral `/btw` side-question floating overlay window,
//! matching `PromptAsideWindow.tsx`, `DismissibleWindow`, and `styles/components/session-aside.css`.
use crate::{
    Space,
    composer::icons,
    field_kit,
    floating_window::{self, FloatingWindow, WindowDrag},
    form_controls, kit,
    layout::{self, Layout},
    tokens,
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
    let mut btn = crate::button::Button::secondary(label)
        .disabled(disabled)
        .key(key)
        .on_press_rc(press);
    if let Some(glyph) = icon {
        btn = btn.icon(glyph).icon_size(14.0);
    }
    if let Some(tip) = help {
        btn = btn.help(tip);
    }
    btn.build()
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
    use crate::window_control::{CloseKind, close_button};
    let close_btn =
        close_button(CloseKind::Window, props.close_label, on_close).key("composer-btw-close");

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

    let header = crate::window_frame::UtilityHeader::custom_heading(drag_title)
        .key("composer-btw-header")
        .surface(crate::window_frame::HeaderSurface::Plain)
        .pad_xy(Space::Md, Space::Sm)
        .close_control(close_btn)
        .build();

    let question_field = layout::textarea(props.question)
        .label(props.question_label)
        .disabled(props.pending)
        .auto_grow(3, 6)
        .scroll_bar_styled(crate::layout::scroll_bar_style())
        .on_edit(on_edit)
        .on_key(on_question_key)
        .build(field)
        .key("composer-btw-question");

    let actions = if props.pending {
        crate::button::modal_footer([
            text(props.loading_label)
                .key("composer-btw-loading")
                .role("status")
                .font(label_style())
                .color(t.color("text-muted")),
            window_action(
                "composer-btw-cancel",
                props.cancel_label,
                None,
                false,
                None,
                Rc::new(on_cancel),
            )
            .focus_return("composer-btw-question"),
        ])
        .key("composer-btw-actions")
    } else {
        crate::button::modal_footer([crate::button::Button::primary(props.ask_label)
            .key("composer-btw-ask")
            .help(props.ask_help)
            .disabled(!props.can_ask)
            .on_press_tx(on_ask)
            .build()])
        .key("composer-btw-actions")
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
            crate::window_frame::WindowFrame::new(props.title)
                .key("composer-btw-window")
                .description(dialog_description)
                .width_px(width)
                .max_width_px(width)
                .max_height_px(max_height)
                .min_height_px(0.0)
                .shrink_content()
                .build_surface()
                .on_press(|_: &mut S| {})
                .on_key_preview(on_escape),
        )
        .child(header)
        .child(divider())
        .child(body.hover_scrollbar());

    if props.has_answer {
        let mut footer_items = Vec::new();
        if props.copy_failed {
            footer_items.push(form_controls::field_error(
                "composer-btw-copy-error",
                props.copy_failed_label,
            ));
        }
        footer_items.push(window_action(
            "composer-btw-copy",
            props.copy_label,
            None,
            false,
            Some(&icons::COPY),
            Rc::new(on_copy),
        ));
        let footer = crate::button::modal_footer(footer_items)
            .key("composer-btw-footer")
            .min_w(0.0)
            .px(t.space(Space::Md).px())
            .py(t.space(Space::Sm).px());
        panel = panel.child(divider()).child(footer);
    }

    let elevated = k.elevate(panel, &k.elevation.floating);
    layer.push(elevated.pin(Some(left), Some(top), None, None).unmirrored());
}
