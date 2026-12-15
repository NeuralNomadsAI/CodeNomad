//! Theme primitives for the DirectoryBrowserDialog (single-line address bar with integrated Go
//! button, compact aligned toolbar, and icon-bearing folder rows).
use super::popover::{
    PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, non_blocking_surface,
    overlay_chrome,
};
pub use crate::launcher::{ARROW_RIGHT, ARROW_UP, FOLDER};
use crate::{
    Length, Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    list_row::{ListRow, RowActivation, RowFocusRing, RowSelection},
    tokens,
};
use rune::{El, Icon, ScrollSpec, TextStyle, Tx, col, icon, row, text};

const BASE_CHROME_HEIGHT: f32 = 272.0;
const CREATE_PANEL_HEIGHT: f32 = 176.0;
const MIN_LIST_HEIGHT: f32 = 96.0;
const MAX_LIST_HEIGHT: f32 = 420.0;

pub fn popup_height(viewport: f32, top: f32, row_height: f32) -> f32 {
    let below = viewport - top - row_height;
    let room = if below >= BASE_CHROME_HEIGHT + MIN_LIST_HEIGHT {
        below
    } else {
        below.max(top)
    };
    (room - tokens(layout::dark()).space(Space::Md).px()).max(MIN_LIST_HEIGHT)
}

pub fn popup<S: 'static>(
    anchor: &str,
    key: &str,
    title: &str,
    body: El,
    width: f32,
    height: f32,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let surface = overlay_chrome(
        non_blocking_surface(anchor, dismiss)
            .key(key)
            .role("dialog")
            .label(title)
            .w(width)
            .min_h(0.0)
            .max_h(height)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
        dark,
        PopoverBorder::Base,
        false,
    );
    anchor_surface(
        surface,
        anchor,
        rune_kit::Placement::BottomStart,
        t.popover_panel_gap(),
        None,
        PopoverElevation::Panel,
        PopoverTransition::FadeOut,
    )
}

/// Scrollable folder listbox bounded to keep the dialog inside short viewports even when
/// the inline "New folder" panel is open.
pub fn list(
    title: &str,
    viewport_height: f32,
    create_open: bool,
    rows: impl IntoIterator<Item = El>,
) -> El {
    let t = tokens(layout::dark());
    let vh = if viewport_height > 0.0 {
        viewport_height
    } else {
        800.0
    };
    let overhead = if create_open {
        BASE_CHROME_HEIGHT + CREATE_PANEL_HEIGHT
    } else {
        BASE_CHROME_HEIGHT
    };
    let max_height = (vh - overhead).clamp(MIN_LIST_HEIGHT, MAX_LIST_HEIGHT);
    col()
        .role("listbox")
        .label(title)
        .full_width()
        .min_h(0.0)
        .max_h(max_height)
        .py(t.space(Space::Sm).px())
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .hover_scrollbar()
}

/// Single-line square `--surface-field` address bar with an integrated Go (`→`) icon button
/// inside `rune_kit::TextInput`'s native trailing slot.
pub fn address_row<S: 'static>(
    input: rune_kit::TextInput,
    input_key: &str,
    go_key: &str,
    go_label: &str,
    go_disabled: bool,
    on_go: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = layout::dark();
    let touch = layout::touch_controls();
    let t = tokens(dark_mode);
    let go_btn = IconButton::action(&ARROW_RIGHT, go_label)
        .profile(IconButtonProfile::Compact)
        .key(go_key)
        .help(go_label)
        .mirror_in_rtl(true)
        .disabled(go_disabled)
        .activate_on_space(true)
        .on_press_tx(on_go)
        .build();
    let mut input = input.width(None).trailing(go_btn);
    if touch {
        input = input
            .large()
            .height(t.length(Length::TouchTarget).px() + 2.0);
    }
    let field = input
        .build(&crate::field_kit(dark_mode))
        .key(input_key)
        .min_w(0.0)
        .literal_direction();
    rune::el()
        .key("directory-browser-address-row")
        .full_width()
        .min_w(0.0)
        .child(field)
}

/// Compact aligned toolbar for navigation & folder creation actions (`Parent`, `Home`, `New folder`).
pub fn toolbar(leading: Vec<El>, trailing: Option<El>) -> El {
    let mut left = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .flex_wrap()
        .separate(Space::Sm);
    for btn in leading {
        left = left.child(btn);
    }
    let mut bar = row()
        .key("directory-browser-toolbar")
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(left);
    if let Some(right) = trailing {
        bar = bar.child(right);
    }
    bar
}

/// Selectable folder or parent (`..`) option row inside `DirectoryBrowserDialog` with a leading icon.
#[allow(clippy::too_many_arguments)]
pub fn folder_row<S: 'static>(
    key: String,
    glyph: &'static Icon,
    label: &str,
    description: Option<&str>,
    literal: bool,
    selected: bool,
    disabled: bool,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = layout::dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let accessible = match description.filter(|d| !d.is_empty()) {
        Some(desc) => format!("{label} · {desc}"),
        None => label.to_owned(),
    };
    let label_style = TextStyle {
        weight: t.number("font-weight-medium").px(),
        ..t.text(TextRole::Label)
    };
    let mut name = text(label)
        .font(label_style)
        .color(t.color(if disabled {
            "text-muted"
        } else {
            "text-primary"
        }))
        .truncate()
        .a11y_hidden();
    if literal {
        name = name.literal_direction();
    }
    let mut details = col().grow(1.0).min_w(0.0).gap(2.0).child(name);
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        details = details.child(
            text(desc)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap()
                .a11y_hidden(),
        );
    }
    ListRow::option(accessible, selected)
        .key(key)
        .help(label.to_owned())
        .selection(RowSelection::Palette)
        .focus_ring(RowFocusRing::None)
        .activation(RowActivation::None)
        .focusable(false)
        .padding(t.space(Space::Md).px(), t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .disabled(disabled)
        .disabled_opacity(0.5)
        .child(
            icon(glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(details)
        .on_hover_change(on_hover)
        .on_press_tx(on_press)
        .build_for(dark_mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn directory_browser_popup_dismisses_outside_and_returns_focus() {
        #[derive(Default)]
        struct State {
            open: bool,
            outside_hits: usize,
        }

        let mut rt = Runtime::new(
            State {
                open: true,
                outside_hits: 0,
            },
            |s, cx| {
                layout::render(cx, |_| {
                    let mut overlays = Vec::new();
                    if s.open {
                        let body =
                            layout::button("Confirm", false, |_: &mut State| {}).key("dir-inner");
                        overlays.push(popup(
                            "dir-anchor",
                            "dir-dialog",
                            "Go to folder",
                            body,
                            240.0,
                            200.0,
                            |s: &mut State, _| s.open = false,
                        ));
                    }
                    let root = col()
                        .size(480.0, 360.0)
                        .child(
                            layout::button("Browse", false, |s: &mut State| s.open = !s.open)
                                .key("dir-anchor"),
                        )
                        .child(
                            layout::button("Outside", false, |s: &mut State| s.outside_hits += 1)
                                .key("dir-outside")
                                .absolute(340.0, 280.0),
                        );
                    layout::with_overlays(root, overlays)
                })
            },
            (480.0, 360.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(0.02);

        let dialog = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("dir-dialog"))
            .expect("directory browser dialog");
        assert_eq!(dialog.role, "dialog");
        assert_eq!(dialog.label.as_deref(), Some("Go to folder"));

        // Unmounting while focused inside returns focus to the anchor button.
        rt.update(|_, tx| tx.focus("dir-inner", true));
        rt.frame(0.02);
        rt.update(|s, _| s.open = false);
        rt.frame(0.02);
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("dir-anchor"));

        // Re-open via anchor click, then clicking outside dismisses and passes through.
        let (ax, ay) = rt.find("dir-anchor").expect("anchor");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.02);
        assert!(rt.state.open);
        let (ox, oy) = rt.find("dir-outside").expect("outside");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.02);
        assert!(!rt.state.open);
        assert_eq!(rt.state.outside_hits, 1);
    }
}
