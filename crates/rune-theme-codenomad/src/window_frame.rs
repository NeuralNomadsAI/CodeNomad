//! Shared utility headers, modal/floating window frames and centered scrim backdrops.
//!
//! Persistent utility windows and transcript-covering previews place
//! [`window_control::close_button`] at the trailing upper right of their top toolbar,
//! never in a dedicated row.
mod confirm;
pub use confirm::{InlineConfirm, InlineConfirmHeading};

use crate::{
    Length, Space, TextRole,
    card::{Card, CardBorder, CardPadding, CardSurface},
    kit,
    layout::{Layout, dark},
    tokens,
    window_control::{CloseKind, close_button_with_disabled},
};
use rune::{El, TextStyle, Tx, TxHandler, col, el, row, text};

/// Top bar surface and bottom separator role for [`UtilityHeader`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderSurface {
    /// Window chrome bar (`--surface-chrome`, bottom `1px --border-divider`).
    Chrome,
    /// Panel/editor card header bar (`--surface-secondary`, bottom `1px --border-base`).
    Secondary,
    /// Floating overlay bar (`--surface-overlay`, bottom `1px --border-divider`).
    Overlay,
    /// Reading-surface toolbar (`--surface-canvas`, bottom `1px --border-base`).
    Canvas,
    /// Detached panel bar (`--surface-shade-light`, bottom `tab-border`).
    PanelBar,
    /// Transparent bar inheriting the parent window surface (optional bottom divider).
    Plain,
}

/// Elevation tier applied by [`WindowFrame::build`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowElevation {
    None,
    Md,
    Floating,
    Overlay,
}

/// Single-row utility header with title (or custom heading), trailing actions, and optional
/// upper-right [`window_control::close_button`].
#[derive(Clone, Copy)]
enum HeaderHeight {
    Fixed(f32),
    Chrome,
}

pub struct UtilityHeader {
    key: Option<String>,
    surface: HeaderSurface,
    bottom_divider: bool,
    title: Option<String>,
    subtitle: Option<String>,
    custom_heading: Option<El>,
    title_role: TextRole,
    title_style: Option<TextStyle>,
    heading_role: bool,
    wrap_title: bool,
    leading: Option<El>,
    height: Option<HeaderHeight>,
    min_height: Option<f32>,
    padding: Option<Option<(Space, Space)>>,
    gap: Space,
    actions: Vec<El>,
    close_control: Option<El>,
}

/// Starts a shared single-row utility header with the given title.
pub fn utility_header(title: impl Into<String>) -> UtilityHeader {
    UtilityHeader::new(title)
}

impl UtilityHeader {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            key: None,
            surface: HeaderSurface::Chrome,
            bottom_divider: false,
            title: Some(title.into()),
            subtitle: None,
            custom_heading: None,
            title_role: TextRole::Title,
            title_style: None,
            heading_role: true,
            wrap_title: false,
            leading: None,
            height: None,
            min_height: None,
            padding: None,
            gap: Space::Sm,
            actions: Vec::new(),
            close_control: None,
        }
    }

    /// Starts a utility header whose leading slot is a pre-built heading element
    /// (such as a draggable title region or title + badge group).
    pub fn custom_heading(heading: El) -> Self {
        Self {
            title: None,
            custom_heading: Some(heading),
            ..Self::new("")
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn surface(mut self, surface: HeaderSurface) -> Self {
        self.surface = surface;
        self
    }

    /// Adds a bottom `1px border-divider` when using [`HeaderSurface::Plain`].
    pub fn bottom_divider(mut self, enabled: bool) -> Self {
        self.bottom_divider = enabled;
        self
    }

    pub fn title_role(mut self, role: TextRole) -> Self {
        self.title_role = role;
        self
    }

    pub(crate) fn title_style(mut self, style: TextStyle) -> Self {
        self.title_style = Some(style);
        self
    }

    pub fn heading_role(mut self, heading: bool) -> Self {
        self.heading_role = heading;
        self
    }

    pub fn wrap_title(mut self, wrap: bool) -> Self {
        self.wrap_title = wrap;
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn maybe_subtitle(mut self, subtitle: Option<String>) -> Self {
        self.subtitle = subtitle;
        self
    }

    pub fn leading(mut self, item: El) -> Self {
        self.leading = Some(item);
        self
    }

    pub(crate) fn height_px(mut self, height: f32) -> Self {
        self.height = Some(HeaderHeight::Fixed(height));
        self
    }

    pub(crate) fn min_height_px(mut self, min_height: f32) -> Self {
        self.min_height = Some(min_height);
        self
    }

    pub fn chrome_height(mut self) -> Self {
        self.height = Some(HeaderHeight::Chrome);
        self
    }

    pub fn pad_xy(mut self, x: Space, y: Space) -> Self {
        self.padding = Some(Some((x, y)));
        self
    }

    pub fn pad_uniform(mut self, pad: Space) -> Self {
        self.padding = Some(Some((pad, pad)));
        self
    }

    pub fn no_pad(mut self) -> Self {
        self.padding = Some(None);
        self
    }

    pub fn separate(mut self, gap: Space) -> Self {
        self.gap = gap;
        self
    }

    pub fn action(mut self, action: El) -> Self {
        self.actions.push(action);
        self
    }

    pub fn actions(mut self, actions: impl IntoIterator<Item = El>) -> Self {
        self.actions.extend(actions);
        self
    }

    pub fn close_control(mut self, close: El) -> Self {
        self.close_control = Some(close);
        self
    }

    pub fn maybe_close_control(mut self, close: Option<El>) -> Self {
        self.close_control = close;
        self
    }

    /// Places the shared [`window_control::close_button`] at the trailing upper right of the bar.
    pub fn close_button<S: 'static>(
        self,
        kind: CloseKind,
        label: &str,
        key: Option<&str>,
        on_close: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.close_button_with_disabled(kind, label, false, key, on_close)
    }

    /// Places the shared [`window_control::close_button_with_disabled`] at the trailing upper
    /// right of the bar so persistent dialogs can disable closing while work is in flight.
    pub fn close_button_with_disabled<S: 'static>(
        self,
        kind: CloseKind,
        label: &str,
        disabled: bool,
        key: Option<&str>,
        on_close: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        let mut btn = close_button_with_disabled(kind, label, disabled, on_close);
        if let Some(key) = key {
            btn = btn.key(key);
        }
        self.close_control(btn)
    }

    pub fn build(self) -> El {
        self.build_for(dark())
    }

    pub fn build_for(self, is_dark: bool) -> El {
        let t = tokens(is_dark);
        let mut bar = row().full_width().min_w(0.0).center_y().separate(self.gap);
        if let Some(key) = self.key {
            bar = bar.key(key);
        }
        if let Some(height) = self.height {
            let px = match height {
                HeaderHeight::Fixed(px) => px,
                HeaderHeight::Chrome => t.length(Length::Chrome).px(),
            };
            bar = bar.h(px);
        }
        if let Some(min_height) = self.min_height {
            bar = bar.min_h(min_height);
        }
        match self.padding {
            Some(None) => {}
            Some(Some((px, py))) => {
                if self.height.is_some() {
                    bar = bar.px(t.space(px).px());
                } else {
                    bar = bar.px(t.space(px).px()).py(t.space(py).px());
                }
            }
            None => {
                let px = t.space(Space::Md).px();
                if self.height.is_some() {
                    bar = bar.px(px);
                } else {
                    bar = bar.px(px).py(t.space(Space::Sm).px());
                }
            }
        }
        bar = match self.surface {
            HeaderSurface::Chrome => bar
                .fill(t.color("surface-chrome"))
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
                .border_layout(),
            HeaderSurface::Secondary => bar
                .fill(t.color("surface-secondary"))
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
                .border_layout(),
            HeaderSurface::Overlay => bar
                .fill(t.color("surface-overlay"))
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
                .border_layout(),
            HeaderSurface::Canvas => bar
                .fill(t.color("surface-canvas"))
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
                .border_layout(),
            HeaderSurface::PanelBar => {
                let border = t.metric("tabActive", "borderBottomWidth").px();
                bar.fill(t.color("surface-shade-light"))
                    .border_sides([0.0, 0.0, border, 0.0], t.color("tab-border"))
                    .border_layout()
            }
            HeaderSurface::Plain => {
                if self.bottom_divider {
                    bar.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
                        .border_layout()
                } else {
                    bar
                }
            }
        };

        if let Some(leading) = self.leading {
            bar = bar.child(leading);
        }

        if let Some(custom) = self.custom_heading {
            bar = bar.child(custom);
        } else if let Some(title) = self.title {
            let mut title_el = text(title).color(t.color("text-primary"));
            title_el = match self.title_style {
                Some(style) => title_el.font(style),
                None => title_el.text_role(self.title_role),
            };
            if self.heading_role {
                title_el = title_el.role("heading");
            }
            if let Some(subtitle) = self.subtitle {
                let heading = col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(title_el.truncate())
                    .child(
                        text(subtitle)
                            .text_role(TextRole::Small)
                            .color(t.color("text-secondary"))
                            .literal_direction()
                            .truncate(),
                    );
                bar = bar.child(heading);
            } else {
                title_el = title_el.grow(1.0).shrink().min_w(0.0);
                title_el = if self.wrap_title {
                    title_el.wrap()
                } else {
                    title_el.truncate()
                };
                bar = bar.child(title_el);
            }
        }

        bar.children(self.actions).children(self.close_control)
    }
}

/// Framed square-cornered dialog or floating utility window built on [`Card`].
pub struct WindowFrame {
    card: Card,
    elevation: WindowElevation,
    header: Option<El>,
    body: Vec<El>,
    footer: Option<El>,
}

impl WindowFrame {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            card: Card::overlay()
                .pad_style(CardPadding::None)
                .no_gap()
                .role("dialog")
                .label(title),
            elevation: WindowElevation::None,
            header: None,
            body: Vec::new(),
            footer: None,
        }
    }

    pub fn alert(mut self) -> Self {
        self.card = self.card.role("alertdialog");
        self
    }

    pub fn region(mut self) -> Self {
        self.card = self.card.role("region");
        self
    }

    pub fn role(mut self, role: &'static str) -> Self {
        self.card = self.card.role(role);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.card = self.card.key(key);
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.card = self.card.description(description);
        self
    }

    pub fn surface(mut self, surface: CardSurface) -> Self {
        self.card = self.card.surface(surface);
        self
    }

    pub fn frame_border(mut self, border: CardBorder) -> Self {
        self.card = self.card.frame_border(border);
        self
    }

    pub fn pad_style(mut self, padding: CardPadding) -> Self {
        self.card = self.card.pad_style(padding);
        self
    }

    pub fn separate(mut self, gap: Space) -> Self {
        self.card = self.card.separate(gap);
        self
    }

    pub(crate) fn width_px(mut self, width: f32) -> Self {
        self.card = self.card.width_px(width);
        self
    }

    /// Applies a named responsive modal width preset clamped inside viewport horizontal padding.
    pub fn modal_width(self, preset: ModalWidth) -> Self {
        self.width_px(preset.clamp(crate::layout::viewport_size().0))
    }

    pub(crate) fn max_width_px(mut self, max_width: f32) -> Self {
        self.card = self.card.max_width_px(max_width);
        self
    }

    pub(crate) fn min_height_px(mut self, min_height: f32) -> Self {
        self.card = self.card.min_height_px(min_height);
        self
    }

    pub(crate) fn max_height_px(mut self, max_height: f32) -> Self {
        self.card = self.card.max_height_px(max_height);
        self
    }

    pub fn shrink_content(mut self) -> Self {
        self.card = self.card.shrink_content();
        self
    }

    pub fn elevation(mut self, elevation: WindowElevation) -> Self {
        self.elevation = elevation;
        self
    }

    pub fn header(mut self, header: El) -> Self {
        self.header = Some(header);
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.body.push(child);
        self
    }

    pub fn maybe_child(mut self, child: Option<El>) -> Self {
        if let Some(child) = child {
            self.body.push(child);
        }
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.body.extend(children);
        self
    }

    pub fn footer(mut self, footer: El) -> Self {
        self.footer = Some(footer);
        self
    }

    /// Builds the un-elevated framed surface so callers can attach drag tracking or key/modal
    /// handlers before calling elevation or anchoring.
    pub fn build_surface(self) -> El {
        self.build_surface_for(dark())
    }

    pub fn build_surface_for(self, is_dark: bool) -> El {
        self.card
            .maybe_child(self.header)
            .children(self.body)
            .maybe_child(self.footer)
            .build_for(is_dark)
    }

    pub fn build(self) -> El {
        self.build_for(dark())
    }

    pub fn build_for(self, is_dark: bool) -> El {
        let elevation = self.elevation;
        let surface = self.build_surface_for(is_dark);
        let k = kit(is_dark);
        match elevation {
            WindowElevation::None => surface,
            WindowElevation::Md => k.elevate(surface, &k.elevation.md),
            WindowElevation::Floating => k.elevate(surface, &k.elevation.floating),
            WindowElevation::Overlay => k.elevate(surface, &k.elevation.overlay),
        }
    }
}

/// Full-viewport `overlay-scrim` backdrop centering a modal dialog horizontally and vertically.
pub fn centered_backdrop(key: impl Into<String>, content: El) -> El {
    centered_backdrop_for(key, content, dark())
}

/// Centered modal dialog or alertdialog overlay backed by [`rune_kit::headless::Dialog`] /
/// [`rune_kit::headless::AlertDialog`], mounting CodeNomad's `overlay-scrim` backdrop, modal
/// focus trap, busy close lock, and optional `focus_return` in the host's local overlay space.
///
/// The panel key must end with `"-dialog"` because `rune-headless` (`51bc5b5`) unconditionally
/// keys the mounted panel via `dialog_key(id)` (`"{id}-dialog"`).
pub struct CenteredDialog {
    key: String,
    role: &'static str,
    panel: El,
    close: Option<TxHandler>,
    click_outside: Option<bool>,
    close_disabled: bool,
    focus_return: Option<String>,
    layer_pad: Space,
}

impl CenteredDialog {
    pub fn dialog(key: impl Into<String>, panel: El) -> Self {
        Self::new(key, "dialog", panel)
    }

    /// Creates a centered modal alert dialog (`role="alertdialog"`, `click_outside = false` by
    /// default via [`rune_kit::headless::AlertDialog`]).
    pub fn alert(key: impl Into<String>, panel: El) -> Self {
        Self::new(key, "alertdialog", panel)
    }

    pub fn new(key: impl Into<String>, role: &'static str, panel: El) -> Self {
        Self {
            key: key.into(),
            role,
            panel,
            close: None,
            click_outside: None,
            close_disabled: false,
            focus_return: None,
            layer_pad: Space::Md,
        }
    }

    pub fn click_outside(mut self, close: bool) -> Self {
        self.click_outside = Some(close);
        self
    }

    pub fn close_disabled(mut self, disabled: bool) -> Self {
        self.close_disabled = disabled;
        self
    }

    pub fn focus_return(mut self, target_key: impl Into<String>) -> Self {
        self.focus_return = Some(target_key.into());
        self
    }

    pub fn layer_pad(mut self, pad: Space) -> Self {
        self.layer_pad = pad;
        self
    }

    pub fn on_close_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.close = Some(TxHandler::new(f));
        self
    }

    pub fn on_close_handler(mut self, handler: TxHandler) -> Self {
        self.close = Some(handler);
        self
    }

    pub fn build(self) -> El {
        self.build_for(dark())
    }

    pub fn build_for(self, is_dark: bool) -> El {
        let id = self.key.strip_suffix("-dialog").expect("dialog panel key");
        let scrim = el().fill(tokens(is_dark).color("overlay-scrim"));
        let layer_box = col().center().pad(self.layer_pad);
        let mut layers = Vec::with_capacity(2);
        if self.role == "alertdialog" {
            let mut dialog = rune_kit::headless::AlertDialog::new(id)
                .open(true)
                .close_disabled(self.close_disabled)
                .scrim(scrim)
                .layer_box(layer_box)
                .content(self.panel);
            if let Some(outside) = self.click_outside {
                dialog = dialog.click_outside(outside);
            }
            if let Some(target) = self.focus_return {
                dialog = dialog.focus_return(target);
            }
            if let Some(close) = self.close {
                dialog = dialog.on_close_handler(close);
            }
            dialog.build(&mut layers);
        } else {
            let mut dialog = rune_kit::headless::Dialog::new(id)
                .open(true)
                .role(self.role)
                .close_disabled(self.close_disabled)
                .scrim(scrim)
                .layer_box(layer_box)
                .content(self.panel);
            if let Some(outside) = self.click_outside {
                dialog = dialog.click_outside(outside);
            }
            if let Some(target) = self.focus_return {
                dialog = dialog.focus_return(target);
            }
            if let Some(close) = self.close {
                dialog = dialog.on_close_handler(close);
            }
            dialog.build(&mut layers);
        }
        col()
            .key(format!("{}-backdrop", self.key))
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .children(layers)
            .raise()
    }
}

/// Mount Kit's scrim and focus trap in the host's local overlay coordinates.
/// The panel keeps the caller's `*-dialog` key for focus and automation.
pub(crate) fn centered_dialog(
    key: &str,
    role: &'static str,
    panel: El,
    close: Option<TxHandler>,
) -> El {
    let mut dialog = CenteredDialog::new(key, role, panel);
    if let Some(close) = close {
        dialog = dialog.click_outside(true).on_close_handler(close);
    }
    dialog.build()
}

/// Full-viewport `overlay-scrim` backdrop using an explicit `is_dark` theme flag.
pub fn centered_backdrop_for(key: impl Into<String>, content: El, is_dark: bool) -> El {
    let t = tokens(is_dark);
    col()
        .key(key.into())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .pad(Space::Md)
        .fill(t.color("overlay-scrim"))
        .child(content)
        .raise()
}

/// Computes a responsive modal card width clamped inside viewport horizontal padding.
pub(crate) fn clamped_modal_width(
    viewport_width: f32,
    max_width: f32,
    fallback_viewport: f32,
) -> f32 {
    let inset = tokens(dark()).space(Space::Md).px();
    let vw = if viewport_width > 0.0 {
        viewport_width
    } else {
        fallback_viewport
    };
    (vw - inset * 2.0).clamp(0.0, max_width)
}

/// Named modal dialog width presets clamped inside viewport horizontal padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModalWidth {
    /// Auth / pairing recovery dialog (`460 px` max, `1280 px` fallback viewport).
    Recovery,
    /// Directory browser modal and anchored browser sheet (`560 px` max, `1400 px` fallback viewport).
    Browser,
}

impl ModalWidth {
    pub fn clamp(self, viewport_width: f32) -> f32 {
        let (max_width, fallback_viewport) = match self {
            Self::Recovery => (460.0, 1280.0),
            Self::Browser => (560.0, 1400.0),
        };
        clamped_modal_width(viewport_width, max_width, fallback_viewport)
    }
}

/// Applies a [`ModalWidth`] preset and mounts a fit-height [`rune_kit::Dialog`] into `layers`.
pub fn mount_sized_dialog(
    dialog: rune_kit::Dialog,
    width: ModalWidth,
    viewport_width: f32,
    layers: &mut Vec<El>,
) {
    crate::layout::mount_dialog(dialog.fit().width(width.clamp(viewport_width)), layers);
}

#[cfg(test)]
#[path = "window_frame_tests.rs"]
mod tests;
