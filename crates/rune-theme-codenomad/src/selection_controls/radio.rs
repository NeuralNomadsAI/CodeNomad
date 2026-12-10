use super::radio_indicator;
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Cursor, El, Orientation, Tx, col, row, text};
use rune_kit::{Acts, headless};

/// Wire an option card (e.g. interruption Form radio card) onto `headless::RadioItem` with
/// Space + Enter activation and focus retention on pointer press.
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
    let mut item = headless::RadioItem::new(key.clone(), label)
        .checked(selected)
        .disabled(disabled)
        .visual(visual.key(key));
    if let Some(desc) = description {
        item = item.description(desc);
    }
    if !disabled {
        item = item.on_select_tx(move |s: &mut S, tx: &mut Tx| {
            tx.focus(focus_key.clone(), tx.focus_visible());
            press(s);
        });
    }
    item.build()
        .tab_always(true)
        .position_in_set(position.0, position.1)
        .cursor(if disabled {
            Cursor::Default
        } else {
            Cursor::Pointer
        })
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

    fn into_headless(self, group_disabled: bool) -> headless::RadioItem {
        let dark = layout::dark();
        let t = tokens(dark);
        let k = kit(dark);
        let touch = layout::touch_controls();
        let touch_side = t.length(Length::TouchTarget).px();
        let disabled = self.disabled || group_disabled;
        let inactive = disabled || self.aria_disabled_focusable;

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
        let aria_disabled = self.aria_disabled_focusable && !self.disabled;
        let mut out = self.into_headless(false).build();
        if let Some((index, total)) = pos {
            out = out.position_in_set(index, total);
        }
        if aria_disabled {
            out = out.aria_disabled(true);
        }
        out
    }
}

/// Unified kit-backed radio group (`role="radiogroup"`, roving arrow + Home/End + Space/Enter).
pub struct RadioGroup {
    inner: headless::RadioGroup,
    horizontal: bool,
    disabled: bool,
    items: Vec<Radio>,
    custom_container: Option<El>,
}

impl RadioGroup {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            inner: headless::RadioGroup::new(key).label(label),
            horizontal: false,
            disabled: false,
            items: Vec::new(),
            custom_container: None,
        }
    }

    pub fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self.inner = self.inner.orientation(Orientation::Horizontal);
        self
    }

    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.inner = self.inner.description(desc);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn container(mut self, container: El) -> Self {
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
        let container = self.custom_container.unwrap_or_else(|| {
            if self.horizontal {
                row().flex_wrap().center_y().gap(t.space(Space::Sm).px())
            } else {
                col().gap(t.space(Space::Xs).px())
            }
        });
        self.inner
            .disabled(disabled)
            .items(self.items.into_iter().map(|i| i.into_headless(disabled)))
            .container(container)
            .build()
    }
}
