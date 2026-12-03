use super::{
    ProjectTab, TabContext,
    actions::{TOUCH_BAR_TARGET, bar_button},
    item::{TabDragWiring, tab_with_help},
    scroll,
};
use crate::{
    Length, catalogue,
    icons::PLUS,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, Tx};
use std::{rc::Rc, sync::Arc};

const COMPACT_BAR_WIDTH: f32 = 640.0;

pub struct StripInteraction<'a, S> {
    pub state: &'a scroll::TabStripState,
    pub state_mut: fn(&mut S) -> &mut scroll::TabStripState,
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
    pub can_reorder: bool,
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
