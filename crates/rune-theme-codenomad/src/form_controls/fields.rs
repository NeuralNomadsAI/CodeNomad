use super::non_empty;
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, row, text};

pub const FORM_FOCUS_ANCHOR: &str = "form-header";

pub fn form_title(title: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-base").px();
    let style = rune::TextStyle::new(size, t.number("font-weight-semibold").px())
        .lh(size * t.number("line-height-tight").px());
    text(title)
        .font(style)
        .color(t.color("text-primary"))
        .wrap_anywhere()
}

pub fn form_header(eyebrow: &str, title: &str, required: bool) -> El {
    let t = tokens(layout::dark());
    let label = if title.trim().is_empty() {
        eyebrow
    } else {
        title.trim()
    };
    let title_el = if required {
        row()
            .w_full()
            .gap(t.space(Space::Xxs).px())
            .items_start()
            .child(form_title(title).key("form-title").shrink().min_w(0.0))
            .child(
                text("*")
                    .key("required-marker")
                    .color(t.color("status-error"))
                    .a11y_hidden(),
            )
    } else {
        form_title(title).key("form-title")
    };
    let mut header = col()
        .key(FORM_FOCUS_ANCHOR)
        .w_full()
        .gap(t.space(Space::Xs).px())
        .label(label)
        .focusable(true)
        .keyboard_focus_only()
        .tab_index(-1)
        .focus_ring(2.0, -2.0, t.color("focus-ring-color"))
        .focus_ring_radius(0.0);
    if !eyebrow.trim().is_empty() {
        header = header.child(
            text(eyebrow)
                .key("form-eyebrow")
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        );
    }
    if !title.trim().is_empty() {
        header = header.child(title_el);
    }
    header
}

pub fn form_error(message: &str) -> El {
    field_error("form-unsupported", message)
}

pub fn field_error(key: &str, message: &str) -> El {
    crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Error, message)
        .key(key)
        .text_role(TextRole::Label)
        .wrap_anywhere()
        .build()
}

pub fn field_container(
    key: &str,
    label: &str,
    description: Option<&str>,
    as_group: bool,
    children: Vec<El>,
) -> El {
    let t = tokens(layout::dark());
    let mut container = col()
        .key(key.to_string())
        .w_full()
        .gap(t.space(Space::Xs).px());
    if as_group {
        container = container.role("group").label(label);
        if let Some(desc) = non_empty(description) {
            container = container.description(desc);
        }
    }
    container.children(children)
}

pub fn field_heading(title: &str, required: bool) -> El {
    let t = tokens(layout::dark());
    let title_color = t.color("text-secondary");
    if !required {
        return text(title)
            .text_role(TextRole::Small)
            .color(title_color)
            .wrap_anywhere();
    }
    row()
        .w_full()
        .gap(t.space(Space::Xxs).px())
        .items_start()
        .child(
            text(title)
                .key("heading-text")
                .shrink()
                .min_w(0.0)
                .text_role(TextRole::Small)
                .color(title_color)
                .wrap_anywhere(),
        )
        .child(
            text("*")
                .key("required-marker")
                .text_role(TextRole::Small)
                .color(t.color("status-error"))
                .a11y_hidden(),
        )
}

pub fn question_prompt(prompt: &str) -> El {
    let t = tokens(layout::dark());
    text(prompt)
        .text_role(TextRole::UiSmall)
        .color(t.color("text-primary"))
        .wrap_anywhere()
}

pub fn field_description(description: &str) -> El {
    let t = tokens(layout::dark());
    text(description)
        .text_role(TextRole::Small)
        .color(t.color("text-secondary"))
        .wrap_anywhere()
}

/// Labelled form field built on `rune_kit::Field` and CodeNomad's `field_kit`.
///
/// Renders a visible label (hidden from assistive technology so the control's own label is not
/// double-announced) and wraps the control in an accessible `role="group"`.
pub fn labeled_field(label: impl Into<String>, control: El) -> El {
    labeled_field_with(label, control, None, None)
}

/// Labelled form field with optional suffix help text and assertive validation error built on
/// `rune_kit::Field` and CodeNomad's `field_kit`.
///
/// When `error` is non-empty, `rune_kit::Field` replaces `suffix` with the danger-styled error
/// live region (`key("error")`) and appends the message to the inner control's accessible
/// description.
pub fn labeled_field_with(
    label: impl Into<String>,
    control: El,
    suffix: Option<&str>,
    error: Option<&str>,
) -> El {
    let mut field = rune_kit::Field::new().label(label).control(control);
    if let Some(suffix) = non_empty(suffix) {
        field = field.suffix(suffix);
    }
    field
        .error_opt(error)
        .build(&crate::field_kit(layout::dark()))
}
