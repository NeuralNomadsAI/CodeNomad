//! Notification history popover, filter toolbar, date groups and items aligned with Solid `toast-history-panel.tsx`.
use crate::{
    Length, Space,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{Align, Color, El, Icon, ScrollSpec, Side, TextStyle, Tx, col, el, icon, row, text};
use std::rc::Rc;

const MOBILE_BREAKPOINT: f32 = 720.0;
const DESKTOP_WIDTH: f32 = 380.0;
const INDICATOR_SIZE: f32 = 6.0;
const HEADER_ICON_SIZE: f32 = 14.0;
const ACTION_ICON_SIZE: f32 = 14.0;
const ITEM_ACTION_ICON_SIZE: f32 = 12.0;
const EMPTY_ICON_SIZE: f32 = 24.0;
const BADGE_HEIGHT: f32 = 16.0;

// Lucide Trash2 matching Solid `toast-history-panel.tsx` Clear all icon button.
static TRASH_2: Icon = Icon {
    name: "lucide-trash-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></g>"#,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl Variant {
    fn indicator_token(self) -> &'static str {
        match self {
            Self::Info => "accent-primary",
            Self::Success => "status-success",
            Self::Warning => "status-warning",
            Self::Error => "status-error",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Info,
    Success,
    Warning,
    Error,
}

impl Filter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Info,
        Self::Success,
        Self::Warning,
        Self::Error,
    ];

    pub const fn matches(self, variant: Variant) -> bool {
        match self {
            Self::All => true,
            Self::Info => matches!(variant, Variant::Info),
            Self::Success => matches!(variant, Variant::Success),
            Self::Warning => matches!(variant, Variant::Warning),
            Self::Error => matches!(variant, Variant::Error),
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::All => "toastHistory.filter.all",
            Self::Info => "toastHistory.filter.info",
            Self::Success => "toastHistory.filter.success",
            Self::Warning => "toastHistory.filter.warning",
            Self::Error => "toastHistory.filter.error",
        }
    }

    pub const fn key_suffix(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateGroup {
    Today,
    Yesterday,
    Earlier,
}

impl DateGroup {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Today => "toastHistory.today",
            Self::Yesterday => "toastHistory.yesterday",
            Self::Earlier => "toastHistory.earlier",
        }
    }

    pub const fn key_suffix(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Yesterday => "yesterday",
            Self::Earlier => "earlier",
        }
    }
}

pub struct HistoryChrome<'a> {
    pub title: &'a str,
    pub unread_badge: Option<(String, String)>,
    pub close_control: El,
    pub actions_toolbar: Option<El>,
    pub filter_toolbar: Option<El>,
}

pub struct HistoryItem<'a> {
    pub id: u64,
    pub variant: Variant,
    pub title: &'a str,
    pub body: &'a str,
    pub time: &'a str,
    pub read: bool,
    pub reveal_delete: bool,
    pub read_label: &'a str,
    pub delete_label: &'a str,
}

pub fn is_mobile_viewport(width: f32) -> bool {
    width > 0.0 && width <= MOBILE_BREAKPOINT
}

pub struct HistoryAction<'a, S> {
    pub label: &'a str,
    pub invoke: Box<dyn Fn(&mut S, &mut Tx)>,
}

pub fn history<S: 'static>(
    chrome: HistoryChrome<'_>,
    body_items: impl IntoIterator<Item = El>,
    viewport: (f32, f32),
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let mobile = is_mobile_viewport(viewport.0);
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let lg = t.space(Space::Lg).px();
    let chrome_h = t.length(Length::Chrome).px();
    let control_h = t.length(Length::Control).px();
    let title_size = t.number("font-size-sm").px();
    let title_lh = (title_size * t.number("line-height-tight").px()).ceil();

    let mut header_left = row()
        .center_y()
        .gap(sm)
        .min_w(0.0)
        .shrink()
        .child(
            icon(&super::super::icons::BELL, HEADER_ICON_SIZE)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            text(chrome.title)
                .font(TextStyle::new(title_size, 500.0).lh(title_lh))
                .color(t.color("text-primary"))
                .truncate()
                .min_w(0.0)
                .shrink()
                .role("heading"),
        );
    if let Some((count_text, aria_label)) = chrome.unread_badge {
        header_left = header_left.child(
            row()
                .key("notification-history-unread-badge")
                .min_w(BADGE_HEIGHT)
                .h(BADGE_HEIGHT)
                .px(xs)
                .center()
                .fill(t.color("accent-primary"))
                .label(aria_label)
                .child(
                    text(count_text)
                        .font(TextStyle::new(10.0, 500.0).lh(10.0))
                        .color(t.color("text-on-accent"))
                        .a11y_hidden(),
                ),
        );
    }

    let header = row()
        .full_width()
        .min_h(chrome_h)
        .px(md)
        .py(xs)
        .center_y()
        .justify_between()
        .gap(sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(header_left)
        .child(chrome.close_control);

    let toolbar_rows = usize::from(chrome.actions_toolbar.is_some())
        + usize::from(chrome.filter_toolbar.is_some());
    let chrome_overhead = chrome_h + (toolbar_rows as f32) * (control_h + xs * 2.0) + 4.0;

    let panel_max_h = if mobile {
        (viewport.1 * 0.80).max(160.0)
    } else {
        (viewport.1 - chrome_h - lg).max(160.0)
    };
    let list_max_h = (panel_max_h - chrome_overhead).max(120.0);

    let mut panel = col()
        .key("notification-history")
        .role("dialog")
        .label(chrome.title)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .child(header);
    if let Some(actions) = chrome.actions_toolbar {
        panel = panel.child(actions);
    }
    if let Some(filters) = chrome.filter_toolbar {
        panel = panel.child(filters);
    }
    panel = panel.child(
        col()
            .key("notification-history-list")
            .full_width()
            .max_h(list_max_h)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(body_items),
    );

    let k = crate::kit(layout::dark());
    let panel = k.elevate(panel, &k.elevation.floating);
    if mobile {
        panel
            .w(viewport.0)
            .max_h(panel_max_h)
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .modal_tx(true, close)
            .raise()
    } else {
        panel
            .w((viewport.0 - md * 2.0).max(0.0).min(DESKTOP_WIDTH))
            .max_h(panel_max_h)
            .anchored_fit(super::ANCHOR, Side::Bottom, Align::End, sm)
            .modal_tx(true, close)
            .raise()
    }
}

pub fn actions_toolbar<S: 'static>(
    has_items: bool,
    has_unread: bool,
    mark_all_label: &str,
    clear_all_label: &str,
    settings_label: &str,
    on_mark_all: impl Fn(&mut S, &mut Tx) + 'static,
    on_clear_all: impl Fn(&mut S, &mut Tx) + 'static,
    on_settings: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let control_h = t.length(Length::Control).px();
    let btn_h = t.length(Length::ControlSmall).px();
    let font_size = t.number("font-size-xs").px();
    let font_lh = (font_size * t.number("line-height-tight").px()).ceil();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();

    let mut bar = row()
        .key("notification-actions-toolbar")
        .full_width()
        .min_h(control_h)
        .px(md)
        .py(xs)
        .center_y()
        .justify_end()
        .gap(xs)
        .wrap()
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"));

    if has_items {
        let mut mark_btn = row()
            .key("notification-mark-all-read")
            .role("button")
            .focusable(true)
            .aria_disabled(!has_unread)
            .label(mark_all_label)
            .help(mark_all_label)
            .min_h(btn_h)
            .px(sm)
            .center()
            .border(1.0, t.color("border-base"))
            .fill(Color::TRANSPARENT)
            .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
            .child(
                text(mark_all_label)
                    .font(TextStyle::new(font_size, 500.0).lh(font_lh))
                    .color(t.color("text-secondary")),
            );
        if has_unread {
            let act = Rc::new(on_mark_all);
            let press = act.clone();
            mark_btn = mark_btn
                .hover(t.color("surface-interactive-hover"))
                .on_press_tx(move |s, tx| press(s, tx))
                .on_key(enter_action(act));
        } else {
            mark_btn = mark_btn.opacity(0.5);
        }

        let clear_act = Rc::new(on_clear_all);
        let clear_press = clear_act.clone();
        let clear_btn = row()
            .key("notification-clear-all")
            .role("button")
            .focusable(true)
            .label(clear_all_label)
            .help(clear_all_label)
            .size(btn_h, btn_h)
            .center()
            .fill(Color::TRANSPARENT)
            .hover(mix_srgb(
                t.color("surface-secondary"),
                t.color("status-error"),
                0.10,
            ))
            .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
            .on_press_tx(move |s, tx| clear_press(s, tx))
            .on_key(enter_action(clear_act))
            .child(
                icon(&TRASH_2, ACTION_ICON_SIZE)
                    .color(t.color("status-error"))
                    .a11y_hidden(),
            );

        bar = bar.child(mark_btn).child(clear_btn);
    }

    let settings_act = Rc::new(on_settings);
    let settings_press = settings_act.clone();
    let settings_btn = row()
        .key("notification-open-settings")
        .role("button")
        .focusable(true)
        .label(settings_label)
        .help(settings_label)
        .size(btn_h, btn_h)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(t.color("surface-interactive-hover"))
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| settings_press(s, tx))
        .on_key(enter_action(settings_act))
        .child(
            icon(&super::super::icons::SETTINGS, ACTION_ICON_SIZE)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );

    bar.child(settings_btn)
}

pub fn filter_bar<S: 'static>(
    group_label: &str,
    active: Filter,
    labels: [(Filter, &str); 5],
    select: impl Fn(&mut S, Filter, &mut Tx) + Clone + 'static,
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let control_h = t.length(Length::Control).px();
    let btn_h = t.length(Length::ControlSmall).px();
    let font_size = t.number("font-size-xs").px();
    let font_lh = (font_size * t.number("line-height-tight").px()).ceil();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();

    let filter_px = (xs + 2.0).min(sm);
    row()
        .key("notification-filter-bar")
        .role("group")
        .label(group_label)
        .full_width()
        .min_h(control_h)
        .px(md)
        .py(xs)
        .center_y()
        .gap(xs)
        .wrap()
        .fill(t.color("surface-subtle"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .children(labels.into_iter().map(|(filter, label)| {
            let is_active = filter == active;
            let select_press = select.clone();
            let select_key = select.clone();
            let act = Rc::new(move |s: &mut S, tx: &mut Tx| select_key(s, filter, tx));
            row()
                .key(format!("notification-filter-{}", filter.key_suffix()))
                .role("button")
                .focusable(true)
                .checked(is_active)
                .label(label)
                .min_h(btn_h)
                .px(filter_px)
                .center()
                .fill(if is_active {
                    t.color("selection-neutral-strong-bg")
                } else {
                    Color::TRANSPARENT
                })
                .hover(if is_active {
                    t.color("selection-neutral-strong-bg")
                } else {
                    t.color("surface-interactive-hover")
                })
                .border(
                    1.0,
                    t.color(if is_active {
                        "border-divider"
                    } else {
                        "border-base"
                    }),
                )
                .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
                .on_press_tx(move |s, tx| select_press(s, filter, tx))
                .on_key(enter_action(act))
                .child(
                    text(label)
                        .font(TextStyle::new(font_size, 500.0).lh(font_lh))
                        .color(t.color(if is_active {
                            "text-primary"
                        } else {
                            "text-secondary"
                        })),
                )
        }))
}

pub fn empty_state(message: &str, key: &'static str) -> El {
    let t = tokens(layout::dark());
    // Solid's `text-[var(--font-size-xs)]` is treated as an invalid color under Tailwind 3,
    // so the message renders at inherited `--font-size-base`.
    let font_size = t.number("font-size-base").px();
    let font_lh = (font_size * t.number("line-height-normal").px()).ceil();
    col()
        .key(key)
        .full_width()
        .pad(Space::Lg)
        .center()
        .gap(t.space(Space::Sm).px())
        .child(
            icon(&super::super::icons::BELL, EMPTY_ICON_SIZE)
                .color(t.color("text-secondary").alpha(0.4))
                .a11y_hidden(),
        )
        .child(
            text(message)
                .font(TextStyle::new(font_size, 400.0).lh(font_lh))
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        )
}

pub fn group_section(
    group: DateGroup,
    occurrence: usize,
    label: &str,
    items: impl IntoIterator<Item = El>,
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let key = if occurrence == 0 {
        format!("notification-group-{}", group.key_suffix())
    } else {
        format!("notification-group-{}-{occurrence}", group.key_suffix())
    };
    col()
        .key(key)
        .full_width()
        .px(sm)
        .py(xs)
        .child(
            row().full_width().px(xs).py(xs).child(
                text(label.to_uppercase())
                    .font(TextStyle::new(10.0, 500.0).lh(14.0))
                    .color(t.color("text-muted"))
                    .label(label),
            ),
        )
        .child(col().full_width().role("list").children(items))
}

pub fn history_item<S: 'static>(
    item: HistoryItem<'_>,
    action: Option<HistoryAction<'_, S>>,
    on_read: impl Fn(&mut S, &mut Tx) + 'static,
    on_delete: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let btn_h = t.length(Length::ControlSmall).px();
    // Solid's `text-[var(--font-size-xs)]` is parsed as `color` by Tailwind 3 (invalid at
    // computed-value time), so item titles and bodies actually render at `--font-size-base`
    // and bodies inherit `text-primary`.
    let font_size = t.number("font-size-base").px();
    let font_lh = (font_size * t.number("line-height-normal").px()).ceil();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();

    // Solid's `<li class="toast-history-item bg-transparent">` keeps all rows transparent at rest
    // (Tailwind utilities override `.toast-history-item-unread`), while `.toast-history-item-unread:hover`
    // applies the 8% sRGB accent hover tint.
    let hover_bg = if item.read {
        t.color("surface-interactive-hover")
    } else {
        mix_srgb(t.color("surface-overlay"), t.color("accent-primary"), 0.08)
    };

    let indicator = el()
        .key(format!("notification-indicator-{}", item.id))
        .size(INDICATOR_SIZE, INDICATOR_SIZE)
        .mt(6.0)
        .fill(t.color(item.variant.indicator_token()))
        .a11y_hidden();

    let mut header_row = row().full_width().center_y().gap(sm);
    if !item.read {
        header_row = header_row.child(
            el().key(format!("notification-unread-dot-{}", item.id))
                .size(INDICATOR_SIZE, INDICATOR_SIZE)
                .fill(t.color("accent-primary"))
                .a11y_hidden(),
        );
    }
    if !item.title.is_empty() {
        header_row = header_row.child(
            text(item.title)
                .font(TextStyle::new(font_size, 500.0).lh(font_lh))
                .color(t.color("text-primary"))
                .wrap_anywhere()
                .min_w(0.0)
                .shrink(),
        );
    }
    if !item.time.is_empty() {
        header_row = header_row.child(
            text(item.time)
                .key(format!("notification-time-{}", item.id))
                .font(TextStyle::new(10.0, 400.0).lh(14.0))
                .color(t.color("text-muted")),
        );
    }

    let read_act = Rc::new(on_read);
    let read_press = read_act.clone();
    let read_surface = col()
        .key(format!("notification-read-{}", item.id))
        .role("button")
        .focusable(true)
        .label(item.read_label)
        .full_width()
        .min_w(0.0)
        .gap(2.0)
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| read_press(s, tx))
        .on_key(enter_action(read_act))
        .child(header_row)
        .child(
            text(item.body)
                .font(TextStyle::new(font_size, 400.0).lh(font_lh))
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        );

    let mut copy_col = col().grow(1.0).min_w(0.0).gap(xs).child(read_surface);
    if let Some(action) = action {
        let invoke = Rc::new(action.invoke);
        let press = invoke.clone();
        let key_act = Rc::new(move |s: &mut S, tx: &mut Tx| (invoke)(s, tx));
        copy_col = copy_col.child(
            row()
                .key(format!("notification-action-{}", item.id))
                .role("button")
                .focusable(true)
                .label(action.label)
                .center_y()
                .gap(xs)
                .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
                .on_press_tx(move |s, tx| (press)(s, tx))
                .on_key(enter_action(key_act))
                .child(
                    icon(
                        &crate::file_row_actions::icons::EXTERNAL_LINK,
                        ITEM_ACTION_ICON_SIZE,
                    )
                    .color(t.color("accent-primary"))
                    .a11y_hidden(),
                )
                .child(
                    text(action.label)
                        .font(TextStyle::new(10.0, 500.0).lh(14.0))
                        .color(t.color("accent-primary"))
                        .wrap_anywhere(),
                ),
        );
    }

    let delete_act = Rc::new(on_delete);
    let delete_press = delete_act.clone();
    let delete_btn = row()
        .key(format!("notification-dismiss-{}", item.id))
        .role("button")
        .focusable(true)
        .label(item.delete_label)
        .help(item.delete_label)
        .size(btn_h, btn_h)
        .center()
        .hover_group()
        .fill(Color::TRANSPARENT)
        .hover(t.color("status-error").alpha(0.15))
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| delete_press(s, tx))
        .on_key(enter_action(delete_act))
        .child(
            icon(&crate::window_control::CLOSE, ITEM_ACTION_ICON_SIZE)
                .color(t.color("text-muted"))
                .group_color(t.color("status-error"))
                .a11y_hidden(),
        );
    let delete_wrap = row()
        .key(format!("notification-dismiss-wrap-{}", item.id))
        .group_opacity(if item.reveal_delete { 1.0 } else { 0.0 }, 1.0)
        .child(delete_btn);

    row()
        .key(format!("notification-{}", item.id))
        .role("listitem")
        .full_width()
        .items_start()
        .gap(sm)
        .px(xs)
        .py(sm)
        .hover_group()
        .fill(Color::TRANSPARENT)
        .hover(hover_bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(indicator)
        .child(copy_col)
        .child(delete_wrap)
}

fn linear_to_srgb(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_to_linear(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// CSS `color-mix(in srgb, overlay <weight>, base)` parity.
fn mix_srgb(base: Color, overlay: Color, weight: f32) -> Color {
    let w = weight.clamp(0.0, 1.0);
    let mix_channel =
        |a: f32, b: f32| srgb_to_linear(linear_to_srgb(a) * (1.0 - w) + linear_to_srgb(b) * w);
    Color {
        r: mix_channel(base.r, overlay.r),
        g: mix_channel(base.g, overlay.g),
        b: mix_channel(base.b, overlay.b),
        a: base.a * (1.0 - w) + overlay.a * w,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_unread_srgb_hover_mix_stays_subtle_like_css_color_mix() {
        let dark = tokens(true);
        let overlay = dark.color("surface-overlay");
        let accent = dark.color("accent-primary");
        let srgb_mixed = mix_srgb(overlay, accent, 0.08);
        let linear_mixed = overlay.mix(accent, 0.08);
        // 8% sRGB mix on a dark surface shifts the encoded blue channel by ~8% of the delta,
        // staying far subtler than linear-light mixing.
        let delta_srgb = linear_to_srgb(srgb_mixed.b) - linear_to_srgb(overlay.b);
        let expected = (linear_to_srgb(accent.b) - linear_to_srgb(overlay.b)) * 0.08;
        assert!((delta_srgb - expected).abs() < 0.002);
        assert!(linear_to_srgb(srgb_mixed.b) < linear_to_srgb(linear_mixed.b) - 0.05);
    }

    #[test]
    fn desktop_delete_button_hides_at_rest_and_reveals_on_hover_or_keyboard_focus() {
        fn view(reveal_delete: &bool, _: &mut rune::Cx<bool>) -> El {
            col().w_full().h_full().child(history_item::<bool>(
                HistoryItem {
                    id: 7,
                    variant: Variant::Info,
                    title: "Title",
                    body: "Body copy",
                    time: "15:20",
                    read: false,
                    reveal_delete: *reveal_delete,
                    read_label: "Title",
                    delete_label: "Delete notification",
                },
                None,
                |_, _| {},
                |_, _| {},
            ))
        }

        let wrap_opacity = |rt: &rune::Runtime<bool>| {
            rt.elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("notification-dismiss-wrap-7"))
                .expect("delete wrapper")
                .opacity
        };

        let mut rt = rune::Runtime::new(false, view, (380.0, 120.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        rt.pointer_move(360.0, 110.0);
        rt.frame(1.0);
        assert_eq!(wrap_opacity(&rt), 0.0, "desktop delete must hide at rest");

        // Hover row body -> reveals delete button
        let row_rect = rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("notification-7"))
            .expect("row")
            .rect;
        rt.pointer_move(row_rect[0] + 20.0, row_rect[1] + 12.0);
        rt.frame(2.0);
        assert_eq!(
            wrap_opacity(&rt),
            1.0,
            "row hover must reveal delete button"
        );

        // Move pointer away, then focus via keyboard -> reveals delete button
        rt.pointer_move(360.0, 110.0);
        rt.frame(3.0);
        assert_eq!(wrap_opacity(&rt), 0.0);

        rt.update(|_, tx| tx.focus("notification-read-7", true));
        rt.frame(4.0);
        assert_eq!(
            wrap_opacity(&rt),
            1.0,
            "keyboard focus inside row must reveal delete button"
        );

        rt.update(|_, tx| tx.focus("notification-dismiss-7", true));
        rt.frame(5.0);
        assert_eq!(
            wrap_opacity(&rt),
            1.0,
            "keyboard focus on delete button must keep it visible"
        );

        // Touch / mobile mode keeps delete button visible at rest
        let mut mobile = rune::Runtime::new(true, view, (380.0, 120.0), rune::Env::new(false, 1.0));
        mobile.frame(0.0);
        mobile.pointer_move(360.0, 110.0);
        mobile.frame(1.0);
        assert_eq!(
            wrap_opacity(&mobile),
            1.0,
            "touch/mobile delete button must stay visible at rest"
        );
    }
}
