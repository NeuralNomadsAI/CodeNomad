use super::interaction::TabDragFn;
use crate::{
    catalogue,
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
            Self::Permission => "status-error",
            Self::Idle => "status-success",
            Self::Unavailable => "status-error-fg",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    Blank,
    Folder,
    Server,
    SideCar,
    Temporary,
}

pub struct ProjectTab<'a> {
    /// Occurrence identity, independently of the folder or displayed title.
    pub id: &'a str,
    pub title: &'a str,
    pub help: Option<&'a str>,
    pub kind: TabKind,
    pub status: Option<Status>,
    pub closable: bool,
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
    pub(super) on_drag: Option<TabDragFn<S>>,
    pub(super) on_hold: Option<TabDragFn<S>>,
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
    let index = usize::from(!first);
    let count = index + 1;
    tab_with_interaction(
        locale, tab, index, count, selected, close_help, false, None, None, on_select, on_close,
    )
}

pub(super) fn tab_kind_icon(kind: TabKind) -> Option<&'static rune::Icon> {
    match kind {
        TabKind::Blank => None,
        TabKind::Folder => Some(&FOLDER),
        TabKind::Server => Some(&crate::launcher::SERVER),
        TabKind::SideCar => Some(&crate::launcher::SIDECAR),
        TabKind::Temporary => Some(&crate::shell::icons::HOURGLASS),
    }
}

pub(super) fn status_indicator(t: &crate::Tokens, status: Status) -> El {
    let color = t.color(status.color());
    match status {
        Status::Permission => rune::icon(&crate::shell::icons::SHIELD_ALERT, 14.0)
            .color(color)
            .a11y_hidden(),
        Status::Working | Status::Compacting => rune::icon(&crate::shell::icons::ACTIVITY, 14.0)
            .color(color)
            .a11y_hidden(),
        Status::Idle | Status::Unavailable => crate::status_dot::StatusDot::color(color).build(),
    }
}

pub(super) fn tab_help<'a>(locale: &str, tab: &ProjectTab<'a>) -> Option<&'a str> {
    if tab.kind == TabKind::Temporary {
        catalogue::message(locale, "instanceTab.temporary.title")
    } else {
        tab.help
    }
}

pub(super) fn tab_a11y_description(locale: &str, tab: &ProjectTab<'_>) -> Option<String> {
    let temporary_aria = (tab.kind == TabKind::Temporary)
        .then(|| catalogue::message(locale, "instanceTab.temporary.ariaLabel").unwrap());
    let status_aria = tab.status.map(|status| {
        catalogue::format(
            locale,
            "instanceTab.status.ariaLabel",
            &[("status", catalogue::message(locale, status.key()).unwrap())],
        )
    });
    match (temporary_aria, status_aria) {
        (Some(temp), Some(status)) => Some(format!("{temp}, {status}")),
        (Some(temp), None) => Some(temp.to_owned()),
        (None, Some(status)) => Some(status),
        (None, None) => None,
    }
}

pub(super) fn tab_close_description(
    locale: &str,
    tab: &ProjectTab<'_>,
    close_help: &str,
) -> String {
    let label = catalogue::message(locale, "instanceTab.actions.close.ariaLabel").unwrap();
    if close_help == label {
        tab.title.to_owned()
    } else {
        format!("{}, {close_help}", tab.title)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tab_with_interaction<S: 'static>(
    locale: &str,
    tab: &ProjectTab<'_>,
    index: usize,
    count: usize,
    selected: bool,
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
    let glyph = tab_kind_icon(tab.kind);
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
            if let Some(glyph) = glyph {
                content = content.child(
                    rune::icon(glyph, t.metric("tabGlyph", "width").px())
                        .color(ink)
                        .a11y_hidden(),
                );
            }
            content.child(title)
        })
        .on_press(move |s: &mut S, tx: &mut rune::Tx| {
            action(s, &id, tx);
            tx.scroll_into_view_in("project-tabs-scroll", format!("t-{id}"));
        })
        .build(&theme)
        .key(key.clone())
        .label(tab.title)
        .checked(selected)
        .h_full()
        .padding(0.0)
        .shrink()
        .min_w(0.0)
        .no_focus_ring();
    if let Some(help) = tab_help(locale, tab) {
        select_button = select_button.help(help);
    }
    if on_context.is_some() {
        select_button = select_button.has_popup(rune::HasPopup::Menu);
    }
    if let Some(description) = tab_a11y_description(locale, tab) {
        select_button = select_button.description(description);
    }
    if let Some(wiring) = drag.as_ref()
        && let Some(on_drag) = wiring.on_drag.clone()
    {
        select_button = select_button.on_drag(move |s: &mut S, d, tx| on_drag(s, d, tx));
    }
    let border = metric("borderTopWidth");
    let end = metric("borderRightWidth");
    let start = if index == 0 {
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
        .on_press(move |s: &mut S, tx: &mut rune::Tx| action(s, &id, tx))
        // A tablist owns only tabs: the close button is announced beside it.
        .role("none")
        .child(
            rune_kit::headless::tab_strip::aria_tab(select_button, index, count, selected, true)
                .tab_index(if skip_tab { -1 } else { 0 }),
        );
    if tab.closable {
        let (id, middle_close) = (tab.id.to_owned(), close.clone());
        slot = slot.on_middle_press(move |s: &mut S, tx: &mut rune::Tx| middle_close(s, &id, tx));
    }
    if let Some(status) = tab.status {
        slot = slot.child(status_indicator(t, status));
    }
    use crate::window_control::{CloseKind, close_button, project_tab_close_side};
    if !tab.closable {
        // Keep the close slot's width so the tab and its neighbours never jump.
        let side = project_tab_close_side(t);
        slot = slot.child(rune::el().size(side, side).a11y_hidden());
    } else {
        let label = catalogue::message(locale, "instanceTab.actions.close.ariaLabel").unwrap();
        let id = tab.id.to_owned();
        let close_key = format!("c-{}", tab.id);
        // Its name is the same on every tab: the description says which one, then the shortcut.
        let which = tab_close_description(locale, tab, close_help);
        let mut close_button =
            close_button(CloseKind::ProjectTab, label, move |s, tx| close(s, &id, tx))
                .key(close_key)
                .help(close_help)
                .description(which)
                .tab_index(if skip_tab { -1 } else { 0 });
        if let Some(wiring) = drag.as_ref() {
            close_button = close_button.drawn_rect_into(&wiring.close_rect);
        }
        slot = slot.child(close_button);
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
        if let Some(on_hold) = wiring.on_hold {
            slot = slot.on_long_press_drag(move |s: &mut S, d, tx| on_hold(s, d, tx));
        }
    }
    let mut wrapped = focus_layers(slot.locale_direction(locale), &key, "tabFocus")
        .key(format!("tab-slot-{}", tab.id))
        .locale_direction(locale);
    if let Some((dragging, offset_x)) = drag_transform {
        wrapped = super::scroll::apply_drag_transform(wrapped, dragging, offset_x);
    }
    wrapped
}
