use crate::{
    Space,
    layout::{self, Layout},
    shell::icons::ROTATE_CW,
    tokens,
};
use rune::{El, Icon, Tx, col, el, icon, row};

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

const VIEWPORT_PICKER: &str = "web-preview-viewport-picker";
#[cfg(test)]
pub(super) const VIEWPORT_TRIGGER: &str = "web-preview-viewport-picker-trigger";

#[allow(clippy::too_many_arguments)]
pub fn viewport_picker<S: 'static>(
    label: &str,
    hint: &str,
    labels: &[&str],
    (selected, device): (&str, ViewportIcon),
    open: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: Option<&mut Vec<El>>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let side = t.space(Space::Lg).px();
    let chevron_size = t.space(Space::Md).px();
    let gap = t.space(Space::Xs).px();
    let mut visual = crate::button::Button::<S>::secondary(label)
        .label_with(move |_, ink| {
            row()
                .center_y()
                .gap(gap)
                .child(icon(device.glyph(), side).color(ink).a11y_hidden())
                .child(crate::disclosure::selector_chevron(open, chevron_size).color(ink))
        })
        .build_for(dark);
    if !hint.is_empty() {
        visual = visual.help_row(hint);
    }
    let select = crate::select::Select::new(VIEWPORT_PICKER, labels)
        .label(label)
        .help(selected)
        .description(hint)
        .current(Some(selected))
        .open(open)
        .placement(rune_kit::Placement::BottomEnd)
        .menu_max_width(t.space(Space::Lg).px() * 16.0)
        .trigger(visual)
        .on_toggle_tx(toggle)
        .on_close_tx(dismiss)
        .on_choose(choose);
    match overlays {
        Some(overlays) => select.build(overlays),
        None => select.build_trigger(),
    }
}

/// Measured canvas host where the native child WebView2 (or WASM iframe) attaches.
pub fn viewport_shell<S: 'static>(
    toolbar: El,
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
    if let Some(error) = error {
        root = root.child(error);
    }
    root.child(
        el().key("web-preview-viewport")
            .full_width()
            .remaining()
            .min_h(super::minimum_canvas_height())
            .fill(t.color("surface-canvas"))
            .on_layout_tx(on_measure)
            .child(content),
    )
}
