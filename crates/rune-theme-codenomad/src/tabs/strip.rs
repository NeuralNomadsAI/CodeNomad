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
    if compact {
        new = new.fill(Color::TRANSPARENT);
    }
    if let Some(on_context) = interaction.as_ref().and_then(|ix| ix.on_new_context) {
        new = new
            .has_popup(rune::HasPopup::Dialog)
            .on_secondary_press(move |s, _, tx| on_context(s, tx));
        new = rune::row()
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
    let drag_preview = interaction
        .as_ref()
        .and_then(|ix| ix.state.drag_preview_for(&ids, rtl));
    let mut items = Vec::with_capacity(tabs.len());
    for (i, descriptor) in tabs.iter().enumerate() {
        let (select, close) = (select.clone(), close.clone());
        let selected = active == Some(descriptor.id);
        let drag_wiring =
            interaction.as_ref().map(|ix| {
                let tab_rect = ix.state.tab_rect(descriptor.id);
                let close_rect = ix.state.close_rect(descriptor.id);
                let dragging = drag_preview
                    .as_ref()
                    .is_some_and(|p| p.tab_id == descriptor.id);
                let offset_x = drag_preview
                    .as_ref()
                    .map_or(0.0, |p| p.offset_for(descriptor.id, i));
                let on_drag: Option<Rc<dyn Fn(&mut S, &mut rune::Drag, &mut Tx)>> =
                    (ix.can_reorder && tabs.len() > 1).then(|| {
                        let state_mut = ix.state_mut;
                        let on_move = ix.on_move.clone();
                        let on_activate = raw_select.clone();
                        let tab_id = descriptor.id.to_owned();
                        let tab_ids = ids.clone();
                        Rc::new(move |s: &mut S, drag: &mut rune::Drag, tx: &mut Tx| {
                            match (state_mut)(s).handle_tab_drag(&tab_id, &tab_ids, rtl, drag, tx) {
                                scroll::TabDragOutcome::None => {}
                                scroll::TabDragOutcome::Activate(id) => {
                                    on_activate(s, &id, tx);
                                    tx.scroll_into_view_in(scroll::SCROLL_KEY, format!("t-{id}"));
                                }
                                scroll::TabDragOutcome::Reorder {
                                    from,
                                    target,
                                    after,
                                } => {
                                    on_move(s, &from, &target, after, tx);
                                }
                            }
                        }) as Rc<dyn Fn(&mut S, &mut rune::Drag, &mut Tx)>
                    });
                TabDragWiring {
                    tab_rect,
                    close_rect,
                    dragging,
                    offset_x,
                    on_drag,
                }
            });
        items.push(tab_with_interaction(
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
    let active_index = tabs
        .iter()
        .position(|tab| Some(tab.id) == active)
        .unwrap_or(0);
    let key_reorder = interaction
        .as_ref()
        .filter(|ix| ix.can_reorder)
        .map(|ix| (ix.state_mut, ix.on_move.clone()));
    let key_cancel = interaction.as_ref().map(|ix| ix.state_mut);
    let key_can_select = interaction.as_ref().map(|ix| ix.can_select);
    let list = rune::row()
        .key("project-tabs-list")
        .role("tablist")
        .label(word("instanceShell.rightPanel.customize.tabs"))
        .focus_group()
        .items_center()
        .children(items)
        .on_key(move |s, event, tx| {
            let current_idx = tx
                .focused()
                .and_then(|key| key.strip_prefix("t-").or_else(|| key.strip_prefix("c-")))
                .and_then(|id| ids.iter().position(|entry| entry == id))
                .unwrap_or(active_index);
            match scroll::resolve_tab_key(
                &event,
                current_idx,
                ids.len(),
                rtl,
                key_reorder.is_some(),
                false,
            ) {
                scroll::TabKeyAction::None => false,
                scroll::TabKeyAction::CancelDrag => {
                    key_cancel.is_some_and(|state_mut| (state_mut)(s).cancel_drag())
                }
                scroll::TabKeyAction::Consume => true,
                scroll::TabKeyAction::Move {
                    from,
                    target,
                    after,
                } => {
                    if let Some((state_mut, ref on_move)) = key_reorder {
                        (state_mut)(s).cancel_drag();
                        let moved_id = ids[from].clone();
                        on_move(s, &moved_id, &ids[target], after, tx);
                        let key = format!("t-{moved_id}");
                        tx.focus(key.clone(), true);
                        tx.scroll_into_view_in(scroll::SCROLL_KEY, key);
                    }
                    true
                }
                scroll::TabKeyAction::Select { index, .. } => {
                    if key_can_select.is_some_and(|can| !can(s)) {
                        return true;
                    }
                    select(s, &ids[index], tx);
                    let key = format!("t-{}", ids[index]);
                    tx.focus(key.clone(), true);
                    tx.scroll_into_view_in(scroll::SCROLL_KEY, key);
                    true
                }
            }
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
    let bar_rect = interaction.as_ref().map(|ix| ix.state.bar_rect().clone());
    let lane = scroll::scrollbar_lane(dark);
    let scroller_height = strip_height + lane;
    let scroller = scroll::horizontal_scroller(
        dark,
        rtl,
        strip_height,
        scroll::SCROLL_KEY,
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
        .child(rune::el().grow(1.0).shrink().min_w(0.0))
        .child(if compact {
            actions_row.mb(touch_margin)
        } else {
            actions_row
        })
        .locale_direction(locale)
}
