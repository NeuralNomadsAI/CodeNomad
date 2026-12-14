use super::{
    Offer, TRASH_2, compact_ghost_button, compact_ghost_danger_button,
    customize::{
        FILE_ARCHIVE, customize_action, customize_font, customize_paragraph, customize_text,
    },
};
use crate::{
    Length, Space,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, enter_action},
    tokens,
};
use rune::{El, Icon, TextStyle, Tx, col, row, text};
use std::rc::Rc;

fn toolbar_ghost_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut button = IconButton::action(glyph, label)
        .profile(IconButtonProfile::Toolbar)
        .disabled(disabled)
        .on_press_tx(press);
    if layout::touch_controls() {
        button = button.size(tokens(layout::dark()).length(Length::TouchTarget).px() + 2.0);
    }
    button.build()
}

/// The Extensions section's search field with its refresh and install-from-file buttons.
/// `install` is `None` where the host cannot read a package file.
pub fn extension_toolbar<S: 'static>(
    search: El,
    refresh_label: &str,
    refreshing: bool,
    on_refresh: impl Fn(&mut S, &mut Tx) + 'static,
    install: Option<Offer<'_, S>>,
) -> El {
    let t = tokens(layout::dark());
    let mut bar = row()
        .key("panel-extension-search-row")
        .w_full()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .mt(t.space(Space::Sm).px())
        .mb(t.space(Space::Sm).px())
        .child(search.grow(1.0).shrink().min_w(0.0))
        .child(
            toolbar_ghost_button(
                &crate::workspace_tree::icons::REFRESH_CW,
                refresh_label,
                refreshing,
                on_refresh,
            )
            .key("panel-extension-refresh"),
        );
    if let Some((label, disabled, press)) = install {
        bar = bar.child(
            toolbar_ghost_button(&FILE_ARCHIVE, label, disabled, move |s, tx| press(s, tx))
                .key("panel-extension-zip"),
        );
    }
    bar
}

/// One extension of the Extensions section: its name and version, then what can be done with
/// it. `install` offers the catalogue's package (or its other version), `remove` an installed one.
pub fn extension_row<S: 'static>(
    id: &str,
    name: &str,
    version: &str,
    details: &str,
    install: Option<Offer<'_, S>>,
    remove: Option<Offer<'_, S>>,
    below: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let mut actions = row().items_center().gap(t.space(Space::Sm).px());
    if let Some((label, disabled, press)) = install {
        actions = actions.child(
            compact_ghost_button(
                &crate::attachment::DOWNLOAD,
                label,
                disabled,
                move |s, tx| press(s, tx),
            )
            .key("install"),
        );
    }
    if let Some((label, disabled, press)) = remove {
        actions = actions.child(
            compact_ghost_danger_button(&TRASH_2, label, disabled, move |s, tx| press(s, tx))
                .key("remove"),
        );
    }
    let title = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .help(details)
        .child(customize_text(name))
        .child(
            text(version)
                .font(TextStyle::new(
                    t.number("font-size-xs").px(),
                    t.number("font-weight-regular").px(),
                ))
                .color(t.color("text-muted")),
        );
    col()
        .key(format!("panel-extension-{id}"))
        .w_full()
        .role("group")
        .label(name)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(
            row()
                .w_full()
                .min_h(28.0)
                .items_center()
                .gap(t.space(Space::Xs).px())
                .child(title)
                .child(actions),
        )
        .children(below)
}

/// A line of the Extensions section that reports its state: `alert` for a failure.
pub fn extension_note(key: &str, message: &str, alert: bool) -> El {
    let t = tokens(layout::dark());
    let tone = if alert {
        crate::feedback::FeedbackTone::Error
    } else {
        crate::feedback::FeedbackTone::Neutral
    };
    crate::feedback::Feedback::inline(tone, message)
        .key(key)
        .color(t.color(if alert { "text-primary" } else { "text-muted" }))
        .my(Space::Sm)
        .build()
}

/// The question an installed extension's removal asks, inside its row.
pub fn extension_removal<S: 'static>(
    message: &str,
    confirm_label: &str,
    cancel_label: &str,
    busy: bool,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    col()
        .key("removal")
        .w_full()
        .py(sm)
        .gap(sm)
        .child(customize_paragraph(message, "text-primary"))
        .child(crate::button::confirm_footer(
            customize_action("cancel", cancel_label, busy, on_cancel),
            crate::button::Button::danger(confirm_label)
                .control_size(crate::button::ControlSize::Small)
                .disabled(busy)
                .key("confirm")
                .on_press_tx(on_confirm)
                .build(),
        ))
}

/// What an extension asks before it is installed: who made it, each permission it declares,
/// the warning, and the acknowledgement that unlocks the install button. `summary` is a
/// disclosure: open, `details` gives the package's repository and digest under it.
#[allow(clippy::too_many_arguments)]
pub fn extension_review<S: 'static>(
    title: &str,
    summary: &str,
    details: Option<(&str, &str)>,
    on_details: impl Fn(&mut S, &mut Tx) + 'static,
    replacement: Option<&str>,
    permissions_title: &str,
    permissions: &[String],
    warning: &str,
    trust_label: &str,
    trusted: bool,
    confirm_label: &str,
    cancel_label: &str,
    busy: bool,
    on_trust: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    let xs = t.space(Space::Xs).px();
    let details_toggle = Rc::new(on_details);
    let details_press = details_toggle.clone();
    let marker =
        crate::disclosure::chevron_rtl(details.is_some(), 14.0).color(t.color("text-muted"));
    let bullets = permissions.iter().enumerate().map(|(index, permission)| {
        row()
            .key(format!("permission-{index}"))
            .w_full()
            .gap(xs)
            .child(
                text("•")
                    .font(customize_font("font-weight-regular"))
                    .color(t.color("text-primary"))
                    .a11y_hidden(),
            )
            .child(
                customize_paragraph(permission, "text-primary")
                    .grow(1.0)
                    .shrink(),
            )
    });
    col()
        .key("panel-extension-review")
        .w_full()
        .mt(sm)
        .gap(sm)
        .child(
            text(title)
                .font(customize_font("font-weight-semibold"))
                .color(t.color("text-primary"))
                .wrap()
                .w_full()
                .min_w(0.0),
        )
        .child(
            row()
                .key("panel-extension-details")
                .w_full()
                .gap(xs)
                .role("button")
                .label(summary)
                .expanded(details.is_some())
                .focusable(true)
                .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
                .hover(t.color("surface-hover-overlay"))
                .on_press(move |s: &mut S, tx: &mut rune::Tx| details_press(s, tx))
                .on_key(enter_action(details_toggle))
                .child(row().min_h(16.0).items_center().child(marker))
                .child(
                    customize_paragraph(summary, "text-muted")
                        .grow(1.0)
                        .shrink(),
                ),
        )
        .children(details.map(|(repository, digest)| {
            col()
                .key("panel-extension-details-body")
                .w_full()
                .gap(xs)
                .child(customize_paragraph(repository, "text-muted").wrap_anywhere())
                .child(
                    text(digest)
                        .font(TextStyle::new(
                            t.number("font-size-xs").px(),
                            t.number("font-weight-regular").px(),
                        ))
                        .color(t.color("text-muted"))
                        .wrap_anywhere()
                        .w_full()
                        .min_w(0.0),
                )
        }))
        .children(replacement.map(|label| customize_paragraph(label, "text-primary")))
        .child(customize_paragraph(permissions_title, "text-primary"))
        .child(col().w_full().gap(xs).pl(xs).children(bullets))
        .child(customize_paragraph(warning, "text-primary"))
        .child(
            crate::selection_controls::Checkbox::new(trust_label, trusted)
                .disabled(busy)
                .primary_label()
                .wrapping_label()
                .top_aligned()
                .on_toggle_tx(on_trust)
                .build()
                .key("panel-extension-trust"),
        )
        .child(crate::button::confirm_footer(
            customize_action("cancel", cancel_label, busy, on_cancel),
            crate::button::Button::primary(confirm_label)
                .control_size(crate::button::ControlSize::Small)
                .disabled(busy || !trusted)
                .key("confirm")
                .on_press_tx(on_confirm)
                .build(),
        ))
}
