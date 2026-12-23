use super::icons;
use crate::{
    Length, Space,
    icon_button::IconButton,
    layout::{self, Layout},
    tokens,
};
use rune::{El, TextStyle, Tx, col, el, row, text};

/// Full-width composer container with `--surface-field` background and a single 1 px top hairline
/// on the container edge so attachments or permission banners above the editor stay below
/// the resting hairline directly under the overlaid resize handle.
pub fn container_base(label: &str) -> El {
    let t = tokens(layout::dark());
    col()
        .key("session-composer")
        .role("group")
        .label(label)
        .w_full()
        .fill(t.color("surface-field"))
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout()
}

/// Fine keyboard/assistive step in points for the composer top resize handle.
const COMPOSER_RESIZE_STEP: f32 = 24.0;

/// Overlaid zero-flow-height horizontal resize handle along the top edge of the composer
/// (matching Solid `prompt-input.css` `.prompt-resize-handle`):
/// - At rest: transparent (zero flow height, single composer top hairline).
/// - On hover or drag: full-width 4 px `--accent-primary` bar (`inset-inline: 0`).
pub fn resize_handle<S: 'static>(
    title: &str,
    disabled: bool,
    resizing: bool,
    current: f32,
    min: f32,
    max: f32,
    on_resize: impl Fn(&mut S, crate::shell::Resize, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let mut bar = el()
        .key("composer-resize-bar")
        .w_full()
        .h(4.0)
        .fill(t.color("accent-primary"))
        .a11y_hidden();
    bar = if disabled {
        bar.opacity(0.0)
    } else {
        bar.group_opacity(if resizing { 1.0 } else { 0.0 }, 1.0)
    };
    let base = col()
        .absolute(0.0, -5.0)
        .w_full()
        .h(9.0)
        .justify_center()
        .hover_group()
        .motion(rune::Spring::NONE)
        .child(bar)
        .focus_ring(1.0, -1.0, kit.c.border_focus);
    crate::shell::splitter::attach_splitter(
        base,
        crate::shell::splitter::SplitterSpec {
            key: "composer-resize-handle",
            label: title,
            help: Some(title),
            axis: crate::shell::splitter::SplitterAxis::Vertical,
            direction: rune_kit::headless::split_drag::DragDirection::Reversed,
            value: current,
            min,
            max,
            fine_step: COMPOSER_RESIZE_STEP,
            coarse_step: COMPOSER_RESIZE_STEP * crate::shell::splitter::COARSE_STEP_MULTIPLIER,
            disabled,
            touch_drags_at_once: false,
        },
        on_resize,
    )
}

/// Wrapped attachments bar placed above the text input field.
pub fn attachments_bar() -> El {
    let t = tokens(layout::dark());
    row()
        .key("composer-attachments")
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Xs)
}

pub fn attachments_section(bar: El) -> El {
    col()
        .key("composer-attachments-section")
        .w_full()
        .child(bar)
        .child(crate::primitives::horizontal_divider())
}

/// Bordered writing-area wrapper around the prompt editor matching Solid's compact ~104 px
/// input field height, 1 px edge border, and blue focus border.
pub fn editor_slot_focusable<S: 'static>(
    editor: El,
    focused: bool,
    shell_mode: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let border_color = if shell_mode {
        t.color("status-success-ring")
    } else if focused {
        t.color("accent-primary")
    } else {
        t.color("border-base")
    };
    let mut slot = col()
        .key("composer-editor-slot")
        .w_full()
        .content_direction()
        .motion(rune::Spring::NONE)
        .on_press(on_press)
        .role("none")
        .child(editor);
    if shell_mode || focused {
        slot = slot.border(1.0, border_color).border_layout();
    } else {
        // Container supplies the single resting top hairline.
        slot = slot
            .border_sides([0.0, 1.0, 1.0, 1.0], border_color)
            .border_layout();
    }
    slot
}

fn window_icon_dimensions(t: &crate::Tokens) -> (f32, f32) {
    if layout::touch_controls() {
        let side = t.length(Length::TouchTarget).px();
        (side, side)
    } else {
        (
            t.metric("windowIcon", "width").px(),
            t.metric("windowIcon", "height").px(),
        )
    }
}

/// Pasted-text chip action restoring the text into the editor.
pub fn expand_icon_button<S: 'static>(
    key: impl Into<String>,
    label: &str,
    help: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (w, h) = window_icon_dimensions(t);
    IconButton::action(&icons::EXPAND, label)
        .key(key)
        .help(help)
        .dimensions(w, h)
        .icon_size(t.number("font-size-xs").px())
        .on_press_tx(press)
        .build()
}

/// Vertically centered pair of inline icon actions inside an attachment chip.
pub fn chip_actions(first: El, second: El) -> El {
    row().center_y().child(first).child(second)
}

/// Compact stably keyed wrapper for inline notices and validation errors.
pub fn notice_slot(key: &'static str, content: El) -> El {
    let t = tokens(layout::dark());
    col()
        .key(key)
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .child(content)
}

/// Dismissable inline notice slot pairing a validation/error alert with an accessible close button.
pub fn dismissible_notice_slot<S: 'static>(
    key: &'static str,
    content: El,
    dismiss_key: &'static str,
    dismiss_label: &str,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    notice_action_slot(
        key,
        content,
        crate::window_control::close_button(
            crate::window_control::CloseKind::Dismiss,
            dismiss_label,
            on_dismiss,
        )
        .key(dismiss_key),
    )
}

pub fn notice_action_slot(key: &'static str, content: El, action: El) -> El {
    notice_slot(
        key,
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .separate(Space::Xs)
            .child(content.grow(1.0).shrink().min_w(0.0))
            .child(action),
    )
}

/// The words heard so far by a running dictation, on one line whose start gives way to the
/// latest of them.
pub fn dictation_heard(words: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .key("composer-dictation-heard")
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .child(
            text(words)
                .font(TextStyle::new(
                    t.number("font-size-sm").px(),
                    t.number("font-weight-regular").px(),
                ))
                .color(t.color("text-muted"))
                .dir(rune::Direction::Auto)
                .truncate_head()
                .shrink()
                .min_w(0.0),
        )
}

/// Terse dictation recovery banner matching Legacy `DictationNotice.tsx` (`.composer-notice`):
/// inset surface, 1px base border, 3px warning left accent, status label, bounded preview,
/// and Insert / Discard actions.
#[allow(clippy::too_many_arguments)]
pub fn dictation_recovery_banner<S: 'static>(
    status_label: &str,
    preview: &str,
    insert_label: &str,
    insert_help: Option<&str>,
    can_insert: bool,
    discard_label: &str,
    on_insert: impl Fn(&mut S, &mut Tx) + 'static,
    on_discard: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let title_style = TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-medium").px(),
    );
    let preview_style = TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-regular").px(),
    );
    let mut insert_btn = crate::button::Button::secondary(insert_label)
        .disabled(!can_insert)
        .focusable_when_disabled(!can_insert && insert_help.is_some())
        .on_press_tx(on_insert)
        .build()
        .key("composer-dictation-recovery-insert");
    if let Some(help) = insert_help {
        insert_btn = insert_btn.description(help).help(help);
    }
    let discard_btn = layout::button_tx(discard_label, false, on_discard)
        .key("composer-dictation-recovery-discard");
    crate::card::Card::inset()
        .key("composer-dictation-recovery")
        .pad_style(crate::card::CardPadding::None)
        .no_gap()
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .flex_wrap()
                .gap(t.space(Space::Sm).px())
                .px(t.space(Space::Md).px())
                .py(t.space(Space::Xs).px())
                .border_sides([0.0, 0.0, 0.0, 3.0], t.color("status-warning"))
                .border_layout()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(t.space(Space::Xxs).px())
                        .child(
                            text(status_label)
                                .font(title_style)
                                .color(t.color("text-primary"))
                                .role("status"),
                        )
                        .child(
                            text(preview)
                                .font(preview_style)
                                .color(t.color("text-secondary"))
                                .wrap_anywhere(),
                        ),
                )
                .child(
                    row()
                        .center_y()
                        .gap(t.space(Space::Xs).px())
                        .child(insert_btn)
                        .child(discard_btn),
                ),
        )
        .build()
}
