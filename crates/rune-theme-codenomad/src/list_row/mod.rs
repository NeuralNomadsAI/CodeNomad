//! Shared selectable list rows and hover/focus row action bands for CodeNomad Rune.
//!
//! Covers sessions, workspace tree entries, Git changes and history, worktrees, launcher rows,
//! Missions rows, history search hits, notification items, and Settings lists so comparable rows
//! share selection fills, hover/focus-within reveal, inset focus rings, dividers, and truncation.

mod actions;
mod row;
#[cfg(test)]
mod tests;

use crate::{layout::Layout, tokens};
use rune::{Color, El, TextStyle, text};

pub use actions::{
    ROW_INLINE_ACTION_GLYPH, ROW_INLINE_ACTION_TARGET, RowActionReveal, RowActionTone, RowActions,
    row_action, row_favorite, row_overflow_trigger,
};
pub use row::{ListRow, selectable_row_shell};

pub const DESKTOP_ROW_MIN_HEIGHT: f32 = 36.0;
pub const TOUCH_ROW_MIN_HEIGHT: f32 = 52.0;

/// Accessible role and selection state exposed on a list row's interactive element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowRole {
    TreeItem,
    Option,
    Button,
}

impl RowRole {
    pub(crate) fn apply(self, el: El, selected: bool) -> El {
        match self {
            Self::TreeItem => tree_item_aria(el, None, 1, None, selected, None),
            Self::Option => el.role("option").focus_selected(selected),
            Self::Button => el.role("button"),
        }
    }
}

/// Applies WAI-ARIA `treeitem` semantics through [`rune_kit::headless::tree::aria_tree_item`],
/// clamping `level` to `>= 1` and filtering out zero-valued sibling positions.
pub(crate) fn tree_item_aria(
    el: El,
    label: Option<&str>,
    level: u32,
    expanded: Option<bool>,
    selected: bool,
    pos_in_set: Option<(usize, usize)>,
) -> El {
    rune_kit::headless::tree::aria_tree_item(
        el,
        rune_kit::headless::tree::TreeItemAria {
            label,
            level: level.max(1),
            expanded,
            selected,
            pos_in_set: pos_in_set.filter(|&(pos, size)| pos > 0 && size > 0),
        },
    )
}

/// Visual selection and hover treatment for selectable rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowSelection {
    /// Transparent at rest with no hover overlay (for an inner primary button whose enclosing
    /// `selectable_row_shell` already paints selection and hover).
    Transparent,
    /// Transparent at rest with `surface-hover-overlay` on hover.
    None,
    /// `selection-neutral-bg` when selected, `surface-hover-overlay` on hover (Git file rows).
    Neutral,
    /// `selection-neutral-strong-bg` when selected, `surface-hover-overlay` on hover
    /// (Workspace tree, Settings binary rows).
    NeutralStrong,
    /// `list-item-highlight-bg` + 1 px `list-item-highlight-border` when selected,
    /// `surface-hover-overlay` on hover (Missions rows and task rows).
    Highlight,
    /// `menu-item-selected-bg` when selected, `menu-item-hover-bg` on hover
    /// (Launcher and picker list rows).
    Menu,
    /// `menu-item-selected-bg` when selected, `menu-item-hover-bg` on hover (Command palette).
    Palette,
    /// `surface-hover-overlay` for both selected and hovered states (History search hits).
    Search,
    /// Explicit fills and optional selected border for specialized rows (Session rows).
    Custom {
        selected_fill: Color,
        hover_fill: Color,
        selected_border: Option<Color>,
    },
}

impl RowSelection {
    /// Resolves `(rest_fill, hover_fill, selected_border_color)` for `dark` and `selected`.
    pub fn resolve(self, dark: bool, selected: bool) -> (Color, Option<Color>, Option<Color>) {
        let t = tokens(dark);
        match self {
            Self::Transparent => (Color::TRANSPARENT, None, None),
            Self::None => (
                Color::TRANSPARENT,
                Some(t.color("surface-hover-overlay")),
                None,
            ),
            Self::Neutral => {
                if selected {
                    (t.color("selection-neutral-bg"), None, None)
                } else {
                    (
                        Color::TRANSPARENT,
                        Some(t.color("surface-hover-overlay")),
                        None,
                    )
                }
            }
            Self::NeutralStrong => {
                if selected {
                    (t.color("selection-neutral-strong-bg"), None, None)
                } else {
                    (
                        Color::TRANSPARENT,
                        Some(t.color("surface-hover-overlay")),
                        None,
                    )
                }
            }
            Self::Highlight => {
                if selected {
                    (
                        t.color("list-item-highlight-bg"),
                        Some(t.color("surface-hover-overlay")),
                        Some(t.color("list-item-highlight-border")),
                    )
                } else {
                    (
                        Color::TRANSPARENT,
                        Some(t.color("surface-hover-overlay")),
                        None,
                    )
                }
            }
            Self::Menu => {
                if selected {
                    let bg = t.color("menu-item-selected-bg");
                    (bg, Some(bg), None)
                } else {
                    (
                        Color::TRANSPARENT,
                        Some(t.color("menu-item-hover-bg")),
                        None,
                    )
                }
            }
            Self::Palette => {
                if selected {
                    (
                        t.color("menu-item-selected-bg"),
                        Some(t.color("menu-item-hover-bg")),
                        None,
                    )
                } else {
                    (
                        Color::TRANSPARENT,
                        Some(t.color("menu-item-hover-bg")),
                        None,
                    )
                }
            }
            Self::Search => {
                let hover = t.color("surface-hover-overlay");
                (
                    if selected { hover } else { Color::TRANSPARENT },
                    Some(hover),
                    None,
                )
            }
            Self::Custom {
                selected_fill,
                hover_fill,
                selected_border,
            } => {
                if selected {
                    (selected_fill, Some(selected_fill), selected_border)
                } else {
                    (Color::TRANSPARENT, Some(hover_fill), None)
                }
            }
        }
    }
}

/// Inset keyboard focus ring style for selectable rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowFocusRing {
    /// Standard inset focus ring using `focus-ring-color`.
    Default,
    /// Accent inset focus ring using `accent-primary` (tree rows and session rows).
    Accent,
    /// No explicit row focus ring.
    None,
}

/// Bottom hairline separator for stacked list rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowDivider {
    None,
    /// 1 px `border-base` bottom border taking layout space (`border_layout`).
    Base,
    /// 1 px `border-base` bottom border painted inside the box (preserves fixed graph row pitch).
    BaseOverlay,
    /// 1 px `border-row` bottom border taking layout space (`border_layout`).
    Subtle,
}

/// Keyboard activation keys for an interactive row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowActivation {
    Enter,
    None,
}

/// Applies the shared inset focus ring for list rows.
pub fn apply_focus_ring(el: El, dark: bool, ring: RowFocusRing) -> El {
    let t = tokens(dark);
    let width = t.metric("windowIconFocus", "outlineWidth").px();
    match ring {
        RowFocusRing::Default => el.focus_ring(width, -width, t.color("focus-ring-color")),
        RowFocusRing::Accent => el.focus_ring(width, -width, t.color("accent-primary")),
        RowFocusRing::None => el,
    }
}

/// Applies a bottom hairline divider to a list row.
pub fn apply_divider(el: El, dark: bool, divider: RowDivider) -> El {
    let t = tokens(dark);
    match divider {
        RowDivider::None => el,
        RowDivider::Base => el
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
            .border_layout(),
        RowDivider::BaseOverlay => el.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base")),
        RowDivider::Subtle => el
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"))
            .border_layout(),
    }
}

/// Standard truncated single-line row title that shrinks cleanly inside flex rows.
pub fn row_title(label: &str, style: TextStyle, color: Color) -> El {
    text(label)
        .font(style)
        .color(color)
        .truncate()
        .min_w(0.0)
        .grow(1.0)
        .shrink()
}

/// Standard truncated single-line literal metadata (paths, URLs, IDs) in LTR direction.
pub fn row_literal(label: &str, style: TextStyle, color: Color) -> El {
    row_title(label, style, color).literal_direction()
}
