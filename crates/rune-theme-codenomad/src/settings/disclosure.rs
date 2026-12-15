use super::{memory_badge, server_action_icon_button, setting_label_style};
use crate::{
    Space, TextRole,
    chip::{Chip, ChipTone},
    kit,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, el, row, text};
use rune_kit::{Collapsible, ControlSize};

/// Compact muted pill tag for profile badges (`Ouvert`, `Suivant`).
pub fn profile_tag(label: &str, accent: bool) -> El {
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
    if info.is_none() {
        let owned_label = label.to_owned();
        let owned_count = count.map(str::to_owned);
        return collapsible_with(
            label,
            trigger_label.as_deref(),
            trailing,
            open,
            body,
            toggle,
            move || {
                let mut inner = row()
                    .shrink()
                    .min_w(0.0)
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
        );
    }
    let mut trigger_inner = summary(label, open).a11y_hidden();
    if let Some(count) = count {
        trigger_inner = trigger_inner.child(
            text(count)
                .text_role(TextRole::Small)
                .color(tokens(layout::dark()).color("text-muted")),
        );
    }
    disclosure_group(
        trigger_label.as_deref().unwrap_or(label),
        open,
        trigger_inner,
        body,
        toggle,
        |header, trigger| {
            header
                .justify_between()
                .separate(Space::Sm)
                .child(
                    row()
                        .center_y()
                        .shrink()
                        .min_w(0.0)
                        .separate(Space::Xs)
                        .child(trigger)
                        .children(info),
                )
                .children(trailing)
        },
    )
}

fn summary_label(label: &str) -> El {
    let t = tokens(layout::dark());
    text(label)
        .text_role(TextRole::Label)
        .color(t.color("text-secondary"))
        .shrink()
        .wrap()
}

fn collapsible_with<S: 'static>(
    visible_label: &str,
    a11y_label: Option<&str>,
    trailing: Option<El>,
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
    title: impl FnOnce() -> El + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = &*kit(dark);
    let mut c = Collapsible::new(visible_label, open)
        .control_size(ControlSize::Regular)
        .arrow_start()
        .arrow_always()
        .arrow_size(13.0)
        .grow_header()
        .title_with(move |_, _| title())
        .child(
            col()
                .full_width()
                .min_w(0.0)
                .pt(t.space(Space::Sm).px())
                .child(body),
        )
        .on_toggle(toggle);
    if let Some(label) = a11y_label {
        c = c.a11y_label(label);
    }
    if let Some(trailing) = trailing {
        c = c.trailing(trailing);
    }
    c.build(k)
}

fn summary(label: &str, open: bool) -> El {
    let t = tokens(layout::dark());
    let arrow = crate::disclosure::chevron_rtl(open, 13.0).color(t.color("text-muted"));
    row()
        .shrink()
        .min_w(0.0)
        .center_y()
        .separate(Space::Xs)
        .child(el().size(16.0, 16.0).center().child(arrow))
        .child(summary_label(label))
}

// Keep inline info controls adjacent to the trigger title rather than right-aligned
// in Collapsible::trailing.
fn disclosure_group<S: 'static>(
    label: &str,
    open: bool,
    inner: El,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
    header: impl FnOnce(El, El) -> El,
) -> El {
    let trigger = row()
        .shrink()
        .min_w(0.0)
        .min_h(28.0)
        .center_y()
        .child(inner);
    let (trigger, content) = crate::disclosure::Disclosure::new(open)
        .key("settings")
        .trigger_key("trigger")
        .content_key("content")
        .label(label)
        .focus_ring(crate::disclosure::FocusRing::Outset)
        .trigger(trigger)
        .content_with(|| col().full_width().min_w(0.0).child(body))
        .on_toggle(toggle)
        .build_parts();
    let bar = row().key("header").full_width().min_w(0.0).center_y();
    col()
        .role("group")
        .full_width()
        .min_w(0.0)
        .separate(Space::Sm)
        .motion(rune::Spring::NONE)
        .child(header(bar, trigger))
        .children(content)
}
