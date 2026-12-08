use crate::{
    Length, catalogue,
    icons::FOLDER_OPEN as FOLDER,
    kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, Tx};
use rune_kit::{Button, ButtonVariant};
use std::rc::Rc;

#[derive(Clone, Copy)]
pub enum Status {
    Working,
    Compacting,
    Permission,
    Idle,
    Unavailable,
}
impl Status {
    fn key(self) -> &'static str {
        match self {
            Self::Working => "instanceTab.status.working",
            Self::Compacting => "instanceTab.status.compacting",
            Self::Permission => "instanceTab.status.permission",
            Self::Idle => "instanceTab.status.idle",
            Self::Unavailable => "instanceShell.worktree.unavailable",
        }
    }
    fn color(self) -> &'static str {
        match self {
            Self::Working => "session-status-working-fg",
            Self::Compacting => "session-status-compacting-fg",
            Self::Permission => "session-status-permission-fg",
            Self::Idle => "session-status-idle-fg",
            Self::Unavailable => "status-error-fg",
        }
    }
}
pub struct ProjectTab<'a> {
    /// Occurrence identity, independently of the folder or displayed title.
    pub id: &'a str,
    pub title: &'a str,
    pub help: Option<&'a str>,
    pub blank: bool,
    pub status: Option<Status>,
    pub closable: bool,
    pub temporary: bool,
}
fn focus_layers(element: El, key: &str, metric: &str) -> El {
    let t = tokens(layout::dark());
    rune::row()
        .focus_ring_for(
            key,
            t.metric(metric, "ringOffset").px(),
            0.0,
            t.color(&format!("{metric}-offset")),
        )
        .child(element.focus_ring_for(
            key,
            t.metric(metric, "ringWidth").px(),
            t.metric(metric, "ringOffset").px(),
            t.color(&format!("{metric}-ring")),
        ))
}
pub(super) struct TabDragWiring<S> {
    pub(super) tab_rect: layout::DrawnRect,
    pub(super) close_rect: layout::DrawnRect,
    pub(super) dragging: bool,
    pub(super) offset_x: f32,
    pub(super) on_drag: Option<Rc<dyn Fn(&mut S, &mut rune::Drag, &mut Tx)>>,
}

pub type TabContext<S> = Rc<dyn Fn(&mut S, &str, (f32, f32), &mut Tx)>;

pub fn project_tab_menu<S: 'static>(
    tx: &mut Tx,
    point: (f32, f32),
    look: layout::PopupMenuLook,
    rename: &str,
    keep: Option<(&str, bool)>,
    on_pick: impl FnOnce(&mut S, Option<&str>, &mut Tx) + 'static,
) {
    let mut menu = rune::PopupMenu::new()
        .style(look.into_style())
        .item(rune::PopupItem::new("rename", rename).symbol("pencil"));
    if let Some((label, enabled)) = keep {
        menu = menu.item(
            rune::PopupItem::new("keep", label)
                .symbol("checkmark.folder")
                .enabled(enabled),
        );
    }
    tx.popup_menu(menu, point, on_pick);
}

pub fn tab<S: 'static>(
    locale: &str,
    tab: &ProjectTab<'_>,
    selected: bool,
    first: bool,
    on_select: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &str, &mut Tx) + 'static,
) -> El {
    let close_help = catalogue::message(locale, "instanceTab.actions.close.ariaLabel").unwrap();
    tab_with_help(
        locale, tab, selected, first, close_help, false, None, None, on_select, on_close,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tab_with_help<S: 'static>(
    locale: &str,
    tab: &ProjectTab<'_>,
    selected: bool,
    first: bool,
    close_help: &str,
    skip_tab: bool,
    drag: Option<TabDragWiring<S>>,
    on_context: Option<TabContext<S>>,
    on_select: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &str, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let mut theme = kit(layout::dark()).clone();
    let metric = move |key| t.metric("tabActive", key).px();
    let font =
        rune::TextStyle::new(metric("fontSize"), metric("fontWeight")).lh(metric("lineHeight"));
    theme.c.hover = Color::TRANSPARENT;
    theme.c.pressed = Color::TRANSPARENT;
    let ink = t.color(if selected {
        "tab-active-text"
    } else {
        "tab-inactive-text"
    });
    let background = t.color(if selected {
        "surface-shade-light"
    } else {
        "surface-secondary"
    });
    let select = Rc::new(on_select);
    let close = Rc::new(on_close);
    let key = format!("t-{}", tab.id);
    let id = tab.id.to_owned();
    let action = select.clone();
    let title = tab.title.to_owned();
    let rtl = catalogue::direction(locale) == "rtl";
    let temporary = tab.temporary;
    let blank = tab.blank;
    let mut select_button = Button::new(tab.title)
        .variant(ButtonVariant::Ghost)
        .label_with(move |_, _| {
            let title = rune::text(title)
                .font(font)
                .color(ink)
                .shrink()
                .min_w(0.0)
                .dir(rune::Direction::Auto);
            let title = if rtl {
                title.truncate_head()
            } else {
                title.truncate()
            };
            let mut content = rune::row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .gap(metric("columnGap"));
            if !blank {
                let glyph = if temporary {
                    &crate::shell::icons::HOURGLASS
                } else {
                    &FOLDER
                };
                content = content.child(
                    rune::icon(glyph, t.metric("tabGlyph", "width").px())
                        .color(ink)
                        .a11y_hidden(),
                );
            }
            content.child(title)
        })
        .on_press_tx(move |s, tx| {
            action(s, &id, tx);
            tx.scroll_into_view_in("project-tabs-scroll", format!("t-{id}"));
        })
        .build(&theme)
        .key(key.clone())
        .label(tab.title)
        .focus_selected(selected)
        .checked(selected)
        .h_full()
        .padding(0.0)
        .shrink()
        .min_w(0.0)
        .no_focus_ring();
    if tab.closable {
        let (id, action) = (tab.id.to_owned(), close.clone());
        select_button = select_button.on_middle_press(move |s, tx| action(s, &id, tx));
    }
    if tab.temporary {
        select_button =
            select_button.help(catalogue::message(locale, "instanceTab.temporary.title").unwrap());
    } else if let Some(help) = tab.help {
        select_button = select_button.help(help);
    }
    if on_context.is_some() {
        select_button = select_button.has_popup(rune::HasPopup::Menu);
    }
    let temporary_aria = tab
        .temporary
        .then(|| catalogue::message(locale, "instanceTab.temporary.ariaLabel").unwrap());
    let status_aria = tab.status.map(|status| {
        catalogue::format(
            locale,
            "instanceTab.status.ariaLabel",
            &[("status", catalogue::message(locale, status.key()).unwrap())],
        )
    });
    match (temporary_aria, status_aria) {
        (Some(temp), Some(status)) => {
            select_button = select_button.description(format!("{temp}, {status}"));
        }
        (Some(temp), None) => {
            select_button = select_button.description(temp);
        }
        (None, Some(status)) => {
            select_button = select_button.description(status);
        }
        (None, None) => {}
    }
    if let Some(wiring) = drag.as_ref()
        && let Some(on_drag) = wiring.on_drag.clone()
    {
        select_button = select_button.on_drag(move |s: &mut S, d, tx| on_drag(s, d, tx));
    }
    let border = metric("borderTopWidth");
    let end = metric("borderRightWidth");
    let start = if first {
        metric("borderLeftWidth")
    } else {
        0.0
    };
    let (id, action) = (tab.id.to_owned(), select);
    let mut slot = rune::row()
        .key(format!("occurrence-{}", tab.id))
        .h(metric("height"))
        .max_w(
            t.metric(
                if selected { "tabActive" } else { "tabInactive" },
                "maxWidth",
            )
            .px(),
        )
        .items_center()
        .gap(metric("columnGap"))
        .px(metric("paddingLeft"))
        .pt(metric("paddingTop"))
        .pb(metric("paddingBottom")
            + if selected {
                metric("borderBottomWidth")
            } else {
                0.0
            })
        .radius(metric("borderRadius"))
        .fill(background)
        .hover(t.color(if selected {
            "surface-shade-light"
        } else {
            "tab-inactive-hover-bg"
        }))
        .border_sides(
            [
                border,
                end,
                if selected {
                    0.0
                } else {
                    metric("borderBottomWidth")
                },
                start,
            ],
            t.color("tab-border"),
        )
        .border_layout()
        .on_press_tx(move |s, tx| action(s, &id, tx))
        .role("group")
        .label(tab.title)
        .child(
            select_button
                .role("tab")
                .tab_index(if skip_tab { -1 } else { 0 }),
        );
    if let Some(status) = tab.status {
        let color = t.color(status.color());
        let indicator = match status {
            Status::Permission => rune::icon(&crate::shell::icons::SHIELD_ALERT, 14.0)
                .color(color)
                .a11y_hidden(),
            Status::Working | Status::Compacting => {
                rune::icon(&crate::shell::icons::ACTIVITY, 14.0)
                    .color(color)
                    .a11y_hidden()
            }
            Status::Idle | Status::Unavailable => {
                let side = t.length(Length::Icon).px() / 2.0;
                rune::el()
                    .size(side, side)
                    .radius(side / 2.0)
                    .fill(color)
                    .a11y_hidden()
            }
        };
        slot = slot.child(indicator);
    }
    let glyph = t.metric("tabCloseGlyph", "width").px();
    let padding = t.metric("tabClose", "paddingLeft").px();
    if !tab.closable {
        // Keep the close slot's width so the tab and its neighbours never jump.
        let side = glyph + padding * 2.0;
        slot = slot.child(rune::el().size(side, side).a11y_hidden());
    } else {
        let label = catalogue::message(locale, "instanceTab.actions.close.ariaLabel").unwrap();
        let id = tab.id.to_owned();
        let close_key = format!("c-{}", tab.id);
        let mut close_button =
            crate::icon_button::IconButton::danger(&crate::window_control::CLOSE, label)
                .key(close_key.clone())
                .help(close_help)
                .size(glyph + padding * 2.0)
                .icon_size(glyph)
                .radius(metric("borderRadius"))
                .no_focus_ring()
                .activate_on_space(false)
                .on_press_tx(move |s, tx| close(s, &id, tx))
                .build()
                .tab_index(if skip_tab { -1 } else { 0 });
        if let Some(wiring) = drag.as_ref() {
            close_button = close_button.drawn_rect_into(&wiring.close_rect);
        }
        slot = slot.child(focus_layers(close_button, &close_key, "tabCloseFocus"));
    }
    if let Some(on_context) = on_context {
        let id = tab.id.to_owned();
        slot = slot.on_secondary_press(move |s, point, tx| {
            on_context(s, &id, (point.x, point.y), tx);
        });
    }
    let mut drag_transform = None;
    if let Some(wiring) = drag {
        slot = slot.drawn_rect_into(&wiring.tab_rect);
        drag_transform = Some((wiring.dragging, wiring.offset_x));
        if let Some(on_drag) = wiring.on_drag {
            slot = slot.on_drag(move |s: &mut S, d, tx| on_drag(s, d, tx));
        }
    }
    let mut wrapped = focus_layers(slot.locale_direction(locale), &key, "tabFocus")
        .key(format!("tab-slot-{}", tab.id))
        .locale_direction(locale);
    if let Some((dragging, offset_x)) = drag_transform {
        wrapped = wrapped.offset(offset_x, 0.0).offset_motion(if dragging {
            rune::Anim::INSTANT
        } else {
            super::scroll::sibling_slide_anim()
        });
        if dragging {
            wrapped = wrapped
                .opacity(super::scroll::DRAGGED_TAB_OPACITY)
                .paint_order(super::scroll::DRAGGED_TAB_PAINT_ORDER);
        }
    }
    wrapped
}
