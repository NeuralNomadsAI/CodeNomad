//! Theme primitives for the unified inline SideCars catalog and Create/Edit form inside Home Browse.
use super::{ARROW_LEFT, GLOBE, PLUS};
use crate::{
    Length, Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    layout::{Layout, dark},
    list_row::{ListRow, RowDivider, RowSelection, row_title, selectable_row_shell},
    tokens,
};
use rune::{El, Icon, Tx, col, icon, row, text};

/// Top navigation header for the inline SideCars catalog inside Browse:
/// compact square Back button (`←`), muted `GLOBE` icon, truncated `SideCars` title,
/// and compact square `+` button on the trailing edge.
#[allow(clippy::too_many_arguments)]
pub fn sidecars_navigation_header<S: 'static>(
    back_key: &str,
    back_label: &str,
    back_disabled: bool,
    on_back: impl Fn(&mut S, &mut Tx) + 'static,
    title: &str,
    add_key: &str,
    add_label: &str,
    add_disabled: bool,
    on_add: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let back = IconButton::action(&ARROW_LEFT, back_label)
        .profile(IconButtonProfile::Window)
        .key(back_key)
        .help(back_label)
        .mirror_in_rtl(true)
        .disabled(back_disabled)
        .activate_on_space(true)
        .on_press_tx(on_back)
        .build();
    let add = IconButton::action(&PLUS, add_label)
        .profile(IconButtonProfile::Window)
        .key(add_key)
        .help(add_label)
        .disabled(add_disabled)
        .activate_on_space(true)
        .on_press_tx(on_add)
        .build();
    row()
        .key("sidecars-navigation")
        .full_width()
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Sm)
        .min_w(0.0)
        .child(back)
        .child(
            icon(&GLOBE, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            crate::list_row::row_title(title, t.text(TextRole::Body), t.color("text-primary"))
                .key("sidecars-navigation-title"),
        )
        .child(add)
}

/// Compact square icon action button for a SideCar catalog row (Edit / Delete).
pub fn sidecar_row_action<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(glyph, label)
        .profile(IconButtonProfile::Window)
        .key(key)
        .help(label)
        .disabled(disabled)
        .activate_on_space(true)
        .on_press_tx(press)
        .build()
}

/// Left-aligned SideCar row in the Browse SideCars catalog, with optional trailing `OPEN` badge
/// and row icon actions kept as sibling buttons so interactive elements never nest.
#[allow(clippy::too_many_arguments)]
pub fn sidecar_browse_row<S: 'static>(
    key: &str,
    name: &str,
    status_label: &str,
    open_badge: Option<El>,
    actions: Vec<El>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let gap = t.space(Space::Sm).px();
    let a11y_label = format!("{name} · {status_label}");
    let has_trailing = open_badge.is_some() || !actions.is_empty();
    let mut primary = ListRow::button(&a11y_label)
        .key(key)
        .selection(if has_trailing {
            RowSelection::Transparent
        } else {
            RowSelection::Menu
        })
        .gap(gap)
        .disabled(disabled)
        .child(
            icon(&GLOBE, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(row_title(
            name,
            t.text(TextRole::Body),
            if disabled {
                t.color("text-muted")
            } else {
                t.color("text-primary")
            },
        ))
        .child(
            text(status_label)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .a11y_hidden(),
        )
        .on_press_tx(press);
    if has_trailing {
        primary = primary.remaining().padding_insets(pad_x, pad_y, gap, pad_y);
    } else {
        primary = primary.padding(pad_x, pad_y);
    }
    let primary_el = primary.build_for(dark_mode);
    if !has_trailing {
        return primary_el;
    }
    let mut line = selectable_row_shell(
        dark_mode,
        false,
        if disabled {
            RowSelection::Transparent
        } else {
            RowSelection::Menu
        },
        RowDivider::None,
        false,
    )
    .key(format!("{key}-row"))
    .pr(t.space(Space::Sm).px())
    .gap(t.space(Space::Xs).px())
    .child(primary_el);
    if let Some(badge) = open_badge {
        line = line.child(badge);
    }
    for action in actions {
        line = line.child(action);
    }
    line
}

/// Stacked label + control row suited to the compact Browse card width.
pub fn sidecar_form_field(label: &str, info: Option<El>, control: El) -> El {
    let t = tokens(dark());
    let mut header = row()
        .full_width()
        .center_y()
        .separate(Space::Xs)
        .min_w(0.0)
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .truncate(),
        );
    if let Some(info) = info {
        header = header.child(info);
    }
    col()
        .full_width()
        .separate(Space::Xs)
        .min_w(0.0)
        .child(header)
        .child(rune::el().full_width().min_w(0.0).child(control))
}

/// Compact Name + Port row (Name grows, Port takes a compact fixed column) so the inline form
/// stays visible inside the Browse card without vertical scrolling on desktop viewports.
pub fn sidecar_name_port_row(name_field: El, port_field: El) -> El {
    row()
        .key("sidecars-form-name-port")
        .full_width()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(rune::el().grow(1.0).shrink().min_w(0.0).child(name_field))
        .child(rune::el().w(96.0).child(port_field))
}

/// Compact wrapping row placing Protocol and Prefix mode side by side when width permits.
pub fn sidecar_options_row(protocol_field: El, prefix_field: El) -> El {
    row()
        .key("sidecars-form-options")
        .full_width()
        .flex_wrap()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(rune::el().shrink().min_w(0.0).child(protocol_field))
        .child(rune::el().grow(1.0).shrink().min_w(0.0).child(prefix_field))
}

/// Compact bordered inline Create/Edit form container inside the Browse SideCars catalog.
pub fn sidecar_form_panel(content: El) -> El {
    let t = tokens(dark());
    col()
        .key("sidecars-inline-form")
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .min_w(0.0)
        .fill(t.color("surface-inset"))
        .border_sides([1.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn sidecars_navigation_header_places_back_title_and_add_on_one_line() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                sidecars_navigation_header(
                    "sidecars-back",
                    "Back to Browse",
                    false,
                    |_: &mut (), _| {},
                    "SideCars",
                    "sidecars-catalog-add",
                    "New SideCar",
                    false,
                    |_: &mut (), _| {},
                )
            },
            (420.0, 200.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let rect = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };
        let back = rect("sidecars-back");
        let title = rect("sidecars-navigation-title");
        let add = rect("sidecars-catalog-add");
        assert!(
            back[0] + back[2] < title[0] && title[0] + title[2] <= add[0] + 1.0,
            "back, title and + must stay ordered left-to-right: back={back:?} title={title:?} add={add:?}"
        );
        assert!(
            (back[1] + back[3] * 0.5 - (add[1] + add[3] * 0.5)).abs() <= 2.0,
            "back and + controls must share one vertically centered row: back={back:?} add={add:?}"
        );
    }

    #[test]
    fn sidecar_browse_row_places_primary_badge_and_actions_on_one_line() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                sidecar_browse_row(
                    "launcher-sidecar-docs",
                    "Docs",
                    "Running",
                    Some(super::super::open_badge_button(
                        "launcher-sidecar-open-docs",
                        "Open",
                        "Switch to open project · Docs",
                        "Switch to open project",
                        false,
                        |_: &mut (), _| {},
                    )),
                    vec![
                        sidecar_row_action(
                            "sidecar-edit-docs",
                            &super::super::PENCIL,
                            "Edit",
                            false,
                            |_: &mut (), _| {},
                        ),
                        sidecar_row_action(
                            "sidecar-delete-docs",
                            &super::super::TRASH,
                            "Delete",
                            false,
                            |_: &mut (), _| {},
                        ),
                    ],
                    false,
                    |_: &mut (), _| {},
                )
            },
            (420.0, 120.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let rect = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };
        let row = rect("launcher-sidecar-docs");
        let badge = rect("launcher-sidecar-open-docs");
        let edit = rect("sidecar-edit-docs");
        let delete = rect("sidecar-delete-docs");
        assert!(
            row[0] + row[2] <= badge[0] + 1.0
                && badge[0] + badge[2] <= edit[0] + 1.0
                && edit[0] + edit[2] <= delete[0] + 1.0,
            "primary, OPEN badge, edit and delete must stay ordered left-to-right: row={row:?} badge={badge:?} edit={edit:?} delete={delete:?}"
        );
    }
}
