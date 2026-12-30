//! Direct channel ("Fil direct") trigger button, native desktop window, and overlay panel.
mod call;
mod cards;

pub use call::{CallBar, call_bar, call_button, call_consent};
pub use cards::{
    ChoiceAction, DeliveryTone, Filter, MessageCard, ThreadRow, attach_button, filter_bar,
    inbox_toolbar, message_card, question_form, reply_footer, status_state, talk_button,
    thread_row,
};

use crate::{
    Length, Space, TextRole,
    chip::{Chip, ChipTone},
    floating_window::{self, FloatingWindow, ResizeEdge, WindowDrag, WindowResize},
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, Tx, col, icon, row, text};

pub const ANCHOR: &str = "direct-inbox-toggle";
pub const BADGE_KEY: &str = "direct-inbox-badge";
pub const WINDOW_KEY: &str = "direct-channel";
pub const PANEL_KEY: &str = "direct-panel";
pub const AGENT_HEADER_KEY: &str = "direct-header-agent";
pub const DRAG_HANDLE_KEY: &str = "direct-panel-drag";
pub const RESIZE_LEFT_KEY: &str = "direct-panel-resize-left";
pub const RESIZE_RIGHT_KEY: &str = "direct-panel-resize-right";
pub const CLOSE_KEY: &str = "direct-panel-close";
pub const BACK_KEY: &str = "direct-thread-back";
pub const OPEN_CONVERSATION_KEY: &str = "direct-open-conversation";
pub const REPLY_INPUT_KEY: &str = "direct-reply-input";
pub const REPLY_SEND_KEY: &str = "direct-reply-send";

const MOBILE_BREAKPOINT: f32 = 720.0;
const PHONE_LANDSCAPE_MAX_HEIGHT: f32 = 500.0;
pub const NATIVE_DEFAULT_SIZE: (f32, f32) = (440.0, 620.0);
pub const NATIVE_MIN_SIZE: (f32, f32) = (320.0, 400.0);
pub const DESKTOP_MIN_WIDTH: f32 = 320.0;
pub const DESKTOP_WIDTH: f32 = 400.0;
pub const DESKTOP_MAX_WIDTH: f32 = 960.0;

pub fn is_mobile_viewport(width: f32) -> bool {
    width > 0.0 && width <= MOBILE_BREAKPOINT
}

pub fn is_phone_viewport(viewport: (f32, f32), touch: bool) -> bool {
    is_mobile_viewport(viewport.0)
        || (touch && viewport.1 > 0.0 && viewport.1 <= PHONE_LANDSCAPE_MAX_HEIGHT)
}

fn control_size() -> f32 {
    tokens(layout::dark())
        .length(if layout::touch_controls() {
            Length::TouchTarget
        } else {
            Length::ControlSmall
        })
        .px()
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
    pub agent_label: Option<&'a str>,
    pub title_is_agent: bool,
    pub unread_badge: Option<(String, String)>,
    pub back_control: Option<El>,
    pub back_unread_badge: Option<(String, String)>,
    pub trailing_action: Option<El>,
    pub close_control: El,
    pub toolbar: Option<El>,
    /// The voice call, between the header and the list.
    pub call: Option<El>,
    pub body_key: String,
    pub footer: Option<El>,
    pub stick_bottom: bool,
}

fn back_unread_chip(badge: Option<(String, String)>) -> Option<El> {
    badge.map(|(count_text, aria_label)| {
        Chip::new(count_text)
            .key("direct-back-unread-badge")
            .tone(ChipTone::AccentSoft)
            .compact()
            .a11y_label(aria_label)
            .hide_inner_text()
            .build()
    })
}

pub fn back_button<S: 'static>(label: &str, invoke: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    let t = tokens(layout::dark());
    IconButton::action(&super::icons::BACK, label)
        .profile(IconButtonProfile::Compact)
        .key(BACK_KEY)
        .help(label)
        .mirror_in_rtl(true)
        .size(control_size())
        .icon_size(t.length(Length::Icon).px())
        .on_press_tx(invoke)
        .build()
}

pub fn open_conversation_button<S: 'static>(
    label: &str,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    IconButton::action(&crate::icons::APP_WINDOW, label)
        .profile(IconButtonProfile::Compact)
        .key(OPEN_CONVERSATION_KEY)
        .help(label)
        .size(control_size())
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

fn title_and_agent(title: &str, agent_label: Option<&str>, title_is_agent: bool) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    let title_color = if title_is_agent {
        t.color("message-assistant-border")
    } else {
        t.color("text-primary")
    };
    let heading_key = if title_is_agent {
        AGENT_HEADER_KEY
    } else {
        "direct-header-title"
    };
    let heading = text(title)
        .key(heading_key)
        .font(t.text(TextRole::Title))
        .color(title_color)
        .truncate()
        .min_w(0.0)
        .shrink()
        .role("heading");
    let mut title_row = row().center_y().gap(sm).min_w(0.0).grow(1.0).child(heading);
    if !title_is_agent && let Some(agent) = agent_label {
        title_row = title_row.child(
            text(agent)
                .key(AGENT_HEADER_KEY)
                .font(t.with_weight(t.text_tight(TextRole::Small), "font-weight-semibold"))
                .color(t.color("message-assistant-border"))
                .truncate()
                .min_w(0.0)
                .shrink(),
        );
    }
    title_row
}

pub fn thread_header(
    title: &str,
    agent_label: Option<&str>,
    title_is_agent: bool,
    back_control: Option<El>,
    back_unread_badge: Option<(String, String)>,
    trailing_action: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let chrome_h = t.length(Length::Chrome).px().max(control_size());

    let mut header = row()
        .key("direct-thread-header")
        .full_width()
        .min_h(chrome_h)
        .px(md)
        .py(xs)
        .center_y()
        .gap(sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"));
    if let Some(back) = back_control {
        header = header.child(back);
    }
    header
        .children(back_unread_chip(back_unread_badge))
        .child(title_and_agent(title, agent_label, title_is_agent))
        .children(trailing_action)
}

pub fn single_column_body(
    header: Option<El>,
    toolbar: Option<El>,
    body_key: impl Into<String>,
    body_items: impl IntoIterator<Item = El>,
    footer: Option<El>,
    stick_bottom: bool,
) -> El {
    let t = tokens(layout::dark());
    let mut container = col()
        .key("direct-single-body")
        .full_width()
        .grow(1.0)
        .min_h(0.0)
        .fill(t.color("surface-canvas"));
    if let Some(h) = header {
        container = container.child(h);
    }
    if let Some(bar) = toolbar {
        container = container.child(bar);
    }
    // Populate children before `.hover_scrollbar()` so items live inside the scroll viewport
    // rather than outside its outer scrollbar wrapper.
    let list = col()
        .key(body_key.into())
        .full_width()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom })
        .children(body_items)
        .hover_scrollbar();
    container = container.child(list);
    if let Some(foot) = footer {
        container = container.child(foot);
    }
    container
}

pub fn native_frame<S: 'static>(
    content: El,
    on_escape: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
) -> El {
    let t = tokens(layout::dark());
    let mut root = col()
        .key(PANEL_KEY)
        .full_width()
        .full_height()
        .min_h(0.0)
        .fill(t.color("surface-canvas"))
        .child(content);
    if let Some(esc) = on_escape {
        root = root.on_escape(move |s: &mut S, tx: &mut Tx| esc(s, tx));
    }
    root
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub fn native_window_spec<S: 'static>(
    title: impl Into<String>,
    view: fn(&S, &mut rune::Cx<S>) -> El,
    on_ready: impl FnMut(&rune::WindowHandle) + Send + 'static,
    on_close_request: fn(&mut S, &mut Tx) -> super::CloseResponse,
    on_close: fn(&mut S, &mut Tx),
) -> rune::SharedWindowSpec<S> {
    super::shared_window(rune::SharedWindowSpec::new(
        WINDOW_KEY,
        title,
        NATIVE_DEFAULT_SIZE,
        view,
    ))
    .min_size(NATIVE_MIN_SIZE)
    .centered()
    .keep_running()
    .on_ready(on_ready)
    .on_close_request(on_close_request)
    .on_close(on_close)
}

#[allow(clippy::too_many_arguments)]
pub fn panel<S: 'static>(
    chrome: PanelChrome<'_>,
    body_items: impl IntoIterator<Item = El>,
    viewport: (f32, f32),
    touch: bool,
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
    let phone = is_phone_viewport(viewport, touch || layout::touch_controls());

    let mut title_row = row().center_y().gap(sm).min_w(0.0).grow(1.0);
    if chrome.back_control.is_none() {
        title_row = title_row.child(
            icon(&super::icons::CONVERSATION, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );
    }
    title_row = title_row.child(title_and_agent(
        chrome.title,
        chrome.agent_label,
        chrome.title_is_agent,
    ));
    if let Some((count_text, aria_label)) = chrome.unread_badge {
        title_row = title_row.child(
            Chip::new(count_text)
                .key("direct-panel-unread-badge")
                .tone(ChipTone::AccentSolid)
                .compact()
                .a11y_label(aria_label)
                .hide_inner_text()
                .build(),
        );
    }
    let title_part = if phone {
        title_row
    } else {
        floating_window::drag_surface(title_row.key(DRAG_HANDLE_KEY).min_h(control_h), on_drag)
    };

    let mut header_left = row().center_y().gap(sm).min_w(0.0).grow(1.0);
    if let Some(back) = chrome.back_control {
        header_left = header_left.child(back);
    }
    header_left = header_left
        .children(back_unread_chip(chrome.back_unread_badge))
        .child(title_part);

    let header = crate::window_frame::UtilityHeader::custom_heading(header_left)
        .surface(crate::window_frame::HeaderSurface::Chrome)
        .min_height_px(chrome_h.max(control_size()))
        .pad_xy(Space::Md, Space::Xs)
        .actions(chrome.trailing_action)
        .close_control(chrome.close_control)
        .build();

    if phone {
        let body = col()
            .key(chrome.body_key)
            .full_width()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: chrome.stick_bottom,
            })
            .children(body_items)
            .hover_scrollbar();
        let mut screen = col()
            .key(PANEL_KEY)
            .absolute(0.0, 0.0)
            .full_width()
            .full_height()
            .min_w(0.0)
            .min_h(0.0)
            .fill(t.color("surface-canvas"))
            .role("dialog")
            .label(chrome.title)
            .child(header)
            .children(chrome.toolbar)
            .children(chrome.call)
            .child(body)
            .children(chrome.footer);
        if let Some(escape_action) = on_escape {
            screen = screen.on_escape(move |s: &mut S, tx: &mut Tx| escape_action(s, tx));
        }
        return screen
            .modal_tx(true, on_close)
            .modal_click_outside(false)
            .raise();
    }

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
    let panel_max_h = (vh - chrome_h - lg).max(220.0);
    let list_max_h = (panel_max_h - overhead).max(120.0);

    let mut frame = crate::window_frame::WindowFrame::new(chrome.title)
        .key(PANEL_KEY)
        .header(header)
        .shrink_content()
        .maybe_child(chrome.toolbar)
        .maybe_child(chrome.call)
        .child(
            col()
                .key(chrome.body_key)
                .full_width()
                .min_h(0.0)
                .shrink()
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
