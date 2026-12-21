//! Shared UI primitives reused across theme modules and application screens.
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{
    El, Icon, Key, KeyEvent, Mods, ScrollSpec, Spring, TextStyle, Tx, col, icon, row, text,
};
use std::{cell::Cell, rc::Rc};

pub(crate) type TxAction<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

/// Keyboard handler activating a button on unmodified Enter or Space without auto-repeat.
pub(crate) fn enter_or_space_action<S: 'static>(
    action: Rc<impl Fn(&mut S, &mut Tx) + 'static + ?Sized>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        let activate = event.key == Key::Enter || matches!(&event.key, Key::Text(ch) if ch == " ");
        if activate {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
        false
    }
}

/// Keyboard handler activating on Enter/Space and optionally dismissing on Escape.
pub(crate) fn enter_space_or_escape_action<S: 'static>(
    action: TxAction<S>,
    close: Option<TxAction<S>>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        if event.key == Key::Escape
            && let Some(on_close) = &close
        {
            if !tx.key_repeat() {
                on_close(s, tx);
            }
            return true;
        }
        let activate = event.key == Key::Enter || matches!(&event.key, Key::Text(ch) if ch == " ");
        if activate {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
        false
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ScrollCornerLayout {
    Centered { width: f32 },
    SplitTowardCenter { width: f32 },
}

/// Shared two-button scroll corner (`first` / `latest`) used by the composer and timeline rail.
#[allow(clippy::too_many_arguments)]
pub(crate) fn scroll_corner<S: 'static>(
    corner_layout: ScrollCornerLayout,
    first_label: &'static str,
    first_reached: bool,
    first_disabled: bool,
    on_first: impl Fn(&mut S, &mut Tx) + 'static,
    latest_label: &'static str,
    latest_reached: bool,
    on_latest: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let h = crate::composer::bar_height();
    let disabled_opacity = t.metric("actionMenuDisabled", "opacity").px();
    let total_width = match corner_layout {
        ScrollCornerLayout::Centered { width }
        | ScrollCornerLayout::SplitTowardCenter { width } => width,
    };
    let half = total_width * 0.5;
    let corner_button = |key: &'static str,
                         label: &'static str,
                         glyph: &'static Icon,
                         reached: bool,
                         disabled: bool,
                         is_first: bool,
                         action: TxAction<S>| {
        let mut button = crate::icon_button::IconButton::action(glyph, label)
            .key(key)
            .dimensions(half, h)
            .custom_glyph(icon(glyph, 9.0).motion(Spring::NONE).a11y_hidden())
            .disabled(disabled)
            .disabled_opacity(if reached { 0.25 } else { disabled_opacity })
            .flush_plate()
            .on_press_rc(action)
            .build()
            .motion(Spring::NONE);
        button = match corner_layout {
            ScrollCornerLayout::Centered { .. } => {
                let (pad_left, pad_right) = if is_first { (0.0, 2.0) } else { (2.0, 0.0) };
                button.pl(pad_left).pr(pad_right)
            }
            ScrollCornerLayout::SplitTowardCenter { .. } => {
                if is_first {
                    button.justify_end().pr(2.0)
                } else {
                    button.justify_start().pl(2.0)
                }
            }
        };
        if reached && !disabled {
            button = button.opacity(0.25);
        }
        button
    };
    row()
        .key("composer-scroll-corner")
        .center_y()
        .w(total_width)
        .h(h + 1.0)
        .pt(1.0)
        .fill(t.color("surface-chrome"))
        .border_sides([1.0, 0.0, 0.0, 1.0], t.color("border-divider"))
        .child(corner_button(
            "composer-scroll-first",
            first_label,
            &crate::composer::icons::SCROLL_TO_FIRST,
            first_reached,
            first_disabled,
            true,
            Rc::new(on_first),
        ))
        .child(corner_button(
            "composer-scroll-latest",
            latest_label,
            &crate::composer::icons::SCROLL_TO_LATEST,
            latest_reached,
            false,
            false,
            Rc::new(on_latest),
        ))
}

pub(crate) fn secondary_label_style() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-regular").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

pub(crate) fn secondary_title_style() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-semibold").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

pub(crate) fn horizontal_divider_with(color_token: &str) -> El {
    let dark = layout::dark();
    let k = crate::kit(dark);
    let mut rule = rune_kit::Divider::horizontal().build(&k);
    if color_token != "border-base" {
        rule = rule.fill(tokens(dark).color(color_token));
    }
    rule
}

pub(crate) fn horizontal_divider() -> El {
    horizontal_divider_with("border-divider")
}

pub(crate) fn vertical_divider_with(color_token: &str) -> El {
    let dark = layout::dark();
    let k = crate::kit(dark);
    let mut rule = rune_kit::Divider::vertical().build(&k);
    if color_token != "border-base" {
        rule = rule.fill(tokens(dark).color(color_token));
    }
    rule
}

pub(crate) fn vertical_divider() -> El {
    vertical_divider_with("border-divider")
}

/// Multiple bindings are space-separated for assistive technology. A literal `/` key stays intact.
pub(crate) fn shortcut_keys(hint: &str) -> String {
    hint.replace(" / ", " ")
}

fn keybind_spec(hint: &str) -> rune_kit::Keybind {
    rune_kit::Keybind::new(&[hint])
        .keep_case()
        .variant(rune_kit::KeybindVariant::Ghost)
}

/// Ghost keybind hint backed by `rune_kit::Keybind` (keeps authored case and enforces LTR).
pub(crate) fn keybind_hint(hint: &str) -> El {
    let k = crate::kit(layout::dark());
    keybind_spec(hint).build(&k)
}

/// Ghost keybind hint built only when its pre-layout width fits within `max_width`.
pub(crate) fn keybind_hint_within(hint: &str, max_width: f32) -> Option<El> {
    if max_width <= 0.0 || max_width.is_nan() {
        return None;
    }
    let k = crate::kit(layout::dark());
    let keybind = keybind_spec(hint);
    (keybind.measure_width(&k) <= max_width).then(|| keybind.build(&k))
}

/// Wrapping small caption text (`TextRole::Small`, inherited ink).
pub fn caption(value: impl Into<String>) -> El {
    text(value.into()).wrap().text_role(TextRole::Small)
}

/// Small muted counter label (`TextRole::Small`, `text-muted`).
pub fn muted_count(label: impl Into<String>) -> El {
    let t = tokens(layout::dark());
    text(label.into())
        .text_role(TextRole::Small)
        .color(t.color("text-muted"))
        .opacity(t.metric("gitCount", "opacity").px())
}

/// Single-line truncated text using `role`.
pub fn clipped(value: impl Into<String>, role: TextRole) -> El {
    text(value.into()).text_role(role).truncate()
}

/// Truncated LTR path label that fills remaining horizontal width with a full-path help tooltip.
pub fn clipped_path(path: impl Into<String>) -> El {
    let path = path.into();
    let help = path.clone();
    text(path)
        .truncate()
        .literal_direction()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .help(help)
}

/// Inner content width of a panel padded horizontally by `Space::Md` on both sides.
pub fn panel_inner_width(panel: f32) -> f32 {
    panel - 2.0 * tokens(layout::dark()).space(Space::Md).px()
}

/// Full-width padded panel band separated by a 1px bottom border (`Space::Md` padding, `Space::Sm` gap).
pub fn panel_band() -> El {
    let t = tokens(layout::dark());
    let pad = t.space(Space::Md).px();
    col()
        .full_width()
        .px(pad)
        .py(pad)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
}

/// Full-width remaining vertical scroll container.
pub fn scroll() -> El {
    col().full_width().remaining().scroll(ScrollSpec {
        stick_bottom: false,
    })
}

/// Scroll-offset bookmark preserved across view remounts.
#[derive(Clone, Default)]
pub struct ScrollBookmark(pub(crate) Rc<Cell<(f32, bool)>>);

impl ScrollBookmark {
    pub fn retain_for_remount(&self) {
        self.0.set((self.0.get().0, true));
    }

    pub fn set_for_remount(&self, offset: f32) {
        if offset.is_finite() {
            self.0.set((offset.max(0.0), true));
        }
    }

    pub fn scroll_y(&self) -> f32 {
        self.0.get().0
    }

    pub fn observe(&self, offset: f32) {
        if !self.0.get().1 && offset.is_finite() {
            self.0.set((offset, false));
        }
    }

    pub fn restore(&self, key: &'static str, tx: &mut rune::Tx) -> bool {
        let (offset, queued) = self.0.get();
        if queued {
            self.0.set((offset, false));
            tx.scroll_to_instant(key, 0.0, offset);
            return true;
        }
        false
    }

    pub fn apply<S: 'static>(&self, viewport: El, key: &'static str) -> El {
        let save = self.clone();
        let restore = self.clone();
        viewport
            .key(key)
            .on_scroll_offset(move |position| save.observe(position.offset[1]))
            .on_layout_tx(move |_: &mut S, _, tx| {
                let _ = restore.restore(key, tx);
            })
    }
}

pub fn saved_scroll<S: 'static>(key: &'static str, bookmark: &ScrollBookmark) -> El {
    bookmark.apply::<S>(scroll(), key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn tree_has_key(node: &rune::rune_json::Value, key: &str) -> bool {
        if node.get("key").and_then(rune::rune_json::Value::as_str) == Some(key) {
            return true;
        }
        node.get("children")
            .and_then(rune::rune_json::Value::as_array)
            .is_some_and(|children| children.iter().any(|child| tree_has_key(child, key)))
    }

    #[test]
    fn text_and_band_primitives_preserve_content_and_roles() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    panel_band()
                        .key("band")
                        .role("group")
                        .label("Filters")
                        .child(caption("Caption copy").role("status").key("cap"))
                        .child(muted_count("2 / 5").key("cnt"))
                        .child(clipped("Session title", TextRole::Label).key("clip"))
                        .child(clipped_path("packages/rune-app/src/lib.rs").key("path"))
                })
            },
            (320.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let band = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("band"))
            .expect("panel_band present");
        assert_eq!(band.role, "group");
        assert_eq!(band.label.as_deref(), Some("Filters"));

        let cap = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("cap"))
            .expect("caption present");
        assert_eq!(cap.role, "status");
        assert_eq!(cap.text.as_deref(), Some("Caption copy"));

        let cnt = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("cnt"))
            .expect("muted_count present");
        assert_eq!(cnt.text.as_deref(), Some("2 / 5"));

        let clip = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("clip"))
            .expect("clipped present");
        assert_eq!(clip.text.as_deref(), Some("Session title"));

        let path = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("path"))
            .expect("clipped_path present");
        assert_eq!(path.text.as_deref(), Some("packages/rune-app/src/lib.rs"));
    }

    #[test]
    fn dividers_adopt_kit_separator_role_and_hide_decorative_keyed_rules() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .w(200.0)
                        .h(100.0)
                        .child(horizontal_divider())
                        .child(
                            horizontal_divider_with("border-base")
                                .key("hidden-h-div")
                                .a11y_hidden(),
                        )
                        .child(vertical_divider().key("hidden-v-div").h(24.0).a11y_hidden())
                })
            },
            (240.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let hidden_h = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("hidden-h-div"))
            .expect("horizontal divider present");
        assert_eq!(hidden_h.role, "separator");

        let hidden_v = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("hidden-v-div"))
            .expect("vertical divider present");
        assert_eq!(hidden_v.role, "separator");

        let separator_count = elements.iter().filter(|el| el.role == "separator").count();
        assert_eq!(
            separator_count, 3,
            "all three dividers should carry rune_kit::Divider's separator role"
        );

        let a11y = rt.accessibility_json();
        assert!(
            !tree_has_key(&a11y, "hidden-h-div"),
            "decorative keyed horizontal divider must stay hidden from AT"
        );
        assert!(
            !tree_has_key(&a11y, "hidden-v-div"),
            "decorative keyed vertical divider must stay hidden from AT"
        );
    }

    #[test]
    fn keybind_hint_preserves_authored_case_and_group_label() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .w(200.0)
                        .child(keybind_hint("g").key("kb-lower"))
                        .child(keybind_hint("Ctrl+Shift+P").key("kb-chord"))
                })
            },
            (240.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let lower = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("kb-lower"))
            .expect("lower keybind present");
        assert_eq!(lower.role, "group");
        assert_eq!(lower.label.as_deref(), Some("g"));
        assert!(
            elements.iter().any(|el| el.text.as_deref() == Some("g")),
            "keep_case must preserve single lowercase keycap"
        );

        let chord = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("kb-chord"))
            .expect("chord keybind present");
        assert_eq!(chord.role, "group");
        assert_eq!(chord.label.as_deref(), Some("Ctrl+Shift+P"));
        assert!(
            elements
                .iter()
                .any(|el| el.text.as_deref() == Some("Ctrl+Shift+P")),
            "chord label must render verbatim"
        );
    }
}
