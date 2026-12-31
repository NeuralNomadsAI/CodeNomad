//! Compact project tab dropdown selector for phones, portrait tablets, and narrow windows.

use super::{
    ProjectTab, TabContext,
    actions::TOUCH_BAR_TARGET,
    item::{
        status_indicator, tab_a11y_description, tab_close_description, tab_help, tab_kind_icon,
    },
    scroll::TabStripState,
    strip::{new_tab_button, trailing_actions_row},
};
use crate::{
    Length, Space, TextRole, catalogue, disclosure,
    icon_button::IconButton,
    layout::{self, Layout},
    select::{
        TriggerAria, anchor_overlay, option_check_slot, option_row_colors, scroll_viewport,
        wire_trigger_aria,
    },
    shell::popover::{PopoverBorder, overlay_chrome},
    tokens,
};
use rune::{
    Cursor, Direction, El, HasPopup, Key, KeyHandler, Mods, Spring, Tx, col, icon, row, text,
};
use rune_kit::{
    Placement,
    headless::{Dismiss, scrim_key},
};
use std::rc::Rc;

pub const PICKER_TRIGGER: &str = "project-tabs-picker-trigger";
pub const PICKER_POPOVER: &str = "project-tabs-picker-popover";
pub const PICKER_LIST: &str = "project-tabs-picker-list";

const PICKER_KEY: &str = "project-tabs-picker";
const PICKER_MAX_HEIGHT: f32 = 440.0;

pub struct CompactBar<'a, S> {
    pub touch: bool,
    pub locale: &'a str,
    pub tabs: &'a [ProjectTab<'a>],
    pub active: Option<&'a str>,
    pub new_help: &'a str,
    pub skip_tab: bool,
    pub open: bool,
    pub on_new_context: Option<fn(&mut S, &mut Tx)>,
    pub on_active_context: Option<(&'a [&'a str], TabContext<S>)>,
    pub on_toggle: Rc<dyn Fn(&mut S, &mut Tx)>,
    pub on_new: Rc<dyn Fn(&mut S, &mut Tx)>,
    pub actions: Vec<El>,
}

pub struct CompactPicker<'a, S> {
    pub state: &'a TabStripState,
    pub touch: bool,
    pub locale: &'a str,
    pub tabs: &'a [ProjectTab<'a>],
    pub active: Option<&'a str>,
    pub active_close_help: &'a str,
    pub viewport_width: f32,
    pub context_ids: &'a [&'a str],
    pub on_tab_context: Option<TabContext<S>>,
    pub on_close_picker: Rc<dyn Fn(&mut S, &mut Tx)>,
    pub on_select: Rc<dyn Fn(&mut S, &str, &mut Tx)>,
    pub on_close: Rc<dyn Fn(&mut S, &str, &mut Tx)>,
}

pub fn compact_bar<S: 'static>(spec: CompactBar<'_, S>) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    let word = |key| catalogue::message(spec.locale, key).expect("generated tab catalogue key");
    let rtl = catalogue::direction(spec.locale) == "rtl";
    let new_size = if spec.touch {
        TOUCH_BAR_TARGET
    } else {
        t.length(Length::TouchCompact).px()
    };
    let control_h = if spec.touch { 40.0 } else { 32.0 };
    let baseline = t.metric("tabActive", "borderBottomWidth").px();
    let bar_h = (t.length(Length::Chrome).px() + baseline).max(new_size + baseline);
    let active_tab = spec
        .active
        .and_then(|id| spec.tabs.iter().find(|tab| tab.id == id))
        .or_else(|| spec.tabs.first());
    let current_title = active_tab.map(|tab| tab.title);
    let description = active_tab.and_then(|tab| tab_a11y_description(spec.locale, tab));
    let outline = t.metric("windowIconFocus", "outlineWidth").px();
    let mut visual = row()
        .h(control_h)
        .pl(8.0)
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .hover(t.color("surface-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .motion(Spring::NONE);
    if let Some(tab) = active_tab {
        if let Some(glyph) = tab_kind_icon(tab.kind) {
            visual = visual.child(
                icon(glyph, t.metric("tabGlyph", "width").px())
                    .color(t.color("text-primary"))
                    .a11y_hidden(),
            );
        }
        let title_font = t.with_weight(t.text(TextRole::Body), "font-weight-medium");
        let title_el = text(tab.title)
            .font(title_font)
            .color(t.color("text-primary"))
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .dir(Direction::Auto)
            .a11y_hidden();
        visual = visual.child(if rtl {
            title_el.truncate_head()
        } else {
            title_el.truncate()
        });
        if let Some(status) = tab.status {
            visual = visual.child(status_indicator(t, status));
        }
    } else {
        visual = visual.child(rune::el().grow(1.0).shrink().min_w(0.0));
    }
    visual = visual.child(disclosure::selector_chevron(spec.open, 14.0));

    let mut trigger = wire_trigger_aria(
        visual,
        TriggerAria {
            key: PICKER_TRIGGER.to_owned(),
            label: word("instanceShell.rightPanel.customize.tabs"),
            current: current_title,
            controls: Some(PICKER_POPOVER.to_owned()),
            open: spec.open,
            disabled: false,
            disabled_reason: None,
            help: active_tab.and_then(|tab| tab_help(spec.locale, tab)),
            description: description.as_deref(),
        },
    )
    .has_popup(HasPopup::Menu)
    .tab_index(if spec.skip_tab { -1 } else { 0 })
    .grow(1.0)
    .shrink()
    .min_w(0.0)
    .cursor(Cursor::Pointer);

    let can_open = !spec.tabs.is_empty();
    let open_now = spec.open;
    let toggle_press = Rc::clone(&spec.on_toggle);
    trigger = trigger.on_press(move |s: &mut S, tx: &mut Tx| {
        if can_open || open_now {
            toggle_press(s, tx);
        }
    });
    let toggle_key = spec.on_toggle;
    trigger = trigger.chain_on_key_handler(KeyHandler::from_erased(move |s, event, tx| {
        if open_now
            || !can_open
            || event.mods != Mods::default()
            || !matches!(event.key, Key::Down | Key::Up)
        {
            return false;
        }
        if !tx.key_repeat() {
            toggle_key(s.downcast::<S>(), tx);
        }
        true
    }));
    if let (Some(tab), Some((ctx_ids, on_ctx))) = (active_tab, spec.on_active_context)
        && ctx_ids.contains(&tab.id)
    {
        let active_id = tab.id.to_owned();
        trigger = trigger.on_secondary_press(move |s: &mut S, point, tx| {
            on_ctx(s, &active_id, (point.x, point.y), tx);
        });
    }

    let on_new = spec.on_new;
    let new_btn = new_tab_button(
        spec.touch,
        true,
        spec.locale,
        spec.new_help,
        new_size,
        spec.skip_tab,
        spec.on_new_context,
        move |s: &mut S, tx| on_new(s, tx),
    );
    let actions_row = trailing_actions_row(spec.actions, t.length(Length::TouchCompact).px());
    row()
        .key("project-tabs")
        .w_full()
        .h(bar_h)
        .min_h(bar_h)
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .child(
            rune::el()
                .key("project-tabs-baseline")
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .h(baseline)
                .fill(t.color("tab-border"))
                .inert()
                .a11y_hidden(),
        )
        .child(trigger)
        .child(new_btn)
        .child(actions_row)
        .locale_direction(spec.locale)
}

pub fn compact_picker_overlay<S: 'static>(spec: CompactPicker<'_, S>, layers: &mut Vec<El>) {
    let dark = layout::dark();
    let t = tokens(dark);
    let word = |key| catalogue::message(spec.locale, key).expect("generated tab catalogue key");
    let rtl = catalogue::direction(spec.locale) == "rtl";
    let close_label = word("instanceTab.actions.close.ariaLabel");
    let more_label = word("messageItem.actions.more");
    let row_h = if spec.touch { 44.0 } else { 36.0 };
    let btn_side = if spec.touch { 40.0 } else { 28.0 };
    let opt_font = t.text(TextRole::Body);
    let mut list = col()
        .key(PICKER_LIST)
        .full_width()
        .min_w(0.0)
        .padding(4.0)
        .items_stretch();

    let id_refs: Vec<&str> = spec.tabs.iter().map(|tab| tab.id).collect();
    spec.state.retain_tabs(&id_refs);
    let initial_focus = spec
        .active
        .and_then(|id| spec.tabs.iter().position(|tab| tab.id == id))
        .or_else(|| (!spec.tabs.is_empty()).then_some(0));

    for (index, tab) in spec.tabs.iter().enumerate() {
        let selected = spec.active == Some(tab.id);
        let (fill, hover) = option_row_colors(dark, selected, false, false);
        let title_el = text(tab.title)
            .font(opt_font.clone())
            .color(t.color("text-primary"))
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .dir(Direction::Auto)
            .a11y_hidden();
        let mut item = row()
            .key(format!("t-{}", tab.id))
            .role("menuitemradio")
            .checked(selected)
            .focusable(true)
            .label(tab.title)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(row_h)
            .pl(10.0)
            .pr(8.0)
            .gap(8.0)
            .center_y()
            .fill(fill)
            .cursor(Cursor::Pointer)
            .no_focus_ring()
            .focus_highlight(t.color("menu-item-hover-bg"));
        if let Some(hover) = hover {
            item = item.hover(hover);
        }
        if let Some(help) = tab_help(spec.locale, tab) {
            item = item.help(help);
        }
        if let Some(desc) = tab_a11y_description(spec.locale, tab) {
            item = item.description(desc);
        }
        if initial_focus == Some(index) {
            item = item.autofocus();
        }
        if let Some(glyph) = tab_kind_icon(tab.kind) {
            item = item.child(
                icon(glyph, t.metric("tabGlyph", "width").px())
                    .color(t.color("text-primary"))
                    .a11y_hidden(),
            );
        }
        item = item.child(if rtl {
            title_el.truncate_head()
        } else {
            title_el.truncate()
        });
        if let Some(status) = tab.status {
            item = item.child(status_indicator(t, status));
        }
        item = item.child(option_check_slot(dark, selected, false));

        let select_id = tab.id.to_owned();
        let on_select = Rc::clone(&spec.on_select);
        item = item.on_press(move |s: &mut S, tx: &mut Tx| on_select(s, &select_id, tx));

        let has_ctx = spec.on_tab_context.is_some() && spec.context_ids.contains(&tab.id);
        if has_ctx && let Some(on_ctx) = spec.on_tab_context.as_ref() {
            let ctx_id = tab.id.to_owned();
            let on_ctx = Rc::clone(on_ctx);
            item = item.on_secondary_press(move |s: &mut S, point, tx| {
                on_ctx(s, &ctx_id, (point.x, point.y), tx);
            });
        }

        let mut line = row()
            .full_width()
            .min_w(0.0)
            .items_center()
            .gap(2.0)
            .child(item);

        if has_ctx && let Some(on_ctx) = spec.on_tab_context.as_ref() {
            let ctx_id = tab.id.to_owned();
            let on_ctx = Rc::clone(on_ctx);
            let rect = spec.state.more_rect(tab.id);
            let rect_press = rect.clone();
            let more_btn = IconButton::action(&crate::shell::icons::MORE_HORIZONTAL, more_label)
                .size(btn_side)
                .icon_size(14.0)
                .help(more_label)
                .on_press_tx(move |s: &mut S, tx| {
                    let [x, y, w, h] = rect_press.get();
                    let point = if w > 0.0 || h > 0.0 {
                        (x + w * 0.5, y + h)
                    } else if let Some(ev) = tx.press_point() {
                        (ev.window_x, ev.window_y)
                    } else {
                        (0.0, 0.0)
                    };
                    on_ctx(s, &ctx_id, point, tx);
                })
                .build()
                .key(format!("m-{}", tab.id))
                .description(tab.title)
                .drawn_rect_into(&rect);
            line = line.child(more_btn);
        }

        if tab.closable {
            let close_id = tab.id.to_owned();
            let on_close = Rc::clone(&spec.on_close);
            let close_help = if selected {
                spec.active_close_help
            } else {
                close_label
            };
            let btn = IconButton::danger(&crate::icons::X_MARK, close_label)
                .size(btn_side)
                .icon_size(t.metric("tabCloseGlyph", "width").px())
                .help(close_help)
                .description(tab_close_description(spec.locale, tab, close_help))
                .on_press_tx(move |s: &mut S, tx| {
                    on_close(s, &close_id, tx);
                })
                .build()
                .key(format!("c-{}", tab.id));
            line = line.child(btn);
        }

        list = list.child(line);
    }

    let menu_w = if spec.viewport_width > 0.0 {
        (spec.viewport_width - 16.0).clamp(0.0, 360.0)
    } else {
        320.0
    };
    let popover = overlay_chrome(
        col()
            .key(PICKER_POPOVER)
            .role("menu")
            .label(word("instanceShell.rightPanel.customize.tabs"))
            .focus_group()
            .focus_return(PICKER_TRIGGER)
            .w(menu_w)
            .min_h(0.0)
            .shrink()
            .max_h(PICKER_MAX_HEIGHT)
            .child(scroll_viewport(PICKER_KEY, list)),
        dark,
        PopoverBorder::Base,
        false,
    )
    .locale_direction(spec.locale);
    let on_close_picker = spec.on_close_picker;
    let popover = Dismiss::modal_handler(
        scrim_key(PICKER_KEY),
        rune::TxHandler::new(move |s: &mut S, tx| {
            on_close_picker(s, tx);
        }),
    )
    .mount_anchored(popover, PICKER_TRIGGER, layers);
    layers.push(anchor_overlay(
        popover,
        PICKER_TRIGGER,
        Placement::BottomStart,
        t.popover_gap(),
        Some("application-shell"),
        false,
    ));
}
