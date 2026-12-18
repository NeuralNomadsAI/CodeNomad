use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    select::{TriggerAria, option_check_slot, option_row_colors, wire_trigger_aria},
    shell::icons::ROTATE_CW,
    tokens,
};
use rune::{Cursor, El, Icon, Key, Tx, col, el, icon, row, text};
use rune_kit::headless::ListboxItem;
use std::rc::Rc;

#[derive(Clone, Copy)]
pub enum ViewportIcon {
    Responsive,
    Desktop,
    Tablet,
    Mobile,
    Landscape,
}

impl ViewportIcon {
    fn glyph(self) -> &'static Icon {
        match self {
            Self::Responsive => &EXPAND,
            Self::Desktop => &MONITOR,
            Self::Tablet => &TABLET,
            Self::Mobile => &SMARTPHONE,
            Self::Landscape => &ROTATE_CW,
        }
    }
}

static EXPAND: Icon = Icon {
    name: "lucide-expand",
    view: 24.0,
    body: r#"<path d="m15 15 6 6m-6-12 6-6m0 13v5h-5m5-13V3h-5M3 16v5h5m-5 0 6-6M3 8V3h5m1 6L3 3" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static MONITOR: Icon = Icon {
    name: "lucide-monitor",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="3" width="20" height="14" rx="2"/><path d="M12 17v4m-4 0h8"/></g>"#,
};
static TABLET: Icon = Icon {
    name: "lucide-tablet",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="2" width="16" height="20" rx="2"/><path d="M12 18h.01"/></g>"#,
};
static SMARTPHONE: Icon = Icon {
    name: "lucide-smartphone",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="2" width="12" height="20" rx="2"/><path d="M12 18h.01"/></g>"#,
};

pub(super) const VIEWPORT_TRIGGER: &str = "web-preview-viewport-picker-trigger";
const VIEWPORT_CONTENT: &str = "web-preview-viewport-picker-content";

fn viewport_option_key(index: usize) -> String {
    format!("web-preview-viewport-option-{index}")
}

/// Compact icon-plus-chevron combobox trigger controlling the inline viewport preset strip.
pub fn viewport_trigger<S: 'static>(
    label: &str,
    hint: &str,
    (selected_index, selected, device): (usize, &str, ViewportIcon),
    open: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let side = t.space(Space::Lg).px();
    let chevron_size = t.space(Space::Md).px();
    let gap = t.space(Space::Xs).px();
    let visual = crate::button::Button::<S>::secondary(label)
        .label_with(move |_, ink| {
            row()
                .center_y()
                .gap(gap)
                .child(icon(device.glyph(), side).color(ink).a11y_hidden())
                .child(crate::disclosure::selector_chevron(open, chevron_size).color(ink))
        })
        .build_for(dark);
    let mut trigger = wire_trigger_aria(
        visual,
        TriggerAria {
            key: VIEWPORT_TRIGGER.to_owned(),
            label,
            current: Some(selected),
            controls: Some(VIEWPORT_CONTENT.to_owned()),
            open,
            disabled: false,
            disabled_reason: None,
            help: Some(selected),
            description: (!hint.is_empty()).then_some(hint),
        },
    );
    if !hint.is_empty() {
        trigger = trigger.help_row(hint);
    }
    let toggle = Rc::new(toggle);
    let open_or_close = Rc::new(move |s: &mut S, tx: &mut Tx| {
        toggle(s, tx);
        if !open {
            tx.focus(viewport_option_key(selected_index), tx.focus_visible());
        }
    });
    let press_toggle = open_or_close.clone();
    let key_toggle = open_or_close;
    trigger = trigger.on_press(move |s: &mut S, tx: &mut Tx| press_toggle(s, tx));
    trigger = trigger.on_key(move |s: &mut S, ev, tx| {
        if !open
            && ev.key == Key::Down
            && !ev.mods.cmd
            && !ev.mods.ctrl
            && !ev.mods.shift
            && !ev.mods.logo
        {
            key_toggle(s, tx);
            return true;
        }
        if open && ev.key == Key::Escape && ev.mods.is_empty() {
            key_toggle(s, tx);
            return true;
        }
        false
    });
    trigger
}

/// Inline horizontal preset strip rendered between the toolbar and native preview canvas so
/// choosing a viewport preset never overlays or hides the live WebView.
pub fn viewport_strip<S: 'static>(
    label: &str,
    options: &[(&str, ViewportIcon)],
    selected: &str,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let count = options.len();
    let row_height = t
        .length(if layout::touch_controls() {
            Length::TouchTarget
        } else {
            Length::ControlSmall
        })
        .px();
    let icon_side = t.length(Length::Icon).px();
    let selected_idx = options
        .iter()
        .position(|(opt_label, _)| *opt_label == selected)
        .unwrap_or(0);
    let mut strip = row()
        .key(VIEWPORT_CONTENT)
        .role("listbox")
        .label(label)
        .focus_group()
        .focus_group_axis(rune::FocusGroupAxis::Both)
        .focus_return(VIEWPORT_TRIGGER.to_owned())
        .motion(rune::Spring::NONE)
        .full_width()
        .shrink()
        .flex_wrap()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Xs).px())
        .fill(t.color("surface-canvas"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .on_key(move |s: &mut S, ev, tx| {
            if ev.key == Key::Escape && ev.mods.is_empty() {
                dismiss(s, tx);
                tx.focus(VIEWPORT_TRIGGER, tx.focus_visible());
                return true;
            }
            false
        });
    for (i, &(opt_label, opt_icon)) in options.iter().enumerate() {
        let is_selected = opt_label == selected;
        let (fill, _) = option_row_colors(dark, is_selected, false, false);
        let fill = if is_selected {
            fill
        } else {
            t.color("surface-control")
        };
        let border = t.color(if is_selected {
            "accent-primary"
        } else {
            "border-base"
        });
        let mut item = row()
            .h(row_height)
            .px(t.space(Space::Sm).px())
            .gap(t.space(Space::Xs).px())
            .center_y()
            .shrink()
            .fill(fill)
            .border(1.0, border)
            .border_layout()
            .cursor(Cursor::Pointer)
            .no_focus_ring()
            .focus_highlight(t.color("menu-item-hover-bg"));
        if !is_selected {
            item = item.hover(t.color("menu-item-hover-bg"));
        }
        item = item
            .child(
                icon(opt_icon.glyph(), icon_side)
                    .color(t.color("text-secondary"))
                    .a11y_hidden(),
            )
            .child(
                text(opt_label)
                    .text_role(TextRole::Body)
                    .color(t.color("text-primary"))
                    .a11y_hidden(),
            );
        if is_selected {
            item = item.child(option_check_slot(dark, true, true));
        }
        let choose = choose.clone();
        let chosen = opt_label.to_owned();
        let mut option = ListboxItem::new(opt_label, opt_label)
            .visual(item)
            .build_virtual_option(i, count, is_selected)
            .key(viewport_option_key(i))
            .focusable(true)
            .chain_on_press(move |s: &mut S, tx: &mut Tx| {
                choose(s, &chosen, tx);
                tx.focus(VIEWPORT_TRIGGER, tx.focus_visible());
            });
        if i == selected_idx {
            option = option.autofocus();
        }
        strip = strip.child(option);
    }
    strip
}

/// Measured canvas host where the native child WebView2 (or WASM iframe) attaches.
pub fn viewport_shell<S: 'static>(
    toolbar: El,
    strip: Option<El>,
    error: Option<El>,
    content: El,
    on_measure: impl Fn(&mut S, [f32; 4], &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let mut root = col()
        .key("web-preview-shell")
        .full_width()
        .full_height()
        .remaining()
        .fill(t.color("surface-canvas"))
        .child(toolbar);
    if let Some(strip) = strip {
        root = root.child(strip);
    }
    if let Some(error) = error {
        root = root.child(error);
    }
    root.child(
        el().key("web-preview-viewport")
            .motion(rune::Spring::NONE)
            .full_width()
            .remaining()
            .min_h(super::minimum_canvas_height())
            .fill(t.color("surface-canvas"))
            .on_layout_tx(on_measure)
            .child(content),
    )
}
