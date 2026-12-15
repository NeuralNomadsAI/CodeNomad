use super::{CHECKBOX_CELL_SIZE, ROW_CHECKBOX_SIZE, checkbox_indicator};
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Cursor, El, Spring, TextStyle, Tx, row, text};
use rune_kit::{Acts, headless};

#[derive(Clone, Copy)]
enum CheckboxLayout {
    Standard,
    Cell,
    RowCell,
    SettingRow,
    Compact,
    CompactRow,
    Custom,
}

/// Unified kit-backed square checkbox (`role="checkbox"`, Space + Enter activation).
pub struct Checkbox {
    label: String,
    description: Option<String>,
    checked: bool,
    indeterminate: bool,
    disabled: bool,
    locked: bool,
    layout: CheckboxLayout,
    primary_label: bool,
    wrapping: bool,
    align_start: bool,
    row_hover: bool,
    inset_ring: bool,
    custom_content: Option<El>,
    acts: Acts,
}

impl Checkbox {
    /// Standard labeled checkbox (dialogs, confirmations, worktrees, trust prompts).
    pub fn new(label: impl Into<String>, checked: bool) -> Self {
        Self::with_layout(label, checked, CheckboxLayout::Standard)
    }

    /// Standalone square checkbox cell without visible label (Settings tables, Missions).
    pub fn cell(label: impl Into<String>, checked: bool) -> Self {
        Self::with_layout(label, checked, CheckboxLayout::Cell)
    }

    /// Standalone inline row selection checkbox (Sidebar filter bar selection).
    pub fn row_cell(label: impl Into<String>, checked: bool) -> Self {
        let mut cb = Self::with_layout(label, checked, CheckboxLayout::RowCell);
        cb.row_hover = true;
        cb.inset_ring = true;
        cb
    }

    /// Full-width wrapping Settings checkbox row (`min_h(38)`).
    pub fn setting_row(label: impl Into<String>, checked: bool) -> Self {
        let mut cb = Self::with_layout(label, checked, CheckboxLayout::SettingRow);
        cb.primary_label = true;
        cb.wrapping = true;
        cb
    }

    /// Compact inline labeled checkbox (Sidebar scope filters, Launcher options, History search).
    pub fn compact(label: impl Into<String>, checked: bool) -> Self {
        let mut cb = Self::with_layout(label, checked, CheckboxLayout::Compact);
        cb.row_hover = true;
        cb.inset_ring = true;
        cb
    }

    /// Full-width compact labeled checkbox row (Git Amend toggle).
    pub fn compact_row(label: impl Into<String>, checked: bool) -> Self {
        let mut cb = Self::with_layout(label, checked, CheckboxLayout::CompactRow);
        cb.row_hover = true;
        cb.inset_ring = true;
        cb
    }

    /// Custom-body checkbox row (e.g. model visibility row with name + mono ID).
    pub(crate) fn custom(label: impl Into<String>, checked: bool, content: El) -> Self {
        let mut cb = Self::with_layout(label, checked, CheckboxLayout::Custom);
        cb.custom_content = Some(content);
        cb.row_hover = true;
        cb.inset_ring = true;
        cb
    }

    fn with_layout(label: impl Into<String>, checked: bool, layout: CheckboxLayout) -> Self {
        Self {
            label: label.into(),
            description: None,
            checked,
            indeterminate: false,
            disabled: false,
            locked: false,
            layout,
            primary_label: false,
            wrapping: false,
            align_start: false,
            row_hover: false,
            inset_ring: false,
            custom_content: None,
            acts: Acts::default(),
        }
    }

    pub fn indeterminate(mut self, on: bool) -> Self {
        self.indeterminate = on;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Keep focusable (`aria-disabled="true"`) while blocking toggles (reorderable locked items).
    pub fn locked(mut self, locked: bool) -> Self {
        self.locked = locked;
        self
    }

    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// Render the label in primary body typography instead of compact secondary ink.
    pub fn primary_label(mut self) -> Self {
        self.primary_label = true;
        self
    }

    pub(crate) fn wrapping_label(mut self) -> Self {
        self.wrapping = true;
        self
    }

    pub(crate) fn top_aligned(mut self) -> Self {
        self.align_start = true;
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    fn interactive(&self) -> bool {
        !self.disabled && !self.locked
    }

    pub fn build(mut self) -> El {
        let dark = layout::dark();
        let t = tokens(dark);
        let k = kit(dark);
        let touch = layout::touch_controls();
        let touch_side = t.length(Length::TouchTarget).px();
        let interactive = !self.disabled && !self.locked;
        if matches!(self.layout, CheckboxLayout::Cell | CheckboxLayout::RowCell) {
            let side = if touch {
                touch_side
            } else if self.row_hover {
                ROW_CHECKBOX_SIZE
            } else {
                CHECKBOX_CELL_SIZE
            };
            let mut cell = rune_kit::Checkbox::new(self.checked)
                .indeterminate(self.indeterminate)
                .label(self.label)
                .hide_label()
                .build(&k)
                .size(side, side)
                .center()
                .motion(Spring::NONE);
            // Keep `aria-description` off `rune_kit::Checkbox::description`, which renders
            // a visible description column even when `.hide_label()` is set.
            if let Some(desc) = self.description {
                cell = cell.description(desc);
            }
            if self.inset_ring {
                cell = k.focus_ring(cell, 1.0, -1.0);
            }
            if self.row_hover && interactive {
                cell = cell.hover(t.color("surface-hover-overlay"));
            }
            if self.disabled {
                return k.disabled_dim(
                    finish_checkbox_activation(
                        cell.disabled(true).focusable(false),
                        self.acts,
                        true,
                        false,
                    ),
                    true,
                );
            }
            return finish_checkbox_activation(cell, self.acts, false, self.locked);
        }
        let indicator = checkbox_indicator(self.checked, self.indeterminate, self.disabled);
        let indicator = if !self.inset_ring {
            k.focus_ring(indicator, 2.0, 2.0)
        } else {
            indicator
        };
        let indicator = if self.align_start {
            indicator.mt(2.0)
        } else {
            indicator
        };

        let mut visual = match self.layout {
            CheckboxLayout::Cell | CheckboxLayout::RowCell => unreachable!(),
            CheckboxLayout::SettingRow => {
                let text_el = text(self.label.as_str())
                    .font(crate::settings::setting_label_style())
                    .color(if self.disabled {
                        t.color("text-muted")
                    } else {
                        t.color("text-primary")
                    })
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .wrap()
                    .a11y_hidden();
                row()
                    .full_width()
                    .min_w(0.0)
                    .min_h(if touch { touch_side } else { 38.0 })
                    .py(6.0)
                    .center_y()
                    .separate(Space::Sm)
                    .child(indicator)
                    .child(text_el)
            }
            CheckboxLayout::Compact => {
                let label_color = if self.disabled {
                    t.color("text-muted")
                } else if self.primary_label {
                    t.color("text-primary")
                } else {
                    t.color("text-secondary")
                };
                let label_el = if self.primary_label {
                    text(self.label.as_str())
                        .font(TextStyle::new(14.0, t.number("font-weight-regular").px()).lh(20.0))
                        .color(label_color)
                        .a11y_hidden()
                } else {
                    text(self.label.as_str())
                        .text_role(TextRole::Small)
                        .color(label_color)
                        .a11y_hidden()
                };
                let mut r = row()
                    .items_center()
                    .gap(t.space(Space::Xs).px())
                    .px(t.space(Space::Xxs).px())
                    .py(t.space(Space::Xxs).px())
                    .min_w(0.0)
                    .shrink()
                    .child(indicator)
                    .child(label_el);
                if touch {
                    r = r.min_h(touch_side);
                }
                r
            }
            CheckboxLayout::CompactRow => {
                let label_color = if self.disabled {
                    t.color("text-muted")
                } else if self.checked || self.primary_label {
                    t.color("text-primary")
                } else {
                    t.color("text-secondary")
                };
                let mut r = row()
                    .full_width()
                    .items_center()
                    .px(t.space(Space::Xs).px())
                    .py(t.space(Space::Xs).px())
                    .gap(t.space(Space::Sm).px())
                    .child(indicator)
                    .child(
                        text(self.label.as_str())
                            .text_role(TextRole::Small)
                            .color(label_color)
                            .truncate()
                            .remaining()
                            .shrink()
                            .min_w(0.0)
                            .content_direction()
                            .a11y_hidden(),
                    );
                if touch {
                    r = r.min_h(touch_side);
                }
                r
            }
            CheckboxLayout::Standard => {
                let label_color = if self.disabled {
                    t.color("text-muted")
                } else if self.primary_label {
                    t.color("text-primary")
                } else {
                    t.color("text-secondary")
                };
                let mut label_el = text(self.label.as_str())
                    .text_role(TextRole::Small)
                    .color(label_color)
                    .a11y_hidden();
                if self.wrapping {
                    label_el = label_el.wrap().grow(1.0).shrink().min_w(0.0);
                }
                let mut r = row()
                    .gap(t.space(Space::Sm).px())
                    .py(t.space(Space::Xxs).px())
                    .child(indicator)
                    .child(label_el);
                r = if self.align_start {
                    r.items_start()
                } else {
                    r.center_y()
                };
                if self.wrapping {
                    r = r.full_width().min_w(0.0);
                }
                if touch {
                    r = r.min_h(touch_side);
                }
                r
            }
            CheckboxLayout::Custom => {
                let mut r = row()
                    .full_width()
                    .min_w(0.0)
                    .center_y()
                    .separate(Space::Sm)
                    .child(indicator);
                if let Some(content) = self.custom_content.take() {
                    r = r.child(k.disabled_dim(content, self.disabled));
                }
                if touch {
                    r = r.min_h(touch_side);
                }
                r
            }
        };

        if self.inset_ring {
            visual = k.focus_ring(visual, 1.0, -1.0);
        }
        if self.row_hover && self.interactive() {
            visual = visual.hover(t.color("surface-hover-overlay"));
        }
        visual = visual.motion(Spring::NONE);

        self.build_with_visual(visual)
    }

    /// Apply checkbox semantics and activation to a visual with its own indicator and focus ring.
    pub(crate) fn build_with_visual(self, visual: El) -> El {
        let mut cb = headless::Checkbox::new(self.checked, visual)
            .indeterminate(self.indeterminate)
            .label(self.label)
            .disabled(self.disabled);
        if let Some(desc) = self.description {
            cb = cb.description(desc);
        }
        finish_checkbox_activation(cb.build(), self.acts, self.disabled, self.locked)
    }
}

/// Shared checkbox activation, locked (`aria-disabled`), `Enter` support, and pointer cursor.
fn finish_checkbox_activation(el: El, acts: Acts, disabled: bool, locked: bool) -> El {
    if disabled {
        return el.cursor(Cursor::Default);
    }
    if locked {
        return el.aria_disabled(true).cursor(Cursor::Default);
    }
    acts.apply(el.press_on_return().cursor(Cursor::Pointer), true)
}

/// Wire an option card (e.g. interruption Form checkbox card) onto [`Checkbox::build_with_visual`]
/// with Space + Enter activation, focus retention on pointer press, and reduced-tab-order opt-in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wire_checkbox_card<S: 'static>(
    visual: El,
    key: String,
    label: &str,
    description: Option<String>,
    checked: bool,
    disabled: bool,
    invalid: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let focus_key = key.clone();
    let mut cb = Checkbox::new(label, checked)
        .disabled(disabled)
        .on_toggle_tx(move |s: &mut S, tx: &mut Tx| {
            tx.focus(focus_key.clone(), tx.focus_visible());
            toggle(s);
        });
    if let Some(desc) = description {
        cb = cb.description(desc);
    }
    cb.build_with_visual(visual.key(key))
        .tab_always(true)
        .invalid(invalid)
}
