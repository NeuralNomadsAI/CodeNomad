use super::{memory_badge, server_action_icon_button, setting_label_style};
use crate::{
    Length, Space, TextRole,
    chip::{Chip, ChipTone},
    disclosure::{DisclosureHeader, chevron_rtl},
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, row, text};

/// Compact muted pill tag for profile badges (`Ouvert`, `Suivant`).
fn profile_tag(label: &str, accent: bool) -> El {
    Chip::new(label)
        .tone(if accent {
            ChipTone::AccentInset
        } else {
            ChipTone::InsetBordered
        })
        .padding(6.0, 1.0)
        .text_role(TextRole::Small)
        .build()
}

/// Disclosure whose accessible name differs from its visible summary (e.g. `sr-only` "Entries "
/// prefix in memory) and renders trailing pill badges next to the count.
pub fn disclosure_with_badges<S: 'static>(
    a11y_label: &str,
    visible_label: &str,
    badges: &[(&str, bool)],
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let owned_label = visible_label.to_owned();
    let owned_badges: Vec<(String, bool)> = badges
        .iter()
        .map(|&(label, warning)| (label.to_owned(), warning))
        .collect();
    collapsible_with(
        visible_label,
        Some(a11y_label),
        None,
        None,
        open,
        body,
        toggle,
        move || {
            let mut title = row()
                .shrink()
                .min_w(0.0)
                .flex_wrap()
                .center_y()
                .separate(Space::Sm)
                .child(summary_label(&owned_label));
            if !owned_badges.is_empty() {
                let mut badge_group = row()
                    .shrink()
                    .min_w(0.0)
                    .flex_wrap()
                    .center_y()
                    .separate(Space::Xs);
                for (badge_label, warning) in &owned_badges {
                    badge_group = badge_group.child(memory_badge(badge_label, *warning));
                }
                title = title.child(badge_group);
            }
            title
        },
    )
}

/// Radio entry row for desktop data profile management under Startup State.
#[allow(clippy::too_many_arguments)]
pub fn profile_entry_row<S: 'static>(
    row_key: String,
    label: &str,
    details: &str,
    tag: Option<(&str, bool)>,
    selected: bool,
    disabled: bool,
    on_select: impl Fn(&mut S) + 'static,
    remove: Option<(String, String, bool, impl Fn(&mut S) + 'static)>,
) -> El {
    let t = tokens(layout::dark());
    let title_line = row()
        .center_y()
        .flex_wrap()
        .separate(Space::Xs)
        .child(
            text(label)
                .font(setting_label_style())
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .content_direction()
                .shrink()
                .wrap()
                .a11y_hidden(),
        )
        .children(tag.map(|(tag_label, is_accent)| profile_tag(tag_label, is_accent)));
    let body = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(title_line)
        .child(
            text(details)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap()
                .a11y_hidden(),
        );
    let choice =
        crate::selection_controls::Radio::custom_content(row_key.clone(), label, selected, body)
            .key(row_key)
            .description(details)
            .disabled(disabled)
            .on_select(on_select)
            .build();
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Xs)
        .child(choice);
    if let Some((rm_key, rm_label, rm_disabled, on_remove)) = remove {
        line = line.child(
            server_action_icon_button("trash-2", &rm_label, rm_disabled, on_remove).key(rm_key),
        );
    }
    line
}

pub fn disclosure<S: 'static>(
    label: &str,
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    disclosure_with_meta(label, None, None, None, open, body, toggle)
}

/// Disclosure with a muted summary, optional count, info tip, and
/// trailing badge (e.g. "Server setting").
#[allow(clippy::too_many_arguments)]
pub fn disclosure_with_meta<S: 'static>(
    label: &str,
    count: Option<&str>,
    info: Option<El>,
    trailing: Option<El>,
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let trigger_label = count.map(|count| format!("{label} {count}"));
    let owned_label = label.to_owned();
    let owned_count = count.map(str::to_owned);
    collapsible_with(
        label,
        trigger_label.as_deref(),
        info,
        trailing,
        open,
        body,
        toggle,
        move || {
            let mut inner = row()
                .shrink()
                .min_w(0.0)
                .flex_wrap()
                .center_y()
                .separate(Space::Xs)
                .child(summary_label(&owned_label));
            if let Some(count) = owned_count {
                inner = inner.child(
                    text(count)
                        .text_role(TextRole::Small)
                        .color(tokens(layout::dark()).color("text-muted")),
                );
            }
            inner
        },
    )
}

fn summary_label(label: &str) -> El {
    let t = tokens(layout::dark());
    text(label)
        .text_role(TextRole::Label)
        .color(t.color("text-secondary"))
        .shrink()
        .min_w(0.0)
        .wrap()
}

#[allow(clippy::too_many_arguments)]
fn collapsible_with<S: 'static>(
    visible_label: &str,
    a11y_label: Option<&str>,
    inline_trailing: Option<El>,
    trailing: Option<El>,
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
    title: impl FnOnce() -> El + 'static,
) -> El {
    let t = tokens(layout::dark());
    let min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        t.length(Length::Control).px()
    };
    let label = a11y_label
        .filter(|label| !label.trim().is_empty())
        .unwrap_or(visible_label);
    let chev = chevron_rtl(open, t.length(Length::Icon).px()).color(t.color("text-secondary"));
    let header = DisclosureHeader::new(open)
        .key("trigger")
        .label(label)
        .min_h(min_h)
        .py(t.space(Space::Xs).px())
        .row_gap(t.space(Space::Xs).px())
        .chevron(chev)
        .child(title().a11y_hidden())
        .maybe_inline_trailing(inline_trailing)
        .maybe_trailing(trailing)
        .on_toggle(toggle)
        .build();
    let mut root = col().role("group").full_width().min_w(0.0).child(header);
    if open {
        root = root.child(
            col()
                .full_width()
                .min_w(0.0)
                .pt(t.space(Space::Sm).px())
                .child(body),
        );
    }
    root
}
