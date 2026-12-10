//! Branded and generic empty states across panels, pickers, dialogs and settings.
use crate::{
    Space, TextRole,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Align, Color, El, Icon, Span, TextStyle, col, el, icon, rich, row, text};

const LOGO_VIEW: f32 = 230.94;
const LOGO_SIZE: f32 = 64.0;
const LOGO_SIZE_NARROW: f32 = 51.2;
const BRAND_TITLE_SIZE: f32 = 30.0;
const BRAND_TITLE_LINE: f32 = 36.0;
const BRAND_TITLE_SIZE_NARROW: f32 = 24.0;
const BRAND_TITLE_LINE_NARROW: f32 = 32.0;
const CONTENT_MAX_WIDTH: f32 = 384.0;
const CODE_FONT_SIZE: f32 = 13.0;

// Translated from packages/ui/src/images/CodeNomad-Logo-OnDark.svg (-100 -115.47 200 230.94).
static LOGO_ON_DARK: Icon = Icon {
    name: "codenomad-logo-on-dark",
    view: LOGO_VIEW,
    body: r##"<g transform="translate(115.47 115.47)"><path fill="#000" d="M0 -104.973 L90.909 -52.486 L90.909 52.486 L0 104.973 L-90.909 52.486 L-90.909 -52.486Z"/><path fill="#fff" fill-rule="evenodd" d="M0 -115.47 L100 -57.735 L100 57.735 L0 115.47 L-100 57.735 L-100 -57.735ZM-81.818 -47.238 L-81.818 47.238 L0 94.475 L81.818 47.238 L81.818 -47.238 L0 -94.475ZM-9.091 -68.232 L-63.636 -36.74 L-63.636 36.74 L-9.091 68.232 L-9.091 9.091 L-27.273 9.091 L-27.273 36.74 L-45.455 26.243 L-45.455 -26.243 L-27.273 -36.74 L-27.273 -9.091 L-9.091 -9.091ZM9.091 -68.232 L63.636 -36.74 L63.636 36.74 L45.455 47.238 L45.455 -26.243 L27.273 -36.74 L27.273 57.735 L9.091 68.232Z"/></g>"##,
};

// Translated from packages/ui/src/images/CodeNomad-Logo-OnLight.svg (-100 -115.47 200 230.94).
static LOGO_ON_LIGHT: Icon = Icon {
    name: "codenomad-logo-on-light",
    view: LOGO_VIEW,
    body: r##"<g transform="translate(115.47 115.47)"><path fill="#fff" d="M0 -104.973 L90.909 -52.486 L90.909 52.486 L0 104.973 L-90.909 52.486 L-90.909 -52.486Z"/><path fill="#000" fill-rule="evenodd" d="M0 -115.47 L100 -57.735 L100 57.735 L0 115.47 L-100 57.735 L-100 -57.735ZM-81.818 -47.238 L-81.818 47.238 L0 94.475 L81.818 47.238 L81.818 -47.238 L0 -94.475ZM-9.091 -68.232 L-63.636 -36.74 L-63.636 36.74 L-9.091 68.232 L-9.091 9.091 L-27.273 9.091 L-27.273 36.74 L-45.455 26.243 L-45.455 -26.243 L-27.273 -36.74 L-27.273 -9.091 L-9.091 -9.091ZM9.091 -68.232 L63.636 -36.74 L63.636 36.74 L45.455 47.238 L45.455 -26.243 L27.273 -36.74 L27.273 57.735 L9.091 68.232Z"/></g>"##,
};

pub struct EmptyStateCopy<'a> {
    pub logo_alt: &'a str,
    pub brand_title: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub tip_command_palette: &'a str,
    pub tip_ask_about_codebase: &'a str,
    pub tip_attach_files_prefix: &'a str,
}

pub fn brand_logo_icon(size: f32) -> El {
    let glyph = if dark() {
        &LOGO_ON_DARK
    } else {
        &LOGO_ON_LIGHT
    };
    icon(glyph, size).a11y_hidden()
}

pub fn brand_logo(logo_alt: &str, size: f32) -> El {
    let glyph = if dark() {
        &LOGO_ON_DARK
    } else {
        &LOGO_ON_LIGHT
    };
    icon(glyph, size)
        .key("branded-empty-logo")
        .role("img")
        .label(logo_alt)
}

pub fn branded(copy: EmptyStateCopy<'_>, narrow: bool, viewport_height: Option<f32>) -> El {
    let t = tokens(dark());
    let semibold = t.number("font-weight-semibold").px();
    let regular = t.number("font-weight-regular").px();
    let primary = t.color("text-primary");
    let muted = t.color("text-muted");
    let base_size = t.number("font-size-base").px();
    let base_line = (base_size * t.number("line-height-normal").px()).ceil();
    let base_style = TextStyle::new(base_size, regular).lh(base_line);
    let title_size = t.number("font-size-xl").px();
    let title_line = (title_size * t.number("line-height-tight").px()).ceil();
    let title_style = TextStyle::new(title_size, regular).lh(title_line);
    let compact_height =
        narrow && viewport_height.is_some_and(|h| h.is_finite() && h > 0.0 && h < 360.0);
    let (logo_size, brand_size, brand_line) = if narrow {
        (
            LOGO_SIZE_NARROW,
            BRAND_TITLE_SIZE_NARROW,
            BRAND_TITLE_LINE_NARROW,
        )
    } else {
        (LOGO_SIZE, BRAND_TITLE_SIZE, BRAND_TITLE_LINE)
    };
    let brand_style = TextStyle::new(brand_size, semibold).lh(brand_line);
    let code_line = (CODE_FONT_SIZE * t.number("line-height-tight").px()).ceil();
    let code_style = TextStyle::new(CODE_FONT_SIZE, regular).lh(code_line).mono();

    let header_pb = if compact_height { Space::Md } else { Space::Xl };
    let title_pb = if compact_height { Space::Sm } else { Space::Md };
    let description_pb = if compact_height { Space::Md } else { Space::Lg };
    let pad_x = t.space(Space::Xl).px() * 2.0;
    let pad_y = if compact_height {
        t.space(Space::Md).px()
    } else {
        pad_x
    };

    let header = col()
        .items_center()
        .gap(t.space(Space::Md).px())
        .pb(t.space(header_pb).px())
        .child(brand_logo(copy.logo_alt, logo_size))
        .child(
            text(copy.brand_title)
                .key("branded-empty-brand-title")
                .font(brand_style)
                .color(primary)
                .align(Align::Center)
                .role("heading"),
        );

    let attach_tip = row()
        .key("branded-empty-tip-attach")
        .w_full()
        .min_w(0.0)
        .items_center()
        .justify_center()
        .flex_wrap()
        .gap(t.space(Space::Xs).px())
        .child(
            text(copy.tip_attach_files_prefix)
                .font(base_style)
                .color(muted)
                .align(Align::Center),
        )
        .child(
            row()
                .key("branded-empty-tip-at")
                .fill(t.color("surface-code"))
                .px(6.0)
                .py(2.0)
                .radius(0.0)
                .child(text("@").font(code_style).color(muted)),
        );

    let tips = col()
        .key("branded-empty-tips")
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .child(
            text(copy.tip_command_palette)
                .key("branded-empty-tip-palette")
                .font(base_style)
                .color(muted)
                .wrap()
                .align(Align::Center),
        )
        .child(
            text(copy.tip_ask_about_codebase)
                .key("branded-empty-tip-codebase")
                .font(base_style)
                .color(muted)
                .wrap()
                .align(Align::Center),
        )
        .child(attach_tip);

    let content = col()
        .key("branded-empty-content")
        .w_full()
        .min_w(0.0)
        .max_w(CONTENT_MAX_WIDTH)
        .items_center()
        .child(header)
        .child(
            text(copy.title)
                .key("branded-empty-title")
                .font(title_style)
                .color(primary)
                .wrap()
                .align(Align::Center)
                .pb(t.space(title_pb).px()),
        )
        .child(
            text(copy.description)
                .key("branded-empty-description")
                .font(base_style)
                .color(muted)
                .wrap()
                .align(Align::Center)
                .pb(t.space(description_pb).px()),
        )
        .child(tips);

    col()
        .key("branded-empty-state")
        .w_full()
        .min_w(0.0)
        .items_center()
        .px(pad_x)
        .py(pad_y)
        .child(content)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmptyVariant {
    Row,
    Boxed,
    Panel,
    Note,
}

pub struct EmptyState {
    variant: EmptyVariant,
    title: String,
    detail: Option<String>,
    icon: Option<(&'static Icon, f32, Color)>,
    centered: bool,
    pad: Option<Space>,
    padding_xy: Option<(Space, Space)>,
    min_height: Option<f32>,
    text_role: Option<TextRole>,
    font: Option<TextStyle>,
    title_color: Option<Color>,
    key: Option<String>,
    live_status: bool,
}

impl EmptyState {
    /// Compact inline empty/no-results row (pickers, lists, tool sections).
    pub fn row(message: impl Into<String>) -> Self {
        Self {
            variant: EmptyVariant::Row,
            title: message.into(),
            detail: None,
            icon: None,
            centered: false,
            pad: Some(Space::Md),
            padding_xy: None,
            min_height: None,
            text_role: Some(TextRole::Small),
            font: None,
            title_color: None,
            key: None,
            live_status: true,
        }
    }

    /// Square bordered inset empty-state card (Settings sections).
    pub fn boxed(message: impl Into<String>) -> Self {
        Self {
            variant: EmptyVariant::Boxed,
            ..Self::row(message)
        }
    }

    /// Centered whole-panel empty state with optional icon and detail copy.
    pub fn panel(title: impl Into<String>) -> Self {
        Self {
            variant: EmptyVariant::Panel,
            centered: true,
            pad: Some(Space::Lg),
            ..Self::row(title)
        }
    }

    /// Flush-left italic muted status copy without card framing (right-panel Status sections).
    pub fn note(message: impl Into<String>) -> Self {
        Self {
            variant: EmptyVariant::Note,
            pad: None,
            ..Self::row(message)
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn icon(mut self, glyph: &'static Icon, size: f32, color: Color) -> Self {
        self.icon = Some((glyph, size, color));
        self
    }

    pub fn centered(mut self) -> Self {
        self.centered = true;
        self
    }

    pub fn pad(mut self, space: Space) -> Self {
        self.pad = Some(space);
        self.padding_xy = None;
        self
    }

    pub fn pad_xy(mut self, px: Space, py: Space) -> Self {
        self.padding_xy = Some((px, py));
        self.pad = None;
        self
    }

    pub fn min_height(mut self, min_h: f32) -> Self {
        self.min_height = Some(min_h);
        self
    }

    pub fn text_role(mut self, role: TextRole) -> Self {
        self.text_role = Some(role);
        self
    }

    pub fn font(mut self, font: TextStyle) -> Self {
        self.font = Some(font);
        self
    }

    pub fn title_color(mut self, color: Color) -> Self {
        self.title_color = Some(color);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn live_status(mut self, live: bool) -> Self {
        self.live_status = live;
        self
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        let t = tokens(dark);
        match self.variant {
            EmptyVariant::Boxed => {
                let mut msg = text(self.title)
                    .font(t.text(self.text_role.unwrap_or(TextRole::Small)))
                    .color(t.color("text-muted"))
                    .wrap();
                if self.live_status {
                    msg = msg.role("status");
                }
                let mut box_el = el()
                    .full_width()
                    .min_w(0.0)
                    .padding(t.space(self.pad.unwrap_or(Space::Md)).px())
                    .fill(t.color("surface-inset"))
                    .border(1.0, t.color("border-base"))
                    .child(msg);
                if let Some(key) = self.key {
                    box_el = box_el.key(key);
                }
                box_el
            }
            EmptyVariant::Note => {
                let size = t.number("font-size-sm").px();
                let font = TextStyle::new(size, t.number("font-weight-regular").px())
                    .lh(size * t.number("line-height-normal").px());
                let len = self.title.len();
                let mut el = rich(self.title, vec![Span::new(0, len).italic()])
                    .font(font)
                    .color(t.color("text-muted"))
                    .opacity(0.55)
                    .wrap();
                if self.live_status {
                    el = el.role("status");
                }
                if let Some(key) = self.key {
                    el = el.key(key);
                }
                el
            }
            EmptyVariant::Row => {
                let mut msg = text(self.title)
                    .color(t.color("text-muted"))
                    .shrink()
                    .min_w(0.0)
                    .wrap();
                if let Some(font) = self.font {
                    msg = msg.font(font);
                } else {
                    msg = msg.font(t.text(self.text_role.unwrap_or(TextRole::Small)));
                }
                if self.centered {
                    msg = msg.align(Align::Center);
                }
                let mut container = row().full_width().min_w(0.0);
                if let Some((px, py)) = self.padding_xy {
                    container = container.px(t.space(px).px()).py(t.space(py).px());
                } else if let Some(pad) = self.pad {
                    container = container.padding(t.space(pad).px());
                }
                if self.centered {
                    container = container.center();
                }
                if self.live_status {
                    container = container.role("status");
                }
                if let Some(key) = self.key {
                    container = container.key(key);
                }
                container.child(msg)
            }
            EmptyVariant::Panel => {
                let title_size = t.number("font-size-sm").px();
                let default_title_style =
                    TextStyle::new(title_size, t.number("font-weight-medium").px())
                        .lh(title_size * t.number("line-height-normal").px());
                let detail_size = t.number("font-size-xs").px();
                let detail_style =
                    TextStyle::new(detail_size, t.number("font-weight-regular").px())
                        .lh(detail_size * t.number("line-height-normal").px());
                let has_detail_or_primary = self.detail.is_some() || self.icon.is_some();
                let mut block = col()
                    .full_width()
                    .min_w(0.0)
                    .padding(t.space(self.pad.unwrap_or(Space::Lg)).px())
                    .center()
                    .gap(t.space(Space::Sm).px());
                if let Some(min_h) = self.min_height {
                    block = block.min_h(min_h);
                }
                if let Some(key) = self.key {
                    block = block.key(key);
                }
                if self.live_status {
                    block = block.role("status");
                }
                if let Some((glyph, size, color)) = self.icon {
                    block = block.child(icon(glyph, size).color(color).a11y_hidden());
                }
                let title_color = self.title_color.unwrap_or_else(|| {
                    if self.detail.is_some() {
                        t.color("text-primary")
                    } else if has_detail_or_primary {
                        t.color("text-secondary")
                    } else {
                        t.color("text-muted")
                    }
                });
                let mut title_el = text(self.title)
                    .color(title_color)
                    .align(Align::Center)
                    .wrap_anywhere();
                if let Some(font) = self.font {
                    title_el = title_el.font(font);
                } else if has_detail_or_primary {
                    title_el = title_el.font(default_title_style);
                } else {
                    title_el = title_el.font(t.text(self.text_role.unwrap_or(TextRole::Small)));
                }
                block = block.child(title_el);
                if let Some(detail) = self.detail {
                    block = block.child(
                        text(detail)
                            .font(detail_style)
                            .color(t.color("text-secondary"))
                            .align(Align::Center)
                            .wrap_anywhere(),
                    );
                }
                block
            }
        }
    }
}
