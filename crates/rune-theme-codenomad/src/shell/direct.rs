//! Direct channel ("Fil direct") trigger button and integrated inbox -> thread panel.
use crate::{
    Length, Space, TextRole,
    button::{Button, ButtonSurface},
    chip::{Chip, ChipTone},
    floating_window::{self, FloatingWindow, ResizeEdge, WindowDrag, WindowResize},
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    timeline::icons as timeline_icons,
    tokens,
};
use rune::{El, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

pub const ANCHOR: &str = "direct-inbox-toggle";
pub const BADGE_KEY: &str = "direct-inbox-badge";
pub const PANEL_KEY: &str = "direct-panel";
pub const DRAG_HANDLE_KEY: &str = "direct-panel-drag";
pub const RESIZE_LEFT_KEY: &str = "direct-panel-resize-left";
pub const RESIZE_RIGHT_KEY: &str = "direct-panel-resize-right";
pub const CLOSE_KEY: &str = "direct-panel-close";
pub const BACK_KEY: &str = "direct-thread-back";
pub const REPLY_INPUT_KEY: &str = "direct-reply-input";
pub const REPLY_SEND_KEY: &str = "direct-reply-send";

const MOBILE_BREAKPOINT: f32 = 720.0;
pub const DESKTOP_MIN_WIDTH: f32 = 320.0;
pub const DESKTOP_WIDTH: f32 = 400.0;
pub const DESKTOP_MAX_WIDTH: f32 = 960.0;
const BADGE_HEIGHT: f32 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    NeedsReply,
}

impl Filter {
    pub const ALL: [Self; 2] = [Self::All, Self::NeedsReply];

    pub const fn key_suffix(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::NeedsReply => "needs-reply",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryTone {
    Pending,
    Delivered,
    Failed,
}

pub fn is_mobile_viewport(width: f32) -> bool {
    width > 0.0 && width <= MOBILE_BREAKPOINT
}

pub fn trigger<S: 'static>(
    label: &str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    compact: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::tabs::badged_bar_action(
        &super::icons::CONVERSATION,
        label,
        ANCHOR,
        BADGE_KEY,
        unread,
        open,
        touch,
        skip_tab,
        compact,
        invoke,
    )
}

pub struct PanelChrome<'a> {
    pub title: &'a str,
    pub subtitle_chip: Option<&'a str>,
    pub unread_badge: Option<(String, String)>,
    pub back_control: Option<El>,
    pub close_control: El,
    pub toolbar: Option<El>,
    pub footer: Option<El>,
    pub stick_bottom: bool,
}

pub fn back_button<S: 'static>(label: &str, invoke: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    let t = tokens(layout::dark());
    IconButton::action(&super::icons::BACK, label)
        .profile(IconButtonProfile::Compact)
        .key(BACK_KEY)
        .help(label)
        .mirror_in_rtl(true)
        .size(t.length(Length::ControlSmall).px())
        .icon_size(t.length(Length::Icon).px())
        .on_press_tx(invoke)
        .build()
}

pub fn resize_width(floating: &mut FloatingWindow, gesture: WindowResize, tx: &mut Tx) {
    let inset = tokens(layout::dark()).space(Space::Sm).px();
    floating.resize_width(
        gesture,
        DESKTOP_WIDTH,
        DESKTOP_MIN_WIDTH,
        DESKTOP_MAX_WIDTH,
        inset,
        tx,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn panel<S: 'static>(
    chrome: PanelChrome<'_>,
    body_items: impl IntoIterator<Item = El>,
    viewport: (f32, f32),
    rtl: bool,
    floating: &FloatingWindow,
    on_drag: impl Fn(&mut S, WindowDrag, &mut Tx) + 'static,
    on_resize: impl Fn(&mut S, WindowResize, &mut Tx) + Clone + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
    on_escape: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let lg = t.space(Space::Lg).px();
    let chrome_h = t.length(Length::Chrome).px();
    let control_h = t.length(Length::Control).px();
    let icon_size = t.length(Length::Icon).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1100.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 800.0 };
    let mobile = is_mobile_viewport(viewport.0);

    let mut title_row = row().center_y().gap(sm).min_w(0.0).grow(1.0);
    if chrome.back_control.is_none() {
        title_row = title_row.child(
            icon(&super::icons::CONVERSATION, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );
    }
    title_row = title_row.child(
        text(chrome.title)
            .font(t.text(TextRole::Title))
            .color(t.color("text-primary"))
            .truncate()
            .min_w(0.0)
            .shrink()
            .role("heading"),
    );
    if let Some(chip) = chrome.subtitle_chip {
        title_row = title_row.child(
            Chip::new(chip)
                .tone(ChipTone::Neutral)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if let Some((count_text, aria_label)) = chrome.unread_badge {
        title_row = title_row.child(
            Chip::new(count_text)
                .key("direct-panel-unread-badge")
                .tone(ChipTone::AccentSolid)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .a11y_label(aria_label)
                .hide_inner_text()
                .build()
                .min_w(BADGE_HEIGHT)
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    let title_part = if mobile {
        title_row
    } else {
        floating_window::drag_surface(title_row.key(DRAG_HANDLE_KEY).min_h(control_h), on_drag)
    };

    let mut header_left = row().center_y().gap(sm).min_w(0.0).grow(1.0);
    if let Some(back) = chrome.back_control {
        header_left = header_left.child(back);
    }
    header_left = header_left.child(title_part);

    let header = crate::window_frame::UtilityHeader::custom_heading(header_left)
        .surface(crate::window_frame::HeaderSurface::Chrome)
        .min_height_px(chrome_h)
        .pad_xy(Space::Md, Space::Xs)
        .close_control(chrome.close_control)
        .build();

    let overhead = chrome_h
        + if chrome.toolbar.is_some() {
            control_h + xs * 2.0
        } else {
            0.0
        }
        + if chrome.footer.is_some() {
            control_h + md * 2.0 + 16.0
        } else {
            0.0
        }
        + 4.0;
    let panel_max_h = if mobile {
        (vh * 0.80).max(200.0)
    } else {
        (vh - chrome_h - lg).max(220.0)
    };
    let list_max_h = (panel_max_h - overhead).max(120.0);

    let mut frame = crate::window_frame::WindowFrame::new(chrome.title)
        .key(PANEL_KEY)
        .header(header)
        .maybe_child(chrome.toolbar)
        .child(
            col()
                .key("direct-panel-body")
                .full_width()
                .max_h(list_max_h)
                .scroll(ScrollSpec {
                    stick_bottom: chrome.stick_bottom,
                })
                .children(body_items)
                .hover_scrollbar(),
        )
        .maybe_child(chrome.footer)
        .elevation(crate::window_frame::WindowElevation::Floating)
        .build();

    if let Some(escape_action) = on_escape {
        frame = frame.on_escape(move |s: &mut S, tx: &mut Tx| escape_action(s, tx));
    }

    if mobile {
        frame
            .w(viewport.0)
            .max_h(panel_max_h)
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .modal_tx(true, on_close)
            .raise()
    } else {
        let inset = sm;
        let width = floating.width_in(
            DESKTOP_WIDTH,
            DESKTOP_MIN_WIDTH,
            DESKTOP_MAX_WIDTH,
            vw,
            inset,
        );
        let default_top = (chrome_h + sm).min((vh - inset).max(inset));
        let default_left = if rtl { md } else { (vw - width - md).max(md) };
        let [left, top] = floating.pin_in([default_left, default_top], [vw, vh], width, inset);
        let resizable = frame
            .w(width)
            .max_h(panel_max_h)
            .child(floating_window::horizontal_resize_handle(
                RESIZE_LEFT_KEY,
                ResizeEdge::Left,
                on_resize.clone(),
            ))
            .child(floating_window::horizontal_resize_handle(
                RESIZE_RIGHT_KEY,
                ResizeEdge::Right,
                on_resize,
            ));
        floating
            .track_frame::<S>(resizable)
            .pin(Some(left), Some(top), None, None)
            .unmirrored()
            .modal_tx(true, on_close)
            .raise()
    }
}

pub fn filter_bar<S: 'static>(
    group_label: &str,
    active: Filter,
    labels: [(Filter, &str); 2],
    select: impl Fn(&mut S, Filter, &mut Tx) + Clone + 'static,
) -> El {
    crate::segmented::filter_bar(
        "direct-filter-bar",
        "direct-filter-",
        group_label,
        active,
        labels,
        Filter::key_suffix,
        false,
        select,
    )
}

pub struct ThreadRow<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub label: Option<&'a str>,
    pub preview: &'a str,
    pub time: &'a str,
    pub unread_count: u32,
    pub needs_reply: bool,
    pub needs_reply_label: &'a str,
    pub unread_aria: Option<String>,
}

pub fn thread_row<S: 'static>(
    item: ThreadRow<'_>,
    on_open: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let xxs = t.space(Space::Xxs).px();
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();

    let mut top = row().full_width().center_y().gap(xs).min_w(0.0);
    top = top.child(
        text(item.title)
            .font(t.with_weight(t.text(TextRole::Body), "font-weight-medium"))
            .color(t.color("text-primary"))
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    if let Some(lbl) = item.label {
        top = top.child(
            Chip::new(lbl)
                .tone(ChipTone::Neutral)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if item.needs_reply {
        top = top.child(
            Chip::new(item.needs_reply_label)
                .tone(ChipTone::AccentSolid)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if item.unread_count > 0 {
        let count_text = if item.unread_count > 9 {
            "9+".into()
        } else {
            item.unread_count.to_string()
        };
        let mut badge = Chip::new(count_text)
            .tone(ChipTone::AccentSoft)
            .padding(xs, 0.0)
            .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0));
        if let Some(aria) = item.unread_aria {
            badge = badge.a11y_label(aria).hide_inner_text();
        }
        top = top.child(
            badge
                .build()
                .min_w(BADGE_HEIGHT)
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }

    let bottom = row()
        .full_width()
        .center_y()
        .gap(sm)
        .min_w(0.0)
        .child(
            text(item.preview)
                .font(t.text_tight(TextRole::Small))
                .color(t.color("text-secondary"))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text(item.time)
                .font(t.text_tight(TextRole::Small))
                .color(t.color("text-muted")),
        );

    let open_act = Rc::new(on_open);
    let open_press = open_act.clone();
    col()
        .key(format!("direct-thread-row-{}", item.id))
        .full_width()
        .px(md)
        .py(sm)
        .gap(xxs)
        .fill(t.color("surface-canvas"))
        .hover(t.color("surface-interactive-hover"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .role("button")
        .cursor(rune::Cursor::Pointer)
        .focusable(true)
        // Named from its content: a label would hide the badges, preview and time.
        .on_press(move |s: &mut S, tx: &mut rune::Tx| open_press(s, tx))
        .on_key(crate::primitives::enter_or_space_action(open_act))
        .child(top)
        .child(bottom)
}

pub struct ChoiceAction<S> {
    pub id: String,
    pub label: String,
    pub disabled: bool,
    pub invoke: Box<dyn Fn(&mut S, &mut Tx)>,
}

pub struct MessageCard<'a, S> {
    pub id: &'a str,
    pub from_user: bool,
    pub author: &'a str,
    pub kind_badge: Option<&'a str>,
    pub source_badge: Option<String>,
    pub body: &'a str,
    pub time: &'a str,
    pub delivery: Option<(DeliveryTone, &'a str)>,
    pub retry_label: Option<&'a str>,
    pub retry_disabled: bool,
    pub on_retry: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    pub choices: Vec<ChoiceAction<S>>,
}

pub fn message_card<S: 'static>(card: MessageCard<'_, S>) -> El {
    let t = tokens(layout::dark());
    let xxs = t.space(Space::Xxs).px();
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let (glyph, bg_token, accent_token) = if card.from_user {
        (
            &timeline_icons::USER,
            "message-user-bg",
            "message-user-border",
        )
    } else {
        (
            &timeline_icons::BOT,
            "message-assistant-bg",
            "message-assistant-border",
        )
    };
    let accent = t.color(accent_token);
    let author_row = row()
        .key(format!("direct-msg-author-{}", card.id))
        .center_y()
        .shrink()
        .min_w(0.0)
        .gap(xxs)
        .child(
            icon(glyph, t.length(Length::Icon).px())
                .color(accent)
                .a11y_hidden(),
        )
        .child(
            text(card.author)
                .font(t.with_weight(t.text_tight(TextRole::Small), "font-weight-semibold"))
                .color(accent)
                .truncate(),
        );

    let mut meta = row()
        .full_width()
        .center_y()
        .gap(xs)
        .wrap()
        .child(author_row);
    if let Some(kind) = card.kind_badge {
        meta = meta.child(
            Chip::new(kind)
                .tone(ChipTone::AccentSoft)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if let Some(src) = card.source_badge {
        meta = meta.child(
            Chip::new(src)
                .tone(ChipTone::Neutral)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if let Some((tone, label)) = card.delivery {
        let chip_tone = match tone {
            DeliveryTone::Pending => ChipTone::Neutral,
            DeliveryTone::Delivered => ChipTone::Success,
            DeliveryTone::Failed => ChipTone::Danger,
        };
        meta = meta.child(
            Chip::new(label)
                .tone(chip_tone)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    meta = meta.child(
        text(card.time)
            .font(t.text_tight(TextRole::Small))
            .color(t.color("text-muted")),
    );

    let mut inner = col()
        .key(format!("direct-msg-{}", card.id))
        .full_width()
        .px(md)
        .py(sm)
        .gap(xs)
        .fill(t.color(bg_token))
        .border_sides([0.0, 0.0, 0.0, 3.0], accent)
        .border_layout()
        .box_shadow(rune::Shadow {
            y: -1.0,
            color: t.color("border-divider"),
            inset: true,
            ..Default::default()
        })
        .child(meta)
        .child(
            text(card.body)
                .font(t.text(TextRole::Body))
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        );

    if !card.choices.is_empty() {
        let mut choices_row = row().full_width().gap(xs).wrap().pt(xxs);
        for choice in card.choices {
            let key = format!("direct-choice-{}-{}", card.id, choice.id);
            let invoke = choice.invoke;
            let btn = Button::secondary(&choice.label)
                .key(key)
                .control_size(rune_kit::ControlSize::Small)
                .surface(ButtonSurface::Outline)
                .disabled(choice.disabled)
                .on_press_tx(move |s: &mut S, tx| invoke(s, tx))
                .build();
            choices_row = choices_row.child(btn);
        }
        inner = inner.child(choices_row);
    }

    if let (Some(label), Some(on_retry)) = (card.retry_label, card.on_retry) {
        let retry_btn = Button::secondary(label)
            .key(format!("direct-retry-{}", card.id))
            .control_size(rune_kit::ControlSize::Small)
            .surface(ButtonSurface::Outline)
            .disabled(card.retry_disabled)
            .on_press_tx(move |s: &mut S, tx| on_retry(s, tx))
            .build();
        inner = inner.child(row().pt(xxs).child(retry_btn));
    }

    if card.from_user {
        col()
            .full_width()
            .fill(t.color("surface-canvas"))
            .pl(md)
            .child(inner)
    } else {
        inner
    }
}

pub fn reply_footer<S: 'static>(
    input: rune_kit::TextInput,
    send_label: &str,
    send_disabled: bool,
    error: Option<&str>,
    on_send: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = layout::dark();
    let touch = layout::touch_controls();
    let t = tokens(dark_mode);
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();

    let send_btn = IconButton::action(&super::icons::FORWARD, send_label)
        .profile(IconButtonProfile::Compact)
        .key(REPLY_SEND_KEY)
        .help(send_label)
        .mirror_in_rtl(true)
        .disabled(send_disabled)
        .activate_on_space(true)
        .on_press_tx(on_send)
        .build();

    let mut input = input.width(None).trailing(send_btn);
    if touch {
        input = input
            .large()
            .height(t.length(Length::TouchTarget).px() + 2.0);
    }
    let field = input
        .build(&crate::field_kit(dark_mode))
        .key(REPLY_INPUT_KEY)
        .min_w(0.0);

    let mut box_el = col()
        .key("direct-reply-footer")
        .full_width()
        .px(md)
        .py(sm)
        .gap(xs)
        .fill(t.color("surface-chrome"))
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-divider"));

    if let Some(err) = error {
        box_el = box_el.child(
            text(err)
                .key("direct-reply-error")
                .font(t.text_tight(TextRole::Small))
                .color(t.color("status-error"))
                .wrap_anywhere(),
        );
    }
    box_el.child(field)
}

pub fn status_state<S: 'static>(
    key: &str,
    message: &str,
    retry: Option<(&str, Box<dyn Fn(&mut S, &mut Tx)>)>,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    let lg = t.space(Space::Lg).px();

    let mut container = col()
        .key(key)
        .full_width()
        .px(lg)
        .py(lg)
        .gap(sm)
        .center()
        .child(
            text(message)
                .font(t.text(TextRole::Body))
                .color(t.color("text-muted"))
                .wrap_anywhere(),
        );
    if let Some((label, invoke)) = retry {
        container = container.child(
            Button::secondary(label)
                .key("direct-reload-retry")
                .control_size(rune_kit::ControlSize::Small)
                .surface(ButtonSurface::Outline)
                .on_press_tx(move |s: &mut S, tx| invoke(s, tx))
                .build(),
        );
    }
    container
}
