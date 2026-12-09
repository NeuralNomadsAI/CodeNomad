use crate::{
    Length, Space,
    action_menu::MenuTrigger,
    favorite_star,
    icon_button::{IconButton, IconButtonProfile},
    layout, tokens,
};
use rune::{Color, El, Icon, Spring, Tx, row};

/// Target side in px for inline desktop row actions (sessions, worktree options).
pub const ROW_INLINE_ACTION_TARGET: f32 = 20.0;
/// Glyph size in px for inline desktop row actions.
pub const ROW_INLINE_ACTION_GLYPH: f32 = 12.0;
const OVERFLOW_COMPACT_GLYPH: f32 = 14.0;

/// Semantic tone for an inline row action button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowActionTone {
    Default,
    Danger,
}

/// Visibility policy for a row's trailing action strip inside a `.hover_group()` row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowActionReveal {
    /// Hidden at rest (`opacity 0.0`), revealed (`opacity 1.0`) when the enclosing row is
    /// hovered or receives keyboard focus-within.
    HoverOrFocus,
    /// Always visible at rest (`opacity 1.0`) — used for touch/coarse-pointer layouts, open
    /// overflow menus, active pinned states, or explicit focus-within tracking.
    Always,
}

impl RowActionReveal {
    pub const fn from_always(always: bool) -> Self {
        if always {
            Self::Always
        } else {
            Self::HoverOrFocus
        }
    }

    const fn rest_opacity(self) -> f32 {
        match self {
            Self::HoverOrFocus => 0.0,
            Self::Always => 1.0,
        }
    }
}

struct OverlaySpec {
    pad_x: f32,
    backdrop: Color,
    strip_fill: Color,
}

/// Shared trailing action strip for selectable list rows.
///
/// Pairs with an enclosing `.hover_group()` row (`ListRow` or `selectable_row_shell`) so actions
/// reveal consistently on pointer hover and keyboard focus-within while staying visible at rest
/// for touch layouts, active states, and open overflow menus.
pub struct RowActions {
    key: Option<String>,
    reveal: RowActionReveal,
    gap: Option<f32>,
    pl: Option<f32>,
    pr: Option<f32>,
    overlay: Option<OverlaySpec>,
    children: Vec<El>,
}

impl RowActions {
    pub fn new(reveal: RowActionReveal) -> Self {
        Self {
            key: None,
            reveal,
            gap: None,
            pl: None,
            pr: None,
            overlay: None,
            children: Vec::new(),
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = Some(gap);
        self
    }

    pub fn pl(mut self, pl: f32) -> Self {
        self.pl = Some(pl);
        self
    }

    pub fn pr(mut self, pr: f32) -> Self {
        self.pr = Some(pr);
        self
    }

    /// Pins the action strip over the trailing edge of the row with an opaque backdrop so row
    /// titles retain full width at rest and revealing actions never shifts layout.
    pub fn overlay(mut self, pad_x: f32, backdrop: Color, strip_fill: Color) -> Self {
        self.overlay = Some(OverlaySpec {
            pad_x,
            backdrop,
            strip_fill,
        });
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.children.push(child);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        let t = tokens(dark);
        let gap = self
            .gap
            .unwrap_or_else(|| t.metric("fileRowActions", "gap").px());
        if let Some(spec) = self.overlay {
            let mut strip = row()
                .h_full()
                .items_center()
                .pl(self.pl.unwrap_or_else(|| t.space(Space::Xs).px()))
                .gap(gap)
                .fill(spec.strip_fill)
                .children(self.children);
            if let Some(pr) = self.pr {
                strip = strip.pr(pr);
            }
            let mut wrap = row()
                .pin(None, Some(0.0), Some(spec.pad_x), Some(0.0))
                .items_center()
                .fill(spec.backdrop)
                .motion(Spring::NONE)
                .group_opacity(self.reveal.rest_opacity(), 1.0)
                .child(strip);
            if let Some(key) = self.key {
                wrap = wrap.key(key);
            }
            return wrap;
        }
        let mut strip = row()
            .items_center()
            .gap(gap)
            .motion(Spring::NONE)
            .group_opacity(self.reveal.rest_opacity(), 1.0)
            .children(self.children);
        if let Some(key) = self.key {
            strip = strip.key(key);
        }
        if let Some(pl) = self.pl {
            strip = strip.pl(pl);
        }
        if let Some(pr) = self.pr {
            strip = strip.pr(pr);
        }
        strip
    }
}

/// Inline row icon action using `IconButtonProfile::RowInline` (20×20 / 12 px, accent focus ring,
/// neutral rest ink, Danger hover/press fills for `RowActionTone::Danger`, focusable when disabled
/// so disabled explanations remain keyboard-reachable).
pub fn row_action<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    tone: RowActionTone,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    row_action_with_description(key, glyph, label, None, disabled, tone, activate)
}

/// Inline row icon action with an optional accessible description (e.g. why a disabled action is
/// currently unavailable).
pub fn row_action_with_description<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label: &str,
    description: Option<&str>,
    disabled: bool,
    tone: RowActionTone,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut button = match tone {
        RowActionTone::Default => IconButton::action(glyph, label),
        RowActionTone::Danger => IconButton::danger(glyph, label),
    };
    if let Some(desc) = description {
        button = button.description(desc);
    }
    build_row_inline(button, key, disabled, activate)
}

/// Inline favorite star toggle for list rows, sharing `favorite_star::toggle` and
/// `IconButtonProfile::RowInline`.
pub fn row_favorite<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    favorite: bool,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    build_row_inline(
        favorite_star::toggle(label, favorite),
        key,
        disabled,
        activate,
    )
}

fn build_row_inline<S: 'static>(
    button: IconButton<S>,
    key: &str,
    disabled: bool,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    button
        .profile(IconButtonProfile::RowInline)
        .key(key)
        .disabled(disabled)
        .focusable_when_disabled(true)
        .on_press_tx(activate)
        .build()
}

/// Shared `…` overflow trigger for compact desktop and touch list rows.
pub fn row_overflow_trigger(label: &str, comfortable: bool) -> MenuTrigger {
    let t = tokens(layout::dark());
    let (side, glyph) = if comfortable {
        (
            t.length(Length::TouchTarget).px(),
            t.length(Length::Icon).px(),
        )
    } else {
        (ROW_INLINE_ACTION_TARGET, OVERFLOW_COMPACT_GLYPH)
    };
    MenuTrigger::compact(label)
        .size(side)
        .icon_size(glyph)
        .focus_ring_role("accent-primary")
}
