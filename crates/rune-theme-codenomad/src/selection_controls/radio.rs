use super::radio_indicator;
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Cursor, El, Orientation, Tx, col, row, text};
use rune_kit::{Acts, headless};

/// Wire an option card (e.g. interruption Form radio card) onto [`Radio::custom`] with
/// Space + Enter activation, focus retention on pointer press, and reduced-tab-order opt-in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wire_radio_card<S: 'static>(
    visual: El,
    key: String,
    label: &str,
    description: Option<String>,
    selected: bool,
    disabled: bool,
    position: (usize, usize),
    press: impl Fn(&mut S) + 'static,
) -> El {
    let focus_key = key.clone();
    let mut item = Radio::custom(key.clone(), label, selected, visual)
        .key(key)
        .disabled(disabled)
        .position(position.0, position.1)
        .on_select_tx(move |s: &mut S, tx: &mut Tx| {
            tx.focus(focus_key.clone(), tx.focus_visible());
            press(s);
        });
    if let Some(desc) = description {
        item = item.description(desc);
    }
    item.build().tab_always(true)
}

enum RadioVisual {
    Standard,
    CustomContent(El),
    CustomVisual(El),
}

/// Unified kit-backed radio option (`role="radio"`, Space + Enter activation, round indicator).
pub struct Radio {
    id: String,
    key: Option<String>,
    label: String,
    description: Option<String>,
    checked: bool,
    disabled: bool,
    aria_disabled_focusable: bool,
    position: Option<(usize, usize)>,
    inset_ring: bool,
    row_hover: bool,
    visual: RadioVisual,
    acts: Acts,
}

impl Radio {
    /// Standard labeled radio with the shared circular `16×16` indicator.
    pub fn new(id: impl Into<String>, label: impl Into<String>, checked: bool) -> Self {
        Self {
            id: id.into(),
            key: None,
            label: label.into(),
            description: None,
            checked,
            disabled: false,
            aria_disabled_focusable: false,
            position: None,
            inset_ring: false,
            row_hover: false,
            visual: RadioVisual::Standard,
            acts: Acts::default(),
        }
    }

    /// Circular radio indicator paired with custom multi-line content (data profiles, binaries).
    pub(crate) fn custom_content(
        id: impl Into<String>,
        label: impl Into<String>,
        checked: bool,
        content: El,
    ) -> Self {
        let mut r = Self::new(id, label, checked);
        r.visual = RadioVisual::CustomContent(content);
        r.inset_ring = true;
        r.row_hover = true;
        r
    }

    /// Custom visual element (segmented strips, preset tiles) wired through `headless::RadioItem`.
    pub(crate) fn custom(
        id: impl Into<String>,
        label: impl Into<String>,
        checked: bool,
        visual: El,
    ) -> Self {
        let mut r = Self::new(id, label, checked);
        r.visual = RadioVisual::CustomVisual(visual);
        r
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Keep focusable with `aria-disabled="true"` (for in-flight server mode writes).
    pub(crate) fn aria_disabled_focusable(mut self, disabled: bool) -> Self {
        self.aria_disabled_focusable = disabled;
        self
    }

    pub(crate) fn position(mut self, index: usize, total: usize) -> Self {
        self.position = Some((index, total));
        self
    }

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_select_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    fn into_headless(self, group_disabled: bool, group_aria_disabled: bool) -> headless::RadioItem {
        let dark = layout::dark();
        let t = tokens(dark);
        let k = kit(dark);
        let touch = layout::touch_controls();
        let touch_side = t.length(Length::TouchTarget).px();
        let disabled = self.disabled || group_disabled;
        let aria_disabled = !disabled && (self.aria_disabled_focusable || group_aria_disabled);
        let inactive = disabled || aria_disabled;

        let visual = match self.visual {
            RadioVisual::Standard => {
                let indicator = k.focus_ring(radio_indicator(self.checked, inactive), 2.0, 2.0);
                let label_color = if inactive {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                };
                let mut r = row()
                    .center_y()
                    .gap(t.space(Space::Xs).px())
                    .px(t.space(Space::Xs).px())
                    .py(t.space(Space::Xxs).px())
                    .child(indicator)
                    .child(
                        text(self.label.as_str())
                            .text_role(TextRole::Small)
                            .color(label_color)
                            .nowrap()
                            .a11y_hidden(),
                    )
                    .cursor(if inactive {
                        Cursor::Default
                    } else {
                        Cursor::Pointer
                    });
                if !inactive {
                    r = r.hover(t.color("surface-hover-overlay"));
                }
                if touch {
                    r = r.min_h(touch_side);
                }
                r
            }
            RadioVisual::CustomContent(content) => {
                let indicator = radio_indicator(self.checked, inactive);
                let mut r = row()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .center_y()
                    .separate(Space::Sm)
                    .px(t.space(Space::Xs).px())
                    .py(t.space(Space::Xs).px())
                    .child(indicator)
                    .child(content)
                    .cursor(if inactive {
                        Cursor::Default
                    } else {
                        Cursor::Pointer
                    });
                if self.row_hover && !inactive {
                    r = r.hover(t.color("surface-hover-overlay"));
                }
                if self.inset_ring {
                    r = k.focus_ring(r, 1.0, -1.0);
                }
                if touch {
                    r = r.min_h(touch_side);
                }
                r
            }
            RadioVisual::CustomVisual(v) => v.cursor(if inactive {
                Cursor::Default
            } else {
                Cursor::Pointer
            }),
        };

        let visual = match self.key {
            Some(key) => visual.key(key),
            None => visual,
        };
        let mut item = headless::RadioItem::new(self.id, self.label)
            .checked(self.checked)
            .disabled(disabled)
            .aria_disabled(aria_disabled)
            .visual(visual);
        if let Some(desc) = self.description {
            item = item.description(desc);
        }
        if !inactive {
            item = item.with_acts(self.acts);
        }
        item
    }

    pub fn build(self) -> El {
        let pos = self.position;
        let mut out = self.into_headless(false, false).build();
        if let Some((index, total)) = pos {
            out = out.position_in_set(index, total);
        }
        out
    }
}

/// Unified kit-backed radio group (`role="radiogroup"`, roving arrow + Home/End + Space/Enter,
/// or explicit-commit list/grid mode via [`Self::roving`]`(false)`).
pub struct RadioGroup {
    inner: headless::RadioGroup,
    key: String,
    label: String,
    description: Option<String>,
    horizontal: bool,
    roving: bool,
    disabled: bool,
    aria_disabled: bool,
    required: Option<bool>,
    invalid: Option<bool>,
    items: Vec<Radio>,
    raw_children: Vec<El>,
    custom_container: Option<El>,
}

impl RadioGroup {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        let key = key.into();
        let label = label.into();
        Self {
            inner: headless::RadioGroup::new(key.clone()).label(label.clone()),
            key,
            label,
            description: None,
            horizontal: false,
            roving: true,
            disabled: false,
            aria_disabled: false,
            required: None,
            invalid: None,
            items: Vec::new(),
            raw_children: Vec::new(),
            custom_container: None,
        }
    }

    pub fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self.inner = self.inner.orientation(Orientation::Horizontal);
        self
    }

    /// Toggle roving focus (`focus_group()`). Set `false` for explicit-commit radio grids or
    /// radio lists whose rows contain sibling action buttons (e.g. Delete/Remove).
    /// When `false`, attach per-item `on_select` handlers rather than group-level `on_select`.
    pub fn roving(mut self, enabled: bool) -> Self {
        self.roving = enabled;
        self
    }

    /// Disables selection-follows-focus so arrow navigation moves focus without activating items.
    pub fn no_focus_follows(mut self) -> Self {
        self.inner = self.inner.no_focus_follows();
        self
    }

    pub fn description(mut self, desc: impl Into<String>) -> Self {
        let desc = desc.into();
        self.inner = self.inner.description(desc.clone());
        self.description = Some(desc);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Marks the group and its non-disabled items `aria-disabled` while keeping items focusable.
    pub fn aria_disabled(mut self, disabled: bool) -> Self {
        self.aria_disabled = disabled;
        self
    }

    pub fn required(mut self, required: bool) -> Self {
        self.required = Some(required);
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = Some(invalid);
        self
    }

    pub fn container(mut self, container: El) -> Self {
        self.custom_container = Some(container);
        self
    }

    pub fn item(mut self, item: Radio) -> Self {
        self.items.push(item);
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = Radio>) -> Self {
        self.items.extend(items);
        self
    }

    /// Append pre-built child rows or option cards inside the group container.
    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.raw_children.extend(children);
        self
    }

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S, usize, &str) + 'static) -> Self {
        self.inner = self.inner.on_select(f);
        self
    }

    pub fn on_select_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &str, &mut Tx) + 'static,
    ) -> Self {
        self.inner = self.inner.on_select_tx(f);
        self
    }

    pub fn build(self) -> El {
        let t = tokens(layout::dark());
        let disabled = self.disabled;
        let mut container = self.custom_container.unwrap_or_else(|| {
            if self.horizontal {
                row().flex_wrap().center_y().gap(t.space(Space::Sm).px())
            } else {
                col().gap(t.space(Space::Xs).px())
            }
        });
        if !self.raw_children.is_empty() {
            container = container.children(self.raw_children);
        }
        let mut out = if self.roving {
            let group_aria_disabled = self.aria_disabled;
            self.inner
                .disabled(disabled)
                .aria_disabled(group_aria_disabled)
                .items(
                    self.items
                        .into_iter()
                        .map(|i| i.into_headless(disabled, group_aria_disabled)),
                )
                .container(container)
                .build()
        } else {
            let mut root = container;
            if root.key_ref().is_none() && !self.key.is_empty() {
                root = root.key(self.key);
            }
            root = root.role("radiogroup");
            if disabled {
                root = root.disabled(true);
            } else if self.aria_disabled {
                root = root.aria_disabled(true);
            }
            if self.horizontal {
                root = root.orientation(Orientation::Horizontal);
            }
            if !self.label.trim().is_empty() {
                root = root.label(self.label);
            }
            if let Some(desc) = self.description {
                root = root.description(desc);
            }
            let count = self.items.len();
            if count > 0 {
                root = root.children(self.items.into_iter().enumerate().map(|(index, item)| {
                    let mut item = if disabled {
                        item.disabled(true)
                    } else if self.aria_disabled {
                        item.aria_disabled_focusable(true)
                    } else {
                        item
                    };
                    if item.position.is_none() {
                        item = item.position(index + 1, count);
                    }
                    item.build()
                }));
            }
            root
        };
        if let Some(required) = self.required {
            out = out.required(required);
        }
        if let Some(invalid) = self.invalid {
            out = out.invalid(invalid);
        }
        out
    }
}
