//! Project occurrence tabs; interaction comes from rune-kit, visuals from CodeNomad tokens.
#[cfg(test)]
mod reorder_tests;
pub mod scroll;

use crate::{
    Length, catalogue, kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, Icon, Tx};
use rune_kit::{Button, ButtonVariant};
use std::{rc::Rc, sync::Arc};

// Lucide Plus, as used by Solid instance-tabs.tsx.
static PLUS: Icon = Icon {
    name: "lucide-plus",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></g>"#,
};
// Lucide FolderOpen, the imported source used by InstanceTab.
static FOLDER: Icon = Icon {
    name: "lucide-folder-open",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/></g>"#,
};

const TOUCH_BAR_TARGET: f32 = 44.0;
const COMPACT_BAR_WIDTH: f32 = 640.0;

pub enum BarAction {
    Settings,
    Conversation,
    Remote,
}

impl BarAction {
    fn icon(self) -> &'static Icon {
        use crate::shell::icons;
        match self {
            Self::Settings => &icons::SETTINGS,
            Self::Conversation => &icons::CONVERSATION,
            Self::Remote => &icons::REMOTE,
        }
    }

    pub fn button<S: 'static>(
        self,
        touch: bool,
        label: &'static str,
        invoke: impl Fn(&mut S) + 'static,
    ) -> El {
        let help = if matches!(self, Self::Settings) {
            let locale = catalogue::render_locale(|| "en");
            if catalogue::message(locale, "settings.title") == Some(label) {
                catalogue::message(locale, "settings.open.title").unwrap_or(label)
            } else {
                label
            }
        } else {
            label
        };
        bar_action_button(self.icon(), label, help, touch, false, move |s, _| {
            invoke(s)
        })
    }

    pub fn button_tx<S: 'static>(
        self,
        touch: bool,
        label: &str,
        help: &str,
        active: bool,
        invoke: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        bar_action_button(self.icon(), label, help, touch, active, invoke)
    }
}

pub(crate) fn bar_action_button<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    touch: bool,
    active: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let side = if touch {
        TOUCH_BAR_TARGET
    } else {
        tokens(layout::dark()).length(Length::TouchCompact).px()
    };
    bar_button_state(icon, label, help, side, active, invoke)
}

pub(crate) fn bar_action_button_compact<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    touch: bool,
    active: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let side = if touch {
        TOUCH_BAR_TARGET
    } else {
        tokens(layout::dark()).length(Length::Control).px()
    };
    bar_button_state(icon, label, help, side, active, invoke)
}

fn bar_button<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    side: f32,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bar_button_state(icon, label, help, side, false, invoke)
}

fn bar_button_state<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    side: f32,
    active: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (fill, hover) = if active {
        t.icon_toggle_active_fills()
    } else {
        (t.color("new-tab-bg"), t.color("new-tab-hover-bg"))
    };
    let invoke = Rc::new(invoke);
    let press = invoke.clone();
    rune::row()
        .role("button")
        .focusable(true)
        .label(label)
        .help(help)
        .size(side, side)
        .center()
        .fill(fill)
        .hover(hover)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("button", "borderTopWidth").px(),
            t.color("accent-primary"),
        )
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(invoke))
        .child(
            rune::icon(icon, t.length(Length::Icon).px())
                .color(t.color(if active {
                    "text-primary"
                } else {
                    "new-tab-text"
                }))
                .a11y_hidden(),
        )
}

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
struct TabDragWiring<S> {
    tab_rect: layout::DrawnRect,
    close_rect: layout::DrawnRect,
    dragging: bool,
    on_drag: Option<Rc<dyn Fn(&mut S, &mut rune::Drag, &mut Tx)>>,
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

pub struct StripInteraction<'a, S> {
    pub state: &'a scroll::TabStripState,
    pub state_mut: fn(&mut S) -> &mut scroll::TabStripState,
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
    pub can_reorder: bool,
    pub on_move: Rc<dyn Fn(&mut S, &str, &str, bool, &mut Tx)>,
    pub on_tab_context: Option<(&'a [&'a str], TabContext<S>)>,
    pub on_new_context: Option<fn(&mut S, &mut Tx)>,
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
fn tab_with_help<S: 'static>(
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
    let (left, right) = if catalogue::direction(locale) == "rtl" {
        (end, start)
    } else {
        (start, end)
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
                right,
                if selected {
                    0.0
                } else {
                    metric("borderBottomWidth")
                },
                left,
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
    if tab.closable {
        let glyph = t.metric("tabCloseGlyph", "width").px();
        let padding = t.metric("tabClose", "paddingLeft").px();
        let label = catalogue::message(locale, "instanceTab.actions.close.ariaLabel").unwrap();
        let id = tab.id.to_owned();
        let close_key = format!("c-{}", tab.id);
        let mut close_button = Button::new(label)
            .variant(ButtonVariant::Ghost)
            .label_with(move |_, _| {
                rune::icon(&crate::window_control::CLOSE, glyph)
                    .color(ink)
                    .group_color(t.color("tab-close-hover-fg"))
                    .a11y_hidden()
            })
            .on_press_tx(move |s, tx| close(s, &id, tx))
            .build(&theme)
            .key(close_key.clone())
            .label(label)
            .help(close_help)
            .size(glyph + padding * 2.0, glyph + padding * 2.0)
            .padding(padding)
            .radius(metric("borderRadius"))
            .hover_group()
            .hover(t.color("tab-close-hover-bg"))
            .no_focus_ring()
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
    if let Some(wiring) = drag {
        slot = slot.drawn_rect_into(&wiring.tab_rect);
        if wiring.dragging {
            slot = slot.opacity(0.72);
        }
        if let Some(on_drag) = wiring.on_drag {
            slot = slot.on_drag(move |s: &mut S, d, tx| on_drag(s, d, tx));
        }
    }
    focus_layers(slot.locale_direction(locale), &key, "tabFocus")
        .key(format!("tab-slot-{}", tab.id))
        .locale_direction(locale)
}
pub fn strip<S: 'static>(
    touch: bool,
    locale: &str,
    tabs: &[ProjectTab<'_>],
    active: Option<&str>,
    on_select: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_new: impl Fn(&mut S, &mut Tx) + 'static,
    actions: impl IntoIterator<Item = El>,
) -> El {
    let word = |key| catalogue::message(locale, key).expect("generated tab catalogue key");
    strip_with_help(
        touch,
        locale,
        tabs,
        active,
        word("instanceTabs.new.title"),
        word("instanceTab.actions.close.ariaLabel"),
        false,
        on_select,
        on_close,
        on_new,
        actions,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn strip_with_help<S: 'static>(
    touch: bool,
    locale: &str,
    tabs: &[ProjectTab<'_>],
    active: Option<&str>,
    new_help: &str,
    active_close_help: &str,
    skip_tab: bool,
    on_select: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_new: impl Fn(&mut S, &mut Tx) + 'static,
    actions: impl IntoIterator<Item = El>,
) -> El {
    strip_inner(
        touch,
        cfg!(target_os = "android"),
        locale,
        tabs,
        active,
        new_help,
        active_close_help,
        skip_tab,
        None,
        on_select,
        on_close,
        on_new,
        actions,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn strip_interactive<S: 'static>(
    touch: bool,
    locale: &str,
    tabs: &[ProjectTab<'_>],
    active: Option<&str>,
    new_help: &str,
    active_close_help: &str,
    skip_tab: bool,
    interaction: StripInteraction<'_, S>,
    on_select: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_new: impl Fn(&mut S, &mut Tx) + 'static,
    actions: impl IntoIterator<Item = El>,
) -> El {
    strip_inner(
        touch,
        cfg!(target_os = "android"),
        locale,
        tabs,
        active,
        new_help,
        active_close_help,
        skip_tab,
        Some(interaction),
        on_select,
        on_close,
        on_new,
        actions,
    )
}

#[allow(clippy::too_many_arguments)]
fn strip_inner<S: 'static>(
    touch: bool,
    compact_on_touch: bool,
    locale: &str,
    tabs: &[ProjectTab<'_>],
    active: Option<&str>,
    new_help: &str,
    active_close_help: &str,
    skip_tab: bool,
    interaction: Option<StripInteraction<'_, S>>,
    on_select: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &str, &mut Tx) + 'static,
    on_new: impl Fn(&mut S, &mut Tx) + 'static,
    actions: impl IntoIterator<Item = El>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let word = |key| catalogue::message(locale, key).expect("generated tab catalogue key");
    let compact = touch
        && compact_on_touch
        && rune::memo::window_layout_with("project-tabs", |rect| rect[2] < COMPACT_BAR_WIDTH)
            .unwrap_or(false);
    let new_size = if touch {
        TOUCH_BAR_TARGET
    } else {
        t.length(Length::TouchCompact).px()
    };
    let mut new = bar_button(
        &PLUS,
        word("instanceTabs.new.ariaLabel"),
        new_help,
        new_size,
        on_new,
    )
    .key("project-tabs-new")
    .tab_index(if skip_tab { -1 } else { 0 });
    if let Some(on_context) = interaction.as_ref().and_then(|ix| ix.on_new_context) {
        new = new
            .has_popup(rune::HasPopup::Dialog)
            .on_secondary_press(move |s, _, tx| on_context(s, tx));
    }
    if compact {
        new = new
            .mx(t.space(crate::Space::Xs).px())
            .fill(Color::TRANSPARENT);
    }
    let raw_select = Rc::new(on_select);
    let select: Rc<dyn Fn(&mut S, &str, &mut Tx)> = if let Some(ref ix) = interaction {
        let state_mut = ix.state_mut;
        let inner = raw_select.clone();
        Rc::new(move |s: &mut S, id: &str, tx: &mut Tx| {
            if (state_mut)(s).take_suppressed_press(id) {
                return;
            }
            inner(s, id, tx);
        })
    } else {
        raw_select
    };
    let close = Rc::new(on_close);
    let close_label = word("instanceTab.actions.close.ariaLabel");
    let strip_height = t.metric("tabActive", "height").px();
    let height = strip_height.max(new_size);
    let rtl = catalogue::direction(locale) == "rtl";
    let ids: Vec<_> = tabs.iter().map(|tab| tab.id.to_owned()).collect();
    let id_refs: Vec<&str> = tabs.iter().map(|tab| tab.id).collect();
    if let Some(ref ix) = interaction {
        ix.state.retain_tabs(&id_refs);
    }
    let drag_preview = interaction.as_ref().and_then(|ix| ix.state.drag_preview());
    let drop_slot = drag_preview.as_ref().and_then(|p| p.drop_slot);
    let mut items = Vec::with_capacity(tabs.len() + usize::from(drop_slot.is_some()));
    for (i, descriptor) in tabs.iter().enumerate() {
        if drop_slot == Some(i) {
            items.push(scroll::drop_indicator(height));
        }
        let (select, close) = (select.clone(), close.clone());
        let selected = active == Some(descriptor.id);
        let drag_wiring = interaction.as_ref().map(|ix| {
            let tab_rect = ix.state.tab_rect(descriptor.id);
            let close_rect = ix.state.close_rect(descriptor.id);
            let dragging = drag_preview
                .as_ref()
                .is_some_and(|p| p.tab_id == descriptor.id);
            let on_drag: Option<Rc<dyn Fn(&mut S, &mut rune::Drag, &mut Tx)>> =
                (ix.can_reorder && tabs.len() > 1).then(|| {
                    let state_mut = ix.state_mut;
                    let on_move = ix.on_move.clone();
                    let tab_id = descriptor.id.to_owned();
                    let tab_ids = ids.clone();
                    Rc::new(move |s: &mut S, drag: &mut rune::Drag, tx: &mut Tx| {
                        if let Some((from, target, after)) =
                            (state_mut)(s).handle_tab_drag(&tab_id, &tab_ids, rtl, drag, tx)
                        {
                            on_move(s, &from, &target, after, tx);
                        }
                    }) as Rc<dyn Fn(&mut S, &mut rune::Drag, &mut Tx)>
                });
            TabDragWiring {
                tab_rect,
                close_rect,
                dragging,
                on_drag,
            }
        });
        items.push(tab_with_help(
            locale,
            descriptor,
            selected,
            i == 0,
            if selected {
                active_close_help
            } else {
                close_label
            },
            skip_tab,
            drag_wiring,
            interaction.as_ref().and_then(|ix| {
                let (ids, open) = ix.on_tab_context.as_ref()?;
                ids.contains(&descriptor.id).then(|| open.clone())
            }),
            move |s, id, tx| select(s, id, tx),
            move |s, id, tx| close(s, id, tx),
        ));
    }
    if drop_slot == Some(tabs.len()) {
        items.push(scroll::drop_indicator(height));
    }
    let active_index = tabs
        .iter()
        .position(|tab| Some(tab.id) == active)
        .unwrap_or(0);
    let key_reorder = interaction
        .as_ref()
        .filter(|ix| ix.can_reorder)
        .map(|ix| (ix.state_mut, ix.on_move.clone()));
    let key_cancel = interaction.as_ref().map(|ix| ix.state_mut);
    let mut list = rune::row()
        .key("project-tabs-list")
        .role("tablist")
        .label(word("instanceShell.rightPanel.customize.tabs"))
        .focus_group()
        .items_center()
        .children(items)
        .on_key(move |s, event, tx| {
            if ids.is_empty() {
                return false;
            }
            if event.key == rune::Key::Escape
                && event.mods == rune::Mods::default()
                && let Some(state_mut) = key_cancel
                && (state_mut)(s).cancel_drag()
            {
                return true;
            }
            if event.mods.alt
                && event.mods.shift
                && !event.mods.ctrl
                && !event.mods.cmd
                && !event.mods.logo
                && ids.len() > 1
                && matches!(event.key, rune::Key::Left | rune::Key::Right)
                && let Some((_, ref on_move)) = key_reorder
            {
                let current_idx = tx
                    .focused()
                    .and_then(|key| key.strip_prefix("t-"))
                    .and_then(|id| ids.iter().position(|entry| entry == id))
                    .unwrap_or(active_index);
                let move_forward = (event.key == rune::Key::Right) != rtl;
                let moved = if move_forward && current_idx + 1 < ids.len() {
                    let from = ids[current_idx].clone();
                    let target = ids[current_idx + 1].clone();
                    on_move(s, &from, &target, true, tx);
                    Some(from)
                } else if !move_forward && current_idx > 0 {
                    let from = ids[current_idx].clone();
                    let target = ids[current_idx - 1].clone();
                    on_move(s, &from, &target, false, tx);
                    Some(from)
                } else {
                    None
                };
                if let Some(moved_id) = moved {
                    let key = format!("t-{moved_id}");
                    tx.focus(key.clone(), true);
                    tx.scroll_into_view_in(scroll::SCROLL_KEY, key);
                }
                return true;
            }
            if event.mods != rune::Mods::default() {
                return false;
            }
            let index = match event.key {
                rune::Key::Right => {
                    (active_index + if rtl { ids.len() - 1 } else { 1 }) % ids.len()
                }
                rune::Key::Left => (active_index + if rtl { 1 } else { ids.len() - 1 }) % ids.len(),
                rune::Key::Home => 0,
                rune::Key::End => ids.len() - 1,
                _ => return false,
            };
            select(s, &ids[index], tx);
            let key = format!("t-{}", ids[index]);
            tx.focus(key.clone(), true);
            tx.scroll_into_view_in(scroll::SCROLL_KEY, key);
            true
        });
    let baseline = t.metric("tabActive", "borderBottomWidth").px();
    let divider_height = if compact {
        t.length(Length::TouchCompact).px()
    } else {
        height
    };
    let actions: Vec<El> = actions.into_iter().collect();
    let actions_row = if actions.is_empty() {
        rune::row().key("project-tabs-actions").items_center()
    } else {
        rune::row()
            .key("project-tabs-actions")
            .items_center()
            .gap(t.space(crate::Space::Sm).px())
            .child(
                rune::el()
                    .key("project-tabs-actions-divider")
                    .w(t.metric("tabActive", "borderTopWidth").px())
                    .h(divider_height)
                    .fill(t.color("border-base"))
                    .a11y_hidden(),
            )
            .child(
                rune::row()
                    .items_center()
                    .gap(t.space(crate::Space::Xs).px())
                    .children(actions),
            )
    };
    let scroll_btn_width = scroll::scroll_button_width(touch);
    let (prev_btn, next_btn, scroller) = if let Some(ix) = interaction {
        let state_mut = ix.state_mut;
        let (can_start, can_end) = ix.state.scroll_visibility();
        ix.state.note_rendered_scroll((can_start, can_end));
        let active_owned = active.map(str::to_owned);
        list = list.drawn_rect_into(ix.state.content_rect()).on_layout_tx(
            move |s: &mut S, rect, tx| {
                if !(state_mut)(s).note_content_layout(rect, scroll_btn_width, tx) {
                    tx.live_only();
                }
            },
        );
        let scroller = rune::row()
            .key(scroll::SCROLL_KEY)
            .shrink()
            .min_w(0.0)
            .h(strip_height)
            .scroll_x()
            .drawn_rect_into(ix.state.viewport_rect())
            .on_scroll_offset(scroll::observe_scroll(
                ix.state.live_scroll_handle(),
                (can_start, can_end),
                ix.wake,
            ))
            .on_layout_tx(move |s: &mut S, rect, tx| {
                if !(state_mut)(s).note_viewport_layout(rect, scroll_btn_width, tx) {
                    tx.live_only();
                }
            })
            .on_wheel(move |s: &mut S, ev, tx| {
                (state_mut)(s).handle_wheel(scroll_btn_width, ev, tx)
            })
            .child(list);
        let active_prev = active_owned.clone();
        let prev_btn = can_start.then(|| {
            scroll::scroll_button(
                false,
                rtl,
                touch,
                height,
                locale,
                skip_tab,
                move |s: &mut S, tx: &mut Tx| {
                    (state_mut)(s).step_scroll(false, scroll_btn_width, active_prev.as_deref(), tx);
                },
            )
        });
        let next_btn = can_end.then(|| {
            scroll::scroll_button(
                true,
                rtl,
                touch,
                height,
                locale,
                skip_tab,
                move |s: &mut S, tx: &mut Tx| {
                    (state_mut)(s).step_scroll(true, scroll_btn_width, active_owned.as_deref(), tx);
                },
            )
        });
        (prev_btn, next_btn, scroller)
    } else {
        let scroller = rune::row()
            .key(scroll::SCROLL_KEY)
            .shrink()
            .min_w(0.0)
            .h(strip_height)
            .scroll_x()
            .child(list);
        (None, None, scroller)
    };
    // Solid reserves the top scrollbar lane plus the strip's baseline.
    let bar_height = (t.length(Length::Chrome).px()
        + t.space(crate::Space::Xs).px()
        + t.length(Length::Scrollbar).px()
        + baseline)
        .max(height + if compact { baseline } else { 0.0 });
    let mut bar = rune::row()
        .key("project-tabs")
        .w_full()
        .h(bar_height)
        .min_h(bar_height)
        .min_w(0.0)
        .items_end()
        .fill(t.color("surface-secondary"))
        .child(
            rune::el()
                .key("project-tabs-baseline")
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .h(baseline)
                .fill(t.color("tab-border"))
                .inert()
                .a11y_hidden(),
        );
    if compact {
        bar = bar.px(t.space(crate::Space::Xs).px());
    }
    let touch_margin = (bar_height - new_size + baseline) / 2.0;
    bar.children(prev_btn)
        .child(scroller)
        .children(next_btn)
        .child(new.mb(if compact {
            touch_margin
        } else {
            (height - new_size) / 2.0
        }))
        .child(rune::el().grow(1.0).shrink().min_w(0.0))
        .child(if compact {
            actions_row.mb(touch_margin)
        } else if touch {
            actions_row
        } else {
            actions_row.self_center()
        })
        .locale_direction(locale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Cx;
    struct App {
        active: String,
        closed: Vec<String>,
        new: usize,
        locale: &'static str,
    }
    fn view(s: &App, cx: &mut Cx<App>) -> El {
        layout::render(cx, |_| strip_view(s, false, []))
    }
    fn strip_view(s: &App, touch: bool, actions: impl IntoIterator<Item = El>) -> El {
        strip(
            touch,
            s.locale,
            &[
                ProjectTab {
                    id: "a",
                    title: "Alpha",
                    help: None,
                    blank: false,
                    status: Some(Status::Working),
                    closable: true,
                    temporary: false,
                },
                ProjectTab {
                    id: "b",
                    title: "Beta",
                    help: None,
                    blank: false,
                    status: Some(Status::Permission),
                    closable: true,
                    temporary: false,
                },
            ],
            Some(&s.active),
            |s: &mut App, id, _| s.active = id.into(),
            |s, id, _| s.closed.push(id.into()),
            |s, _| s.new += 1,
            actions,
        )
    }
    fn runtime(locale: &'static str) -> rune::Runtime<App> {
        let mut rt = rune::Runtime::new(
            App {
                active: "a".into(),
                closed: vec![],
                new: 0,
                locale,
            },
            view,
            (800.0, 120.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        rt
    }
    fn tap(rt: &mut rune::Runtime<App>, point: (f32, f32)) {
        rt.pointer_down(point.0, point.1);
        rt.pointer_up(point.0, point.1);
        rt.frame(1.0 / 60.0);
    }
    #[test]
    fn web_mirror_keeps_tabs_selected_state_and_sibling_closes() {
        let rt = runtime("fr");
        let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        let tablist_label =
            catalogue::message("fr", "instanceShell.rightPanel.customize.tabs").unwrap();
        let tablist_index = items
            .iter()
            .position(|e| e["o"] == "tablist" && e["t"] == tablist_label)
            .unwrap_or_else(|| panic!("missing tablist in web mirror: {}", rt.a11y_json()));
        let inside_tablist = |item: &serde_json::Value| {
            let mut ancestor = item["a"].as_u64().map(|index| index as usize);
            while let Some(index) = ancestor {
                if index == tablist_index {
                    return true;
                }
                ancestor = items[index]["a"].as_u64().map(|next| next as usize);
            }
            false
        };
        let tabs: Vec<_> = items.iter().filter(|e| e["o"] == "tab").collect();
        assert_eq!(tabs.len(), 2, "real web mirror: {}", rt.a11y_json());
        assert!(
            tabs.iter().all(|tab| inside_tablist(tab)),
            "tabs must be grouped inside tablist in web mirror: {}",
            rt.a11y_json()
        );
        assert_eq!(tabs.iter().filter(|e| e["se"] == true).count(), 1);
        assert!(tabs.iter().any(|e| e["t"] == "Alpha" && e["se"] == true));
        let close = catalogue::message("fr", "instanceTab.actions.close.ariaLabel").unwrap();
        assert_eq!(
            items
                .iter()
                .filter(|e| e["k"] == "button" && e["t"] == close)
                .count(),
            2
        );
    }
    #[test]
    fn keyboard_arrows_select_tabs_and_close_remains_a_tab_stop() {
        for (locale, key) in [("en", rune::Key::Right), ("he", rune::Key::Left)] {
            let mut rt = runtime(locale);
            let point = rt.find("t-a").unwrap();
            tap(&mut rt, point);
            rt.key(rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            });
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.active, "b", "arrow selection follows tabs");
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some("c-a") && e.focusable)
            );
            let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
            assert!(
                mirror
                    .iter()
                    .any(|e| e["o"] == "tab" && e["t"] == "Beta" && e["se"] == true)
            );
            rt.update(|_, tx| tx.focus("c-a", true));
            rt.frame(1.0 / 60.0);
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some("c-a") && e.focused),
                "focused: {:?}",
                rt.elements()
                    .iter()
                    .filter(|e| e.focused)
                    .map(|e| &e.path)
                    .collect::<Vec<_>>()
            );
            rt.key(rune::KeyEvent {
                key: rune::Key::Text(" ".into()),
                mods: rune::Mods::default(),
            });
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.closed, ["a"]);
            assert_eq!(rt.state.active, "b");
        }
    }
    #[test]
    fn real_kit_tabs_dispatch_select_close_and_trailing_new() {
        let mut rt = runtime("fr");
        let point = rt.find("t-b").unwrap();
        tap(&mut rt, point);
        assert_eq!(rt.state.active, "b");
        let close = catalogue::message("fr", "instanceTab.actions.close.ariaLabel").unwrap();
        let button = rt
            .elements()
            .into_iter()
            .find(|e| {
                e.key.as_deref() == Some("c-a") && e.label.as_deref() == Some(close) && e.focusable
            })
            .expect("scoped close button");
        tap(
            &mut rt,
            (
                button.rect[0] + button.rect[2] / 2.0,
                button.rect[1] + button.rect[3] / 2.0,
            ),
        );
        assert_eq!(rt.state.closed, ["a"]);
        let point = rt.find("project-tabs-new").unwrap();
        tap(&mut rt, point);
        assert_eq!(rt.state.new, 1);
    }
    #[test]
    fn long_titles_keep_folder_text_and_close_inside_the_tab() {
        const TITLE: &str = "Alpha synthetic project with a deliberately long folder label exceeding both tab maxima";
        fn long_view(s: &App, cx: &mut Cx<App>) -> El {
            layout::render(cx, |_| {
                tab::<App>(
                    s.locale,
                    &ProjectTab {
                        id: "a",
                        title: TITLE,
                        help: Some("/tmp/alpha-synthetic"),
                        blank: false,
                        status: None,
                        closable: true,
                        temporary: false,
                    },
                    s.active == "a",
                    true,
                    |_, _, _| {},
                    |_, _, _| {},
                )
            })
        }
        for locale in ["en", "he"] {
            for selected in [false, true] {
                let mut rt = rune::Runtime::new(
                    App {
                        active: if selected { "a" } else { "b" }.into(),
                        closed: vec![],
                        new: 0,
                        locale,
                    },
                    long_view,
                    (400.0, 80.0),
                    rune::Env::new(false, 1.0),
                );
                rt.frame(0.0);
                let elements = rt.elements();
                let control = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some("t-a"))
                    .unwrap()
                    .rect;
                let content: Vec<_> = elements
                    .iter()
                    .filter(|e| {
                        e.role == "icon"
                            && e.rect[2] == tokens(false).metric("tabGlyph", "width").px()
                            || e.text.as_deref() == Some(TITLE)
                    })
                    .collect();
                assert_eq!(content.len(), 2, "real folder and title elements");
                for element in content {
                    assert!(
                        element.rect[0] >= control[0]
                            && element.rect[0] + element.rect[2] <= control[0] + control[2],
                        "{locale} selected={selected}: {:?} escapes {control:?}",
                        element.rect
                    );
                }
                let occurrence = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some("occurrence-a"))
                    .unwrap()
                    .rect;
                let close = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some("c-a"))
                    .unwrap()
                    .rect;
                assert!(
                    close[0] >= occurrence[0]
                        && close[0] + close[2] <= occurrence[0] + occurrence[2]
                );
            }
        }
    }
    #[test]
    fn strip_keeps_css_height_in_a_phone_column() {
        fn column(s: &App, cx: &mut Cx<App>) -> El {
            rune::col()
                .w_full()
                .h_full()
                .child(view(s, cx))
                .child(rune::el().key("conversation").w_full().grow(1.0))
        }
        let mut rt = rune::Runtime::new(
            App {
                active: "a".into(),
                closed: vec![],
                new: 0,
                locale: "en",
            },
            column,
            (390.0, 844.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let bounds = |key| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let height = 49.0;
        assert_eq!(bounds("project-tabs"), [0.0, 0.0, 390.0, height]);
        assert_eq!(bounds("conversation"), [0.0, height, 390.0, 844.0 - height]);
    }
    #[test]
    fn touch_actions_reserve_their_own_space_and_dispatch_separately() {
        fn phone(s: &App, cx: &mut Cx<App>) -> El {
            layout::render(cx, |_| {
                let actions = [
                    ("settings", BarAction::Settings),
                    ("chat", BarAction::Conversation),
                ]
                .map(|(key, action)| {
                    action
                        .button(true, key, move |s: &mut App| s.closed.push(key.into()))
                        .key(key)
                });
                let bell = crate::shell::notices::bell(
                    "bell",
                    None,
                    false,
                    true,
                    false,
                    |s: &mut App, _| s.closed.push("bell".into()),
                );
                strip_view(s, true, actions.into_iter().chain([bell]))
            })
        }
        for locale in ["fr", "he"] {
            for width in [320.0, 390.0, 430.0] {
                let mut rt = rune::Runtime::new(
                    App {
                        active: "a".into(),
                        closed: vec![],
                        new: 0,
                        locale,
                    },
                    phone,
                    (width, 844.0),
                    rune::Env::new(false, 1.0),
                );
                rt.frame(0.0);
                let keys = [
                    "project-tabs-new",
                    "settings",
                    "chat",
                    crate::shell::notices::ANCHOR,
                ];
                let elements = rt.elements();
                let mut bounds = keys.map(|key| {
                    elements
                        .iter()
                        .find(|e| e.key.as_deref() == Some(key))
                        .unwrap()
                        .rect
                });
                bounds.sort_by(|a, b| a[0].total_cmp(&b[0]));
                for [x, _, w, h] in bounds {
                    assert!(
                        w >= 44.0 && h >= 44.0 && x >= 0.0 && x + w <= width,
                        "{locale}: {bounds:?}"
                    );
                }
                assert!(
                    bounds
                        .windows(2)
                        .all(|pair| pair[0][0] + pair[0][2] <= pair[1][0])
                );
                for key in keys {
                    let point = rt.find(key).unwrap();
                    tap(&mut rt, point);
                }
                assert_eq!(rt.state.new, 1);
                assert_eq!(rt.state.closed, ["settings", "chat", "bell"]);
            }
        }
    }

    #[test]
    fn temporary_tab_uses_hourglass_and_localized_temporary_description() {
        let mut rt = rune::Runtime::new(
            App {
                active: "temp".into(),
                closed: vec![],
                new: 0,
                locale: "fr",
            },
            |s, cx| {
                layout::render(cx, |_| {
                    tab::<App>(
                        s.locale,
                        &ProjectTab {
                            id: "temp",
                            title: "Temporaire · 12:30",
                            help: Some("/tmp/ws"),
                            blank: false,
                            status: None,
                            closable: true,
                            temporary: true,
                        },
                        true,
                        true,
                        |_, _, _| {},
                        |_, _, _| {},
                    )
                })
            },
            (400.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        let tab_node = items.iter().find(|e| e["o"] == "tab").unwrap();
        let expected_desc = catalogue::message("fr", "instanceTab.temporary.ariaLabel").unwrap();
        assert_eq!(tab_node["d"], expected_desc);
    }
    #[test]
    fn desktop_and_touch_bar_actions_render_uniform_square_icon_buttons() {
        fn render_bar<const TOUCH: bool>(s: &App, cx: &mut Cx<App>) -> El {
            catalogue::with_locale(s.locale, || {
                layout::render(cx, |_| {
                    let settings_label = catalogue::message(s.locale, "settings.title").unwrap();
                    let bell_label = catalogue::message(s.locale, "toastHistory.title").unwrap();
                    let remote_label =
                        catalogue::message(s.locale, "instanceTabs.remote.ariaLabel").unwrap();
                    let remote_help =
                        catalogue::message(s.locale, "instanceTabs.remote.title").unwrap();
                    let settings = BarAction::Settings
                        .button(TOUCH, settings_label, |s: &mut App| {
                            s.closed.push("settings".into());
                        })
                        .key("open-preferences");
                    let bell = crate::shell::notices::bell(
                        bell_label,
                        None,
                        s.closed.iter().any(|k| k == "bell"),
                        TOUCH,
                        false,
                        |s: &mut App, _| s.closed.push("bell".into()),
                    );
                    let remote = BarAction::Remote
                        .button_tx(TOUCH, remote_label, remote_help, false, |s: &mut App, _| {
                            s.closed.push("remote".into())
                        })
                        .key("open-remote-control");
                    strip_view(s, TOUCH, [settings, bell, remote])
                })
            })
        }
        for dark in [false, true] {
            for touch in [false, true] {
                for locale in ["en", "fr", "he"] {
                    let expected_side = if touch {
                        TOUCH_BAR_TARGET
                    } else {
                        tokens(dark).length(Length::TouchCompact).px()
                    };
                    let view_fn: fn(&App, &mut Cx<App>) -> El = if touch {
                        render_bar::<true>
                    } else {
                        render_bar::<false>
                    };
                    let mut rt = rune::Runtime::new(
                        App {
                            active: "a".into(),
                            closed: vec![],
                            new: 0,
                            locale,
                        },
                        view_fn,
                        (if touch { 390.0 } else { 900.0 }, 120.0),
                        rune::Env::new(dark, 1.0),
                    );
                    rt.frame(0.0);
                    let elements = rt.elements();
                    let find_el = |key: &str| {
                        elements
                            .iter()
                            .find(|e| e.key.as_deref() == Some(key))
                            .unwrap_or_else(|| panic!("missing {key}"))
                    };
                    let settings = find_el("open-preferences");
                    let bell = find_el(crate::shell::notices::ANCHOR);
                    let remote = find_el("open-remote-control");
                    assert_eq!(settings.rect[2], expected_side);
                    assert_eq!(settings.rect[3], expected_side);
                    assert_eq!(bell.rect[2], expected_side);
                    assert_eq!(bell.rect[3], expected_side);
                    assert_eq!(remote.rect[2], expected_side);
                    assert_eq!(remote.rect[3], expected_side);
                    assert_eq!(
                        settings.label.as_deref(),
                        catalogue::message(locale, "settings.title")
                    );
                    assert_eq!(
                        settings.help.as_deref(),
                        catalogue::message(locale, "settings.open.title")
                    );
                    assert_eq!(
                        bell.label.as_deref(),
                        catalogue::message(locale, "toastHistory.title")
                    );
                    assert_eq!(
                        remote.label.as_deref(),
                        catalogue::message(locale, "instanceTabs.remote.ariaLabel")
                    );
                    assert_eq!(
                        remote.help.as_deref(),
                        catalogue::message(locale, "instanceTabs.remote.title")
                    );
                    // Desktop Settings renders an icon, never a visible text button label.
                    assert!(
                        !elements.iter().any(|e| {
                            e.text.as_deref() == catalogue::message(locale, "settings.title")
                        }),
                        "Settings topbar button must be an icon button in {locale}"
                    );
                    let rtl = catalogue::direction(locale) == "rtl";
                    if rtl {
                        assert!(settings.rect[0] > bell.rect[0] && bell.rect[0] > remote.rect[0]);
                    } else {
                        assert!(settings.rect[0] < bell.rect[0] && bell.rect[0] < remote.rect[0]);
                    }
                    // Pointer click and Enter activation both work on all 3 icon buttons.
                    let settings_pt = rt.find("open-preferences").unwrap();
                    tap(&mut rt, settings_pt);
                    let bell_pt = rt.find(crate::shell::notices::ANCHOR).unwrap();
                    tap(&mut rt, bell_pt);
                    rt.update(|_, tx| tx.focus("open-remote-control", true));
                    rt.frame(1.0 / 60.0);
                    rt.key(rune::KeyEvent {
                        key: rune::Key::Enter,
                        mods: rune::Mods::default(),
                    });
                    rt.frame(1.0 / 60.0);
                    assert_eq!(rt.state.closed, ["settings", "bell", "remote"]);
                }
            }
        }
    }

    #[test]
    fn direction_and_words_follow_the_catalogue() {
        for locale in ["en", "he"] {
            let rt = runtime(locale);
            let a = rt.find("t-a").unwrap().0;
            let b = rt.find("t-b").unwrap().0;
            assert_eq!(a > b, catalogue::direction(locale) == "rtl");
            let elements = rt.elements();
            assert!(elements.iter().any(|e| e.role == "tablist"
                && e.label.as_deref()
                    == catalogue::message(locale, "instanceShell.rightPanel.customize.tabs")));
            assert!(
                elements
                    .iter()
                    .any(|e| e.key.as_deref() == Some("project-tabs-new")
                        && e.label.as_deref()
                            == catalogue::message(locale, "instanceTabs.new.ariaLabel"))
            );
        }
    }

    #[test]
    fn narrow_phone_tab_bar_keeps_baseline_unbroken_and_actions_cleanly_separated() {
        fn single_tab_phone(s: &App, cx: &mut Cx<App>) -> El {
            catalogue::with_locale(s.locale, || {
                layout::render(cx, |_| {
                    let settings = BarAction::Settings
                        .button(
                            true,
                            catalogue::message(s.locale, "settings.title").unwrap(),
                            |_: &mut App| {},
                        )
                        .key("open-preferences");
                    let bell = crate::shell::notices::bell(
                        catalogue::message(s.locale, "toastHistory.title").unwrap(),
                        None,
                        false,
                        true,
                        false,
                        |_: &mut App, _| {},
                    );
                    strip_inner::<App>(
                        true,
                        true,
                        s.locale,
                        &[ProjectTab {
                            id: "a",
                            title: "CodeNomad",
                            help: None,
                            blank: false,
                            status: Some(Status::Idle),
                            closable: true,
                            temporary: false,
                        }],
                        Some("a"),
                        catalogue::message(s.locale, "instanceTabs.new.title").unwrap(),
                        catalogue::message(s.locale, "instanceTab.actions.close.ariaLabel")
                            .unwrap(),
                        false,
                        None,
                        |_, _, _| {},
                        |_, _, _| {},
                        |_, _| {},
                        [settings, bell],
                    )
                })
            })
        }

        for dark in [false, true] {
            for locale in ["fr", "he"] {
                for width in [360.0_f32, 390.0, 412.0, 900.0] {
                    let mut rt = rune::Runtime::new(
                        App {
                            active: "a".into(),
                            closed: vec![],
                            new: 0,
                            locale,
                        },
                        single_tab_phone,
                        (width, 120.0),
                        rune::Env::new(dark, 1.0),
                    );
                    for _ in 0..3 {
                        rt.frame(1.0 / 60.0);
                    }
                    let elements = rt.elements();
                    let rect = |key: &str| {
                        elements
                            .iter()
                            .find(|e| e.key.as_deref() == Some(key))
                            .unwrap_or_else(|| panic!("missing {key}"))
                            .rect
                    };
                    let bar = rect("project-tabs");
                    let baseline = rect("project-tabs-baseline");
                    let tab = rect("occurrence-a");
                    let new_btn = rect("project-tabs-new");
                    let divider = rect("project-tabs-actions-divider");
                    let settings = rect("open-preferences");
                    let bell = rect(crate::shell::notices::ANCHOR);
                    if width == 900.0 {
                        assert_eq!(divider[3], settings[3]);
                        assert_eq!(new_btn[1] + new_btn[3], bar[3]);
                        continue;
                    }

                    // Baseline spans the entire bar width at the very bottom.
                    assert_eq!(baseline, [0.0, bar[3] - 1.0, width, 1.0]);
                    // Active tab merges with the bottom edge of the bar.
                    assert_eq!(tab[1] + tab[3], bar[3]);
                    // Touch controls (+, settings, bell) and divider stay strictly above the baseline
                    // and vertically centered in the lane above it.
                    for (name, r) in [
                        ("new", new_btn),
                        ("settings", settings),
                        ("bell", bell),
                        ("divider", divider),
                    ] {
                        assert!(
                            r[1] >= bar[1] && r[1] + r[3] <= baseline[1],
                            "{locale} w={width} dark={dark}: {name}={r:?} must sit above baseline={baseline:?}"
                        );
                    }
                    assert_eq!(new_btn[1], settings[1]);
                    assert_eq!(settings[1], bell[1]);
                    assert!(
                        divider[3] < settings[3] && divider[1] > settings[1],
                        "divider {divider:?} must sit compactly centered relative to touch actions {settings:?}"
                    );
                    // Clean horizontal inset from both screen edges and positive gap between tab and +.
                    let rtl = catalogue::direction(locale) == "rtl";
                    if rtl {
                        assert!(tab[0] + tab[2] < width);
                        assert!(new_btn[0] + new_btn[2] < tab[0]);
                        assert!(bell[0] > 0.0);
                    } else {
                        assert!(tab[0] > 0.0);
                        assert!(new_btn[0] > tab[0] + tab[2]);
                        assert!(bell[0] + bell[2] < width);
                    }
                }
            }
        }
    }
}
