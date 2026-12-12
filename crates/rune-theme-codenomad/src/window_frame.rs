//! Shared utility headers, modal/floating window frames and centered scrim backdrops.
//!
//! Persistent utility windows and transcript-covering previews place
//! [`window_control::close_button`] at the trailing upper right of their top toolbar,
//! never in a dedicated row.
use crate::{
    Length, Space, TextRole,
    card::{Card, CardBorder, CardPadding, CardSurface},
    kit,
    layout::{Layout, dark},
    tokens,
    window_control::{CloseKind, close_button},
};
use rune::{El, TextStyle, Tx, col, row, text};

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

    pub fn title_style(mut self, style: TextStyle) -> Self {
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

    pub fn height_px(mut self, height: f32) -> Self {
        self.height = Some(HeaderHeight::Fixed(height));
        self
    }

    pub fn min_height_px(mut self, min_height: f32) -> Self {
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
        let mut btn = close_button(kind, label, on_close);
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

    pub fn width_px(mut self, width: f32) -> Self {
        self.card = self.card.width_px(width);
        self
    }

    pub fn max_width_px(mut self, max_width: f32) -> Self {
        self.card = self.card.max_width_px(max_width);
        self
    }

    pub fn min_height_px(mut self, min_height: f32) -> Self {
        self.card = self.card.min_height_px(min_height);
        self
    }

    pub fn max_height_px(mut self, max_height: f32) -> Self {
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

/// Mount Kit's scrim and focus trap in the host's local overlay coordinates.
/// The panel keeps the caller's `*-dialog` key for focus and automation.
pub(crate) fn centered_dialog(
    key: &str,
    role: &'static str,
    panel: El,
    close: Option<rune::TxHandler>,
) -> El {
    let id = key.strip_suffix("-dialog").expect("dialog panel key");
    let mut dialog = rune_kit::headless::Dialog::new(id)
        .open(true)
        .role(role)
        .content(panel)
        .layer_box(col().center().pad(Space::Md));
    if let Some(close) = close {
        dialog = dialog.on_close_handler(close);
    }
    let mut layers = Vec::with_capacity(2);
    dialog.build(&mut layers);
    col()
        .key(format!("{key}-backdrop"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(tokens(dark()).color("overlay-scrim"))
        .children(layers)
        .raise()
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
pub fn clamped_modal_width(viewport_width: f32, max_width: f32, fallback_viewport: f32) -> f32 {
    let inset = tokens(dark()).space(Space::Md).px();
    let vw = if viewport_width > 0.0 {
        viewport_width
    } else {
        fallback_viewport
    };
    (vw - inset * 2.0).clamp(0.0, max_width)
}
