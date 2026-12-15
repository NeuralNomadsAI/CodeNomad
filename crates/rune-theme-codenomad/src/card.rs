//! Shared square-cornered card containers keyed by semantic surface role.
use crate::{
    Space,
    layout::{Layout, dark},
    tokens,
};
use rune::{Color, El, ScrollSpec, col};

/// Half-alpha `border-base` used by subtle status/usage cards, tracks, and popover headers.
pub(crate) fn subtle_border_color(dark: bool) -> Color {
    tokens(dark).color("border-base").alpha(0.5)
}

/// Semantic surface role for a card container (`AGENTS.md` surface rules).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardSurface {
    /// Reading areas (transcript, editors, diffs, main panel bodies, launcher cards).
    Canvas,
    /// Code, shell, log, diagnostics output, status and briefing cards (`--surface-inset`).
    Inset,
    /// Code/tool/reasoning inset bodies (`--surface-code`, alias of `--surface-inset`).
    Code,
    /// Secondary framed cards and panels (`--surface-secondary`).
    Secondary,
    /// Floating windows, dialogs, popovers and editor overlays (`--surface-overlay`).
    Overlay,
    /// Transparent card shell relying on an outer surface (framed code/diff wrappers, settings sections).
    Transparent,
}

impl CardSurface {
    pub(crate) fn color_role(self) -> Option<&'static str> {
        match self {
            Self::Canvas => Some("surface-canvas"),
            Self::Inset => Some("surface-inset"),
            Self::Code => Some("surface-code"),
            Self::Secondary => Some("surface-secondary"),
            Self::Overlay => Some("surface-overlay"),
            Self::Transparent => None,
        }
    }
}

/// Border treatment for a card container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardBorder {
    /// Standard `1px` `border-base` frame.
    Base,
    /// Subtle `1px` `border-base` at 50% opacity (status/usage cards).
    Subtle,
    /// Emphasized `1px` `border-strong` frame (reasoning body, color editor).
    Strong,
    /// `1px` `border-divider` frame (log blocks).
    Divider,
    /// `1px` `border-muted` frame (mission inset boxes).
    Muted,
    /// Bottom-only `1px` `border-divider` separator (settings section blocks).
    BottomDivider,
    /// Borderless container.
    None,
}

/// Normalized padding presets for card bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardPadding {
    /// Zero padding (framed cards whose header/body manage their own insets, or flush tool IO).
    None,
    /// Compact `Space::Sm` (8 px) uniform padding.
    Compact,
    /// Regular `Space::Md` (12 px) uniform padding.
    Regular,
    /// Comfortable `Space::Lg` (16 px) uniform padding.
    Comfortable,
    /// Horizontal `Space::Md` (12 px) and vertical `Space::Sm` (8 px) panel padding.
    Panel,
    /// Settings section vertical rhythm (`14px` top/bottom).
    Section,
}

/// Square-cornered card container with normalized surface role, border and padding.
pub struct Card {
    surface: CardSurface,
    border: CardBorder,
    padding: CardPadding,
    gap: Option<Space>,
    key: Option<String>,
    role: Option<&'static str>,
    label: Option<String>,
    description: Option<String>,
    help: Option<String>,
    width: Option<f32>,
    max_width: Option<f32>,
    min_height: Option<f32>,
    max_height: Option<f32>,
    shrink_content: bool,
    scroll: Option<ScrollSpec>,
    no_motion: bool,
    children: Vec<El>,
}

impl Card {
    pub fn new(surface: CardSurface) -> Self {
        Self {
            surface,
            border: CardBorder::Base,
            padding: CardPadding::Compact,
            gap: Some(Space::Sm),
            key: None,
            role: None,
            label: None,
            description: None,
            help: None,
            width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            shrink_content: false,
            scroll: None,
            no_motion: false,
            children: Vec::new(),
        }
    }

    pub fn canvas() -> Self {
        Self::new(CardSurface::Canvas)
    }

    pub fn inset() -> Self {
        Self::new(CardSurface::Inset)
    }

    pub fn code() -> Self {
        Self::new(CardSurface::Code)
    }

    pub fn secondary() -> Self {
        Self::new(CardSurface::Secondary)
    }

    pub fn overlay() -> Self {
        Self::new(CardSurface::Overlay)
    }

    pub fn transparent() -> Self {
        Self::new(CardSurface::Transparent)
    }

    /// Settings section block separated by a bottom divider with normalized vertical rhythm.
    pub fn section() -> Self {
        Self::new(CardSurface::Transparent)
            .frame_border(CardBorder::BottomDivider)
            .pad_style(CardPadding::Section)
            .separate(Space::Sm)
            .no_motion()
    }

    pub fn surface(mut self, surface: CardSurface) -> Self {
        self.surface = surface;
        self
    }

    pub fn frame_border(mut self, border: CardBorder) -> Self {
        self.border = border;
        self
    }

    pub fn pad_style(mut self, padding: CardPadding) -> Self {
        self.padding = padding;
        self
    }

    pub fn separate(mut self, gap: Space) -> Self {
        self.gap = Some(gap);
        self
    }

    pub fn no_gap(mut self) -> Self {
        self.gap = None;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn role(mut self, role: &'static str) -> Self {
        self.role = Some(role);
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub(crate) fn width_px(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub(crate) fn max_width_px(mut self, max_width: f32) -> Self {
        self.max_width = Some(max_width);
        self
    }

    pub(crate) fn min_height_px(mut self, min_height: f32) -> Self {
        self.min_height = Some(min_height);
        self
    }

    pub(crate) fn max_height_px(mut self, max_height: f32) -> Self {
        self.max_height = Some(max_height);
        self
    }

    pub fn shrink_content(mut self) -> Self {
        self.shrink_content = true;
        self
    }

    pub fn scrollable(mut self, spec: ScrollSpec) -> Self {
        self.scroll = Some(spec);
        self
    }

    pub fn no_motion(mut self) -> Self {
        self.no_motion = true;
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.children.push(child);
        self
    }

    pub fn maybe_child(mut self, child: Option<El>) -> Self {
        if let Some(child) = child {
            self.children.push(child);
        }
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn build(self) -> El {
        self.build_for(dark())
    }

    pub fn build_for(self, is_dark: bool) -> El {
        let t = tokens(is_dark);
        let mut root = col().min_w(0.0);
        if let Some(width) = self.width {
            root = root.w(width);
        } else {
            root = root.full_width();
        }
        if let Some(max_width) = self.max_width {
            root = root.max_w(max_width);
        }
        if let Some(min_height) = self.min_height {
            root = root.min_h(min_height);
        }
        if let Some(max_height) = self.max_height {
            root = root.max_h(max_height);
        }
        if self.shrink_content {
            root = root.shrink();
        }
        if let Some(key) = self.key {
            root = root.key(key);
        }
        if let Some(role) = self.role {
            root = root.role(role);
        }
        if let Some(label) = self.label {
            root = root.label(label);
        }
        if let Some(description) = self.description {
            root = root.description(description);
        }
        if let Some(help) = self.help {
            root = root.help(help);
        }
        if let Some(color_role) = self.surface.color_role() {
            root = root.fill(t.color(color_role));
        }
        root = match self.border {
            CardBorder::Base => root.border(1.0, t.color("border-base")).border_layout(),
            CardBorder::Subtle => root
                .border(1.0, subtle_border_color(is_dark))
                .border_layout(),
            CardBorder::Strong => root.border(1.0, t.color("border-strong")).border_layout(),
            CardBorder::Divider => root.border(1.0, t.color("border-divider")).border_layout(),
            CardBorder::Muted => root.border(1.0, t.color("border-muted")).border_layout(),
            CardBorder::BottomDivider => {
                root.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
            }
            CardBorder::None => root,
        };
        root = match self.padding {
            CardPadding::None => root,
            CardPadding::Compact => root.pad(Space::Sm),
            CardPadding::Regular => root.pad(Space::Md),
            CardPadding::Comfortable => root.pad(Space::Lg),
            CardPadding::Panel => root.px(t.space(Space::Md).px()).py(t.space(Space::Sm).px()),
            CardPadding::Section => root.py(14.0),
        };
        if let Some(gap) = self.gap {
            root = root.separate(gap);
        }
        if self.no_motion {
            root = root.motion(rune::Spring::NONE);
        }
        let root = root.children(self.children);
        match self.scroll {
            Some(spec) => root.scroll(spec).hover_scrollbar(),
            None => root,
        }
    }
}

/// Framed square card with a top header element and body element sharing `border-base`.
pub fn framed(surface: CardSurface, header: El, body: El) -> El {
    Card::new(surface)
        .pad_style(CardPadding::None)
        .no_gap()
        .child(header)
        .child(body)
        .build()
}
