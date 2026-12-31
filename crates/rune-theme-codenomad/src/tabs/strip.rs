use super::{
    ProjectTab, TabContext,
    actions::{TOUCH_BAR_TARGET, bar_button},
    item::{TabDragWiring, tab_with_interaction},
    scroll,
};
use crate::{
    Length, catalogue,
    icons::PLUS,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, Tx};
use std::rc::Rc;

const COMPACT_BAR_WIDTH: f32 = 640.0;

pub struct StripInteraction<'a, S> {
    pub state: &'a scroll::TabStripState,
    pub state_mut: fn(&mut S) -> &mut scroll::TabStripState,
    pub can_reorder: bool,
    /// Whether a finger drives the strip: when a swipe scrolls it, a tab moves after a hold.
    pub finger: bool,
    pub can_select: fn(&S) -> bool,
    pub on_move: Rc<dyn Fn(&mut S, &str, &str, bool, &mut Tx)>,
    pub on_tab_context: Option<(&'a [&'a str], TabContext<S>)>,
    pub on_new_context: Option<fn(&mut S, &mut Tx)>,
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
fn strip_with_help<S: 'static>(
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
        cfg!(any(target_os = "android", target_os = "ios")),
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
        cfg!(any(target_os = "android", target_os = "ios")),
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
pub(super) fn new_tab_button<S: 'static>(
    touch: bool,
    compact: bool,
    locale: &str,
    new_help: &str,
    new_size: f32,
    skip_tab: bool,
    on_new_context: Option<fn(&mut S, &mut Tx)>,
    on_new: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let word = |key| catalogue::message(locale, key).expect("generated tab catalogue key");
    let mut new = bar_button(
        &PLUS,
        word("instanceTabs.new.ariaLabel"),
        new_help,
        new_size,
        on_new,
    )
    .key("project-tabs-new")
    .tab_index(if skip_tab { -1 } else { 0 });
    if compact {
        new = new.fill(Color::TRANSPARENT);
    }
    if let Some(on_context) = on_new_context {
        new = new
            .has_popup(rune::HasPopup::Dialog)
            .on_secondary_press(move |s, _, tx| on_context(s, tx));
        new = rune::row()
            .key("project-tabs-new-group")
            .size(new_size, new_size)
            .child(new)
            .child(super::actions::new_tab_menu(
                word("newInstanceLauncher.recentTitle"),
                touch,
                on_context,
            ));
    }
    if compact {
        new = new.mx(t.space(crate::Space::Xs).px());
    }
    new
}

pub(super) fn trailing_actions_row(actions: Vec<El>, divider_height: f32) -> El {
    let t = tokens(layout::dark());
    if actions.is_empty() {
        rune::row().key("project-tabs-actions").items_center()
    } else {
        rune::row()
            .key("project-tabs-actions")
            .items_center()
            .gap(t.space(crate::Space::Sm).px())
            .child(
                crate::primitives::vertical_divider_with("border-base")
                    .key("project-tabs-actions-divider")
                    .w(t.metric("tabActive", "borderTopWidth").px())
                    .h(divider_height)
                    .a11y_hidden(),
            )
            .child(
                rune::row()
                    .items_center()
                    .gap(t.space(crate::Space::Xs).px())
                    .children(actions),
            )
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn strip_inner<S: 'static>(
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
    let new = new_tab_button(
        touch,
        compact,
        locale,
        new_help,
        new_size,
        skip_tab,
        interaction.as_ref().and_then(|ix| ix.on_new_context),
        on_new,
    );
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
        raw_select.clone()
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
    let scroll_key = interaction
        .as_ref()
        .map_or(scroll::SCROLL_KEY, |ix| ix.state.scroll_key());
    let drag_preview = interaction
        .as_ref()
        .and_then(|ix| ix.state.drag_preview_for(&ids, rtl));
    let tab_count = tabs.len();
    let mut items = Vec::with_capacity(tab_count);
    for (i, descriptor) in tabs.iter().enumerate() {
        let (select, close) = (select.clone(), close.clone());
        let selected = active == Some(descriptor.id);
        let context = interaction.as_ref().and_then(|ix| {
            let (ids, open) = ix.on_tab_context.as_ref()?;
            ids.contains(&descriptor.id).then(|| open.clone())
        });
        let drag_wiring = interaction.as_ref().map(|ix| {
            let tab_rect = ix.state.tab_rect(descriptor.id);
            let close_rect = ix.state.close_rect(descriptor.id);
            let dragging = drag_preview
                .as_ref()
                .is_some_and(|p| p.tab_id == descriptor.id);
            let offset_x = drag_preview
                .as_ref()
                .map_or(0.0, |p| p.offset_for(descriptor.id, i));
            let can_reorder = ix.can_reorder && tab_count > 1;
            let on_drag = |activate| {
                scroll::tab_drag_handler(
                    ix.state_mut,
                    descriptor.id.to_owned(),
                    ids.clone(),
                    rtl,
                    scroll_key,
                    format!("t-{}", descriptor.id),
                    false,
                    activate,
                    ix.on_move.clone(),
                )
            };
            let select = raw_select.clone();
            let select: TabContext<S> = Rc::new(move |s, id, _, tx| select(s, id, tx));
            // Released where it was held, a tab opens its menu.
            let on_hold = (can_reorder && ix.finger).then(|| {
                let menu = context.clone().unwrap_or_else(|| select.clone());
                scroll::tab_hold_handler(ix.state_mut, on_drag(menu))
            });
            let on_drag =
                (can_reorder && !(ix.finger && ix.state.overflows())).then(|| on_drag(select));
            TabDragWiring {
                tab_rect,
                close_rect,
                dragging,
                offset_x,
                on_drag,
                on_hold,
            }
        });
        items.push(tab_with_interaction(
            locale,
            descriptor,
            i,
            tab_count,
            selected,
            if selected {
                active_close_help
            } else {
                close_label
            },
            skip_tab,
            drag_wiring,
            context,
            move |s, id, tx| select(s, id, tx),
            move |s, id, tx| close(s, id, tx),
        ));
    }
    let active_index = tabs
        .iter()
        .position(|tab| Some(tab.id) == active)
        .unwrap_or(0);
    let can_reorder = interaction.as_ref().is_some_and(|ix| ix.can_reorder);
    let list = scroll::attach_tab_list_keys(
        rune_kit::headless::tab_strip::aria_tab_list(
            rune::row().key("project-tabs-list"),
            word("instanceShell.rightPanel.customize.tabs"),
            None,
        )
        .items_center()
        .children(items),
        scroll::TabKeyConfig {
            ids,
            active_index,
            rtl,
            scroll_key,
            key_prefix: "t-",
            close_prefix: Some("c-"),
            activate_enter_space: false,
            state_mut: interaction.as_ref().map(|ix| ix.state_mut),
            can_reorder,
            can_select: interaction.as_ref().map(|ix| ix.can_select),
            on_select: Rc::new(move |s, _, id, tx| select(s, id, tx)),
            on_move: interaction
                .as_ref()
                .filter(|ix| ix.can_reorder)
                .map(|ix| ix.on_move.clone()),
        },
    );
    let baseline = t.metric("tabActive", "borderBottomWidth").px();
    let divider_height = if compact {
        t.length(Length::TouchCompact).px()
    } else {
        height
    };
    let actions_row = trailing_actions_row(actions.into_iter().collect(), divider_height);
    let bar_rect = interaction.as_ref().map(|ix| ix.state.bar_rect().clone());
    let lane = scroll::scrollbar_lane(dark);
    let scroller_height = strip_height + lane;
    let scroller = scroll::horizontal_scroller(
        dark,
        rtl,
        strip_height,
        scroll_key,
        list,
        interaction.as_ref().map(|ix| (ix.state, ix.state_mut)),
    );
    // Reserve only the thin scrollbar lane above the tabs (and matching inline-start margin).
    let bar_height = (t.length(Length::Chrome).px() + baseline + lane)
        .max(height + if compact { baseline } else { 0.0 })
        .max(scroller_height);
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
    if let Some(rect) = bar_rect {
        bar = bar.drawn_rect_into(&rect);
    }
    if compact {
        bar = bar.px(t.space(crate::Space::Xs).px());
    } else {
        bar = bar.pl(lane);
    }
    let touch_margin = (bar_height - new_size + baseline) / 2.0;
    bar.child(scroller)
        .child(new.mb(if compact {
            touch_margin
        } else {
            (height - new_size) / 2.0
        }))
        .child(
            rune::el()
                .key("project-tabs-spacer")
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(if compact {
            actions_row.mb(touch_margin)
        } else {
            actions_row
        })
        .locale_direction(locale)
}
