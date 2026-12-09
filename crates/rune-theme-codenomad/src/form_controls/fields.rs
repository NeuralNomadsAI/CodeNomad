use super::{
    contrast::{composite_linear, contrasting_color, surface_text_color},
    non_empty,
};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, col, row, text};

pub const FORM_FOCUS_ANCHOR: &str = "form-header";

pub fn form_title(title: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-base").px();
    let style = rune::TextStyle::new(size, t.number("font-weight-semibold").px())
        .lh(size * t.number("line-height-tight").px());
    text(title)
        .font(style)
        .color(surface_text_color(t, &["text-primary", "text-secondary"]))
        .wrap_anywhere()
}

pub fn form_header(eyebrow: &str, title: &str, required: bool) -> El {
    let t = tokens(layout::dark());
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let focus_color = contrasting_color(
        t,
        &[
            "focus-ring-color",
            "accent-primary",
            "text-primary",
            "text-secondary",
        ],
        &[base],
        3.0,
    );
    let eyebrow_color = surface_text_color(t, &["text-secondary", "text-primary"]);
    let label = if title.trim().is_empty() {
        eyebrow
    } else {
        title.trim()
    };
    let title_el = if required {
        let marker_color =
            surface_text_color(t, &["status-error", "accent-primary", "text-primary"]);
        row()
            .w_full()
            .gap(t.space(Space::Xxs).px())
            .items_start()
            .child(form_title(title).key("form-title").shrink().min_w(0.0))
            .child(
                text("*")
                    .key("required-marker")
                    .color(marker_color)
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
        .focus_ring(2.0, -2.0, focus_color)
        .focus_ring_radius(0.0);
    if !eyebrow.trim().is_empty() {
        header = header.child(
            text(eyebrow)
                .key("form-eyebrow")
                .text_role(TextRole::Small)
                .color(eyebrow_color)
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
    let t = tokens(layout::dark());
    crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Error, message)
        .key(key)
        .text_role(TextRole::Label)
        .color(surface_text_color(
            t,
            &["status-error", "text-primary", "text-secondary"],
        ))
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
    let title_color = surface_text_color(t, &["text-secondary", "text-primary"]);
    if !required {
        return text(title)
            .text_role(TextRole::Small)
            .color(title_color)
            .wrap_anywhere();
    }
    let marker_color = surface_text_color(t, &["status-error", "accent-primary", "text-primary"]);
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
                .color(marker_color)
                .a11y_hidden(),
        )
}

pub fn question_prompt(prompt: &str) -> El {
    let t = tokens(layout::dark());
    text(prompt)
        .text_role(TextRole::UiSmall)
        .color(surface_text_color(t, &["text-primary", "text-secondary"]))
        .wrap_anywhere()
}

pub fn field_description(description: &str) -> El {
    let t = tokens(layout::dark());
    text(description)
        .text_role(TextRole::Small)
        .color(surface_text_color(t, &["text-secondary", "text-primary"]))
        .wrap_anywhere()
}
