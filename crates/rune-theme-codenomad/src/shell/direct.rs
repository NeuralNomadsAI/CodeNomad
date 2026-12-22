//! Direct channel ("Fil direct") trigger button, native desktop window, and adaptive panel.
mod cards;

pub use cards::{
    ChoiceAction, DeliveryTone, Filter, MessageCard, ThreadRow, filter_bar, message_card,
    reply_footer, status_state, thread_row,
};

use crate::{
    Length, Space, TextRole,
    chip::{Chip, ChipTone},
    floating_window::{self, FloatingWindow, ResizeEdge, WindowDrag, WindowResize},
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, TextStyle, Tx, col, icon, row, text};

pub const ANCHOR: &str = "direct-inbox-toggle";
pub const BADGE_KEY: &str = "direct-inbox-badge";
pub const WINDOW_KEY: &str = "direct-channel";
pub const PANEL_KEY: &str = "direct-panel";
pub const SPLIT_SIDEBAR_KEY: &str = "direct-split-sidebar";
pub const SPLIT_DETAIL_KEY: &str = "direct-split-detail";
pub const AGENT_HEADER_KEY: &str = "direct-header-agent";
pub const DRAG_HANDLE_KEY: &str = "direct-panel-drag";
pub const RESIZE_LEFT_KEY: &str = "direct-panel-resize-left";
pub const RESIZE_RIGHT_KEY: &str = "direct-panel-resize-right";
pub const CLOSE_KEY: &str = "direct-panel-close";
pub const BACK_KEY: &str = "direct-thread-back";
pub const REPLY_INPUT_KEY: &str = "direct-reply-input";
pub const REPLY_SEND_KEY: &str = "direct-reply-send";

const MOBILE_BREAKPOINT: f32 = 720.0;
pub const SPLIT_BREAKPOINT: f32 = 600.0;
pub const SIDEBAR_WIDTH: f32 = 228.0;
pub const NATIVE_DEFAULT_SIZE: (f32, f32) = (720.0, 620.0);
pub const NATIVE_MIN_SIZE: (f32, f32) = (340.0, 420.0);
pub const DESKTOP_MIN_WIDTH: f32 = 320.0;
pub const DESKTOP_WIDTH: f32 = 400.0;
pub const DESKTOP_MAX_WIDTH: f32 = 960.0;
pub(super) const BADGE_HEIGHT: f32 = 16.0;

pub fn is_mobile_viewport(width: f32) -> bool {
    width > 0.0 && width <= MOBILE_BREAKPOINT
}

pub fn is_split_width(width: f32) -> bool {
    width >= SPLIT_BREAKPOINT
}

pub fn overlay_is_split(floating: &FloatingWindow, viewport_width: f32) -> bool {
    if is_mobile_viewport(viewport_width) {
        return false;
    }
    let vw = if viewport_width > 0.0 {
        viewport_width
    } else {
        1100.0
    };
    let inset = tokens(layout::dark()).space(Space::Sm).px();
    let width = floating.width_in(
        DESKTOP_WIDTH,
        DESKTOP_MIN_WIDTH,
        DESKTOP_MAX_WIDTH,
        vw,
        inset,
    );
    is_split_width(width)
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
    pub close_control: El,
    pub toolbar: Option<El>,
    pub body_key: String,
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
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let chrome_h = t.length(Length::Chrome).px();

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
    header.child(title_and_agent(title, agent_label, title_is_agent))
}

#[allow(clippy::too_many_arguments)]
pub fn split_body(
    sidebar_toolbar: Option<El>,
    sidebar_items: impl IntoIterator<Item = El>,
    detail_header: Option<El>,
    detail_body_key: impl Into<String>,
    detail_items: impl IntoIterator<Item = El>,
    detail_footer: Option<El>,
    stick_bottom: bool,
) -> El {
    let t = tokens(layout::dark());
    let mut sidebar = col()
        .key(SPLIT_SIDEBAR_KEY)
        .w(SIDEBAR_WIDTH)
        .full_height()
        .min_h(0.0)
        .fill(t.color("surface-canvas"))
        .border_sides([0.0, 1.0, 0.0, 0.0], t.color("border-base"));
    if let Some(bar) = sidebar_toolbar {
        sidebar = sidebar.child(bar);
    }
    let mut sidebar_list = col()
        .key("direct-split-sidebar-list")
        .full_width()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .hover_scrollbar();
    for item in sidebar_items {
        sidebar_list = sidebar_list.child(item);
    }
    sidebar = sidebar.child(sidebar_list);

    let mut detail = col()
        .key(SPLIT_DETAIL_KEY)
        .grow(1.0)
        .min_w(0.0)
        .full_height()
        .min_h(0.0)
        .fill(t.color("surface-canvas"));
    if let Some(header) = detail_header {
        detail = detail.child(header);
    }
    let mut detail_list = col()
        .key(detail_body_key.into())
        .full_width()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom })
        .hover_scrollbar();
    for item in detail_items {
        detail_list = detail_list.child(item);
    }
    detail = detail.child(detail_list);
    if let Some(footer) = detail_footer {
        detail = detail.child(footer);
    }

    row()
        .key("direct-split-body")
        .full_width()
        .grow(1.0)
        .min_h(0.0)
        .child(sidebar)
        .child(detail)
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
    let mut list = col()
        .key(body_key.into())
        .full_width()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom })
        .hover_scrollbar();
    for item in body_items {
        list = list.child(item);
    }
    container = container.child(list);
    if let Some(foot) = footer {
        container = container.child(foot);
    }
    container
}

pub fn native_frame<S: 'static>(
    content: El,
    on_escape: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    on_measure: impl Fn(&mut S, [f32; 4], &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let mut root = col()
        .key(PANEL_KEY)
        .full_width()
        .full_height()
        .min_h(0.0)
        .fill(t.color("surface-canvas"))
        .on_layout_tx(on_measure)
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
    .keep_running()
    .on_ready(on_ready)
    .on_close_request(on_close_request)
    .on_close(on_close)
}

#[allow(clippy::too_many_arguments)]
pub fn panel<S: 'static>(
    chrome: PanelChrome<'_>,
    body_items: impl IntoIterator<Item = El>,
    split_content: Option<El>,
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

    let mut frame = if let Some(split) = split_content {
        crate::window_frame::WindowFrame::new(chrome.title)
            .key(PANEL_KEY)
            .header(header)
            .child(split.h(list_max_h))
            .elevation(crate::window_frame::WindowElevation::Floating)
            .build()
    } else {
        crate::window_frame::WindowFrame::new(chrome.title)
            .key(PANEL_KEY)
            .header(header)
            .maybe_child(chrome.toolbar)
            .child(
                col()
                    .key(chrome.body_key)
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
            .build()
    };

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
