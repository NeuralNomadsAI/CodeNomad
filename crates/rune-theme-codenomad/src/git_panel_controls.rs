pub use crate::window_control::CLOSE;
use crate::{
    Space, field_kit, kit,
    layout::{self, Layout, dark},
    tokens,
};
pub use rune::Icon as Glyph;
use rune::{Color, El, Phase, ScrollSpec, TextStyle, Tx, col, edit::TextEdit, el, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, SegmentedControl, Select,
    SelectAppearance,
};
use std::rc::Rc;

pub enum ButtonLook {
    Neutral,
    Flat,
    FlatWithHelp(String),
    Submit,
    WithIcon(&'static Glyph),
}

pub fn button<S: 'static>(
    label: impl Into<String>,
    look: ButtonLook,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut button = Button::new(label).disabled(disabled).on_press_tx(press);
    button = match look {
        ButtonLook::Neutral => button,
        ButtonLook::Flat => button.variant(ButtonVariant::Ghost),
        ButtonLook::FlatWithHelp(help) => button.variant(ButtonVariant::Ghost).help(help),
        ButtonLook::Submit => button.variant(ButtonVariant::Submit),
        ButtonLook::WithIcon(glyph) => button.variant(ButtonVariant::Ghost).icon(glyph),
    };
    button.build(&kit(dark()))
}

fn apply_active_toggle(k: &mut rune_kit::Kit, dark: bool) {
    let t = crate::tokens(dark);
    let (active_bg, active_hover) = t.icon_toggle_active_fills();
    k.c.bg_button_neutral = active_bg;
    k.c.hover = active_hover;
    k.c.pressed = active_hover;
    k.c.text_base = t.color("text-primary");
    k.c.icon_base = t.color("text-primary");
    k.c.icon_muted = t.color("text-primary");
}

pub fn icon_button<S: 'static>(
    glyph: &'static Glyph,
    name: impl Into<String>,
    disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let name = name.into();
    let dark = dark();
    let button = IconButton::new(glyph)
        .control_size(ControlSize::Small)
        .label(name.clone())
        .help(name)
        .disabled(disabled)
        .on_press_tx(press);
    let built = if active == Some(true) && !disabled {
        let mut k = kit(dark).clone();
        k.elevation.button_neutral = Vec::new();
        apply_active_toggle(&mut k, dark);
        button.variant(IconButtonVariant::Neutral).build(&k)
    } else {
        button
            .variant(IconButtonVariant::GhostMuted)
            .build(&kit(dark))
    };
    match active {
        Some(active) => built.checked(active),
        None => built,
    }
}

pub(crate) fn icon_button_mirrored<S: 'static>(
    glyph: &'static Glyph,
    name: impl Into<String>,
    disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let name = name.into();
    let dark = dark();
    let t = crate::tokens(dark);
    let k = kit(dark);
    let m = k
        .metrics
        .icon_button
        .as_ref()
        .expect("theme kit icon_button metrics")
        .small;
    let active_on = active == Some(true) && !disabled;
    let (fill, hover, ink) = if active_on {
        let (active_bg, active_hover) = t.icon_toggle_active_fills();
        (active_bg, active_hover, t.color("text-primary"))
    } else {
        (Color::TRANSPARENT, k.c.hover, k.c.icon_muted)
    };
    let mut btn = row()
        .role("button")
        .size(m.size, m.size)
        .center()
        .radius(m.radius)
        .label(name.clone())
        .help(name)
        .disabled(disabled)
        .focusable(!disabled)
        .fill(fill)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .child(
            rune::icon(glyph, m.icon)
                .key("icon")
                .color(ink)
                .mirror_in_rtl()
                .a11y_hidden(),
        );
    if let Some(checked) = active {
        btn = btn.checked(checked);
    }
    if disabled {
        btn.opacity(0.45)
    } else {
        btn.hover(hover).on_press_tx(press)
    }
}

pub fn toolbar_icon_button<S: 'static>(
    glyph: &'static Glyph,
    name: impl Into<String>,
    disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let name = name.into();
    let dark = dark();
    let mut k = kit(dark).clone();
    if active == Some(true) && !disabled {
        apply_active_toggle(&mut k, dark);
    } else {
        let t = crate::tokens(dark);
        k.c.bg_button_neutral = t.color("surface-canvas");
        k.c.hover = t.color("surface-hover");
        k.c.pressed = t.color("surface-hover");
        k.c.text_base = t.color("icon-button-color");
    }
    let button = IconButton::new(glyph)
        .variant(IconButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .label(name.clone())
        .help(name)
        .disabled(disabled)
        .on_press_tx(press)
        .build(&k);
    match active {
        Some(active) => button.checked(active),
        None => button,
    }
}

fn build_bordered_text_button<S: 'static>(
    label: impl Into<String>,
    disabled: bool,
    font: rune::TextStyle,
    fill: rune::Color,
    height: f32,
    padding_x: f32,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = crate::tokens(dark);
    let mut k = kit(dark).clone();
    k.ty.ui_medium = font;
    k.c.bg_button_neutral = fill;
    k.c.text_base = t.color("text-secondary");
    k.c.hover = t.color("surface-hover");
    k.c.pressed = t.color("surface-hover");
    if let Some(buttons) = &mut k.metrics.button {
        buttons.small.height = height;
        buttons.small.padding_x = padding_x;
    }
    let action = std::rc::Rc::new(press);
    let on_press = action.clone();
    let button = Button::new(label)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .disabled(disabled)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&k);
    if disabled {
        button
    } else {
        button.on_key(layout::enter_action(action))
    }
}

/// Compact bordered toolbar button matching Solid `.file-viewer-toolbar-button`
/// (11 px regular, muted `--text-secondary`, `--surface-canvas`, 1 px `--border-base`).
pub fn toolbar_button<S: 'static>(
    label: impl Into<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = crate::tokens(dark());
    let size = t.number("font-size-xs").px();
    let font = rune::TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    build_bordered_text_button(
        label,
        disabled,
        font,
        t.color("surface-canvas"),
        t.length(crate::Length::IconButton).px(),
        t.space(Space::Sm).px(),
        press,
    )
}

/// Compact bordered tertiary button matching Solid `.button-tertiary` in status bars
/// (12 px regular, muted `--text-secondary`, transparent fill, 1 px `--border-base`).
pub fn tertiary_button<S: 'static>(
    label: impl Into<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = crate::tokens(dark());
    let height = t.length(crate::Length::ControlSmall).px() - t.space(Space::Xs).px();
    build_bordered_text_button(
        label,
        disabled,
        t.text(crate::TextRole::Label),
        rune::Color::TRANSPARENT,
        height,
        t.space(Space::Sm).px(),
        press,
    )
}

pub fn overflow_trigger(label: &str) -> El {
    IconButton::new(&super::MORE_HORIZONTAL)
        .label(label)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .build(&kit(dark()))
}

pub fn compact_file_actions(width: f32, label: &str) -> bool {
    let t = crate::tokens(dark());
    let button = t.metric("fileRowAction", "minWidth").px();
    let font = t.text(crate::TextRole::Label).size;
    // Until Rune exposes intrinsic text width, use the UI face's average advance.
    width < 3.0 * button + label.chars().count() as f32 * font * 0.55
}

pub fn modes<S: 'static>(
    labels: &[&str],
    title: &str,
    selected: Option<usize>,
    select: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    SegmentedControl::new(labels, selected)
        .label(title)
        .width(None)
        .on_pick(select)
        .build(&kit(dark()))
}

pub fn fit_modes<S: 'static>(
    labels: &[&str],
    title: &str,
    selected: Option<usize>,
    panel_width: f32,
    select: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    let dark = dark();
    let t = crate::tokens(dark);
    let kit = kit(dark);
    // The Kit's fit mode makes equal columns; Solid sizes each segment to its own label.
    let metric = |name| t.metric("gitModeButton", name).px();
    let border = t.metric("gitModes", "borderTopWidth").px();
    let divider = t.metric("gitModeDivider", "borderInlineStartWidth").px();
    let edge = t.color("border-base");
    let font =
        rune::TextStyle::new(metric("fontSize"), metric("fontWeight")).lh(metric("lineHeight"));
    row()
        .role("radiogroup")
        .focus_group()
        .label(title)
        .max_w(super::selector_width(panel_width).max(0.0))
        .border(border, edge)
        .border_layout()
        .children(labels.iter().enumerate().map(|(i, &label)| {
            let pick = select.clone();
            let key_pick = select.clone();
            let active = selected == Some(i);
            let segment = row()
                .key(format!("segment{i}"))
                .role("radio")
                .label(label)
                .checked(active)
                .position_in_set(i + 1, labels.len())
                .focusable(true)
                .focus_selected(active)
                .shrink()
                .px(metric("paddingLeft"))
                .py(metric("paddingTop"))
                .border_sides([0.0, 0.0, 0.0, if i == 0 { 0.0 } else { divider }], edge)
                .border_layout()
                .child(
                    text(label)
                        .font(font)
                        .color(t.color(if active { "text-primary" } else { "text-muted" }))
                        .truncate()
                        .shrink()
                        .a11y_hidden(),
                )
                .on_press_tx(move |s, tx| pick(s, i, tx))
                .on_key(crate::primitives::enter_or_space_action(Rc::new(
                    move |s: &mut S, tx: &mut Tx| key_pick(s, i, tx),
                )));
            let segment = segment.focus_ring(border, -border, t.color("focus-ring-color"));
            if active {
                segment.fill(t.color("selection-neutral-strong-bg"))
            } else {
                kit.interactive(segment)
            }
        }))
}

pub fn section_button<S: 'static>(
    name: &str,
    count: usize,
    open: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = crate::tokens(dark());
    let title = |property| t.metric("gitSectionTitle", property).px();
    let chip = |property| t.metric("gitSectionCount", property).px();
    let title_font =
        rune::TextStyle::new(title("fontSize"), title("fontWeight")).lh(title("lineHeight"));
    let label = format!("{name} · {count}");
    let name = name.to_owned();
    let counter = text(count.to_string())
        .font(
            rune::TextStyle::new(chip("fontSize"), t.number("font-weight-regular").px())
                .lh(chip("lineHeight")),
        )
        .color(t.color("text-muted"))
        .fill(t.color("surface-inset"))
        .radius(t.number("chip-radius").px())
        .opacity(chip("opacity"))
        .px(chip("paddingLeft"))
        .py(chip("paddingTop"))
        .border(chip("borderTopWidth"), t.color("border-base"))
        .border_layout();
    Button::new(label)
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Regular)
        .expanded(open)
        .label_with(move |_, ink| {
            row()
                .full_width()
                .items_center()
                .gap(t.metric("gitSection", "columnGap").px())
                .child(
                    crate::disclosure::chevron(open, t.length(crate::Length::Icon).px()).color(ink),
                )
                .child(
                    text(name)
                        .key("git-section-title")
                        .font(title_font)
                        .color(ink)
                        .truncate()
                        .remaining(),
                )
                .child(counter)
        })
        .on_press_tx(press)
        .build(&kit(dark()))
        .full_width()
}

pub fn worktree_picker<S: 'static>(
    labels: &[String],
    current: Option<&str>,
    name: &str,
    directory: Option<&str>,
    width: f32,
    open: bool,
    disabled: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlay: &mut Vec<El>,
) -> El {
    let dark = dark();
    let t = crate::tokens(dark);
    let selector_w = super::selector_width(width);
    let mut trigger_kit = kit(dark).clone();
    trigger_kit.c.bg_base = t.color("surface-control");
    trigger_kit.c.text_base = t.color("text-muted");
    trigger_kit.c.icon_muted = t.color("text-muted");
    trigger_kit.ty.ui_compact = t.text(crate::TextRole::Small);

    let trigger = Select::new("git-worktree", labels)
        .current(current)
        .label(name)
        .appearance(SelectAppearance::Field)
        .width(selector_w)
        .open(open)
        .disabled(disabled)
        .step_closed(true)
        .on_toggle(toggle)
        .on_choose(choose.clone())
        .trigger(&trigger_kit)
        .has_popup(rune::HasPopup::Listbox)
        .controls("git-worktree-content");

    if open && !disabled {
        let mut menu_kit = kit(dark).clone();
        menu_kit.c.layer_01 = t.color("surface-overlay");
        menu_kit.c.text_base = t.color("text-primary");
        menu_kit.ty.ui_compact = t.text(crate::TextRole::Body);
        let _ = Select::new("git-worktree", labels)
            .current(current)
            .label(name)
            .appearance(SelectAppearance::Field)
            .width(selector_w)
            .menu_width(selector_w)
            .open(true)
            .on_close(close)
            .on_choose(choose)
            .build(&menu_kit, overlay);
    }

    // Select has no help builder; set the accessible description on its trigger explicitly.
    match directory {
        Some(directory) => trigger.help(directory).description(directory),
        None => trigger,
    }
}

pub fn session_worktree_picker<S: 'static>(
    labels: &[String],
    current: Option<&str>,
    name: &str,
    unavailable: &str,
    open: bool,
    disabled: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> El {
    if let Some(ctx) = crate::composer::worktree_bar_context() {
        return crate::composer::worktree_bar_trigger(
            &ctx,
            labels,
            current,
            unavailable,
            open,
            disabled,
            toggle,
            close,
            choose,
            overlays,
        );
    }
    let picker = Select::new("session-worktree", labels)
        .label(name)
        .placeholder(unavailable)
        .current(current)
        .appearance(SelectAppearance::Field)
        .width(160.0)
        .open(open)
        .disabled(disabled)
        .step_closed(true)
        .on_toggle(toggle)
        .on_close(close)
        .on_choose(choose);
    crate::settings::build_picker(picker, overlays).shrink()
}

/// Entry rendered in the rich session worktree menu (`session_worktree_bar`).
pub struct WorktreeMenuEntry<'a> {
    pub slug: &'a str,
    pub label: &'a str,
    pub directory: &'a str,
    pub display_path: &'a str,
    pub selected: bool,
    pub removable: bool,
    pub selectable: bool,
}

/// Properties for the rich session worktree menu (`~440px` wide with full path, Copy, Open, and Delete).
pub struct WorktreeMenuProps<'a> {
    pub entries: &'a [WorktreeMenuEntry<'a>],
    pub current_label: Option<&'a str>,
    pub unavailable: &'a str,
    pub create_label: &'a str,
    pub create_description: &'a str,
    pub create_disabled: bool,
    pub copy_label: &'a str,
    pub open_in_file_manager_label: &'a str,
    pub can_open_in_file_manager: bool,
    pub delete_label: &'a str,
    pub viewport_width: f32,
    pub open: bool,
    pub disabled: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn session_worktree_bar<S: 'static>(
    props: WorktreeMenuProps<'_>,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
    on_create: impl Fn(&mut S, &mut Tx) + 'static,
    on_copy: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
    on_open_in_file_manager: impl Fn(&mut S, String, String, &mut Tx) + Clone + 'static,
    on_delete: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> Option<El> {
    let ctx = crate::composer::worktree_bar_context()?;
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let k = kit(dark_mode);
    let h = t.number("control-height-sm").px();
    let display_value = props.current_label.unwrap_or(props.unavailable);
    let aria_label = if ctx.prefix.is_empty() {
        display_value.to_owned()
    } else {
        format!("{} {display_value}", ctx.prefix)
    };
    let toggle_action = Rc::new(move |s: &mut S, _: &mut Tx| toggle(s));
    let click = toggle_action.clone();
    let trigger = if ctx.compact_icon_only {
        let mut cell = el()
            .key(crate::composer::WORKTREE_TRIGGER)
            .role("combobox")
            .label(aria_label.clone())
            .help(aria_label)
            .expanded(props.open)
            .disabled(props.disabled)
            .focusable(!props.disabled)
            .w(h)
            .h(h)
            .center()
            .motion(rune::Spring::NONE)
            .child(
                crate::disclosure::selector_chevron(props.open, 12.0).color(t.color("text-muted")),
            );
        if props.disabled {
            cell = cell.opacity(0.5);
        } else {
            cell = cell
                .hover(t.color("surface-interactive-hover"))
                .on_press_tx(move |s, tx| click(s, tx))
                .on_key(layout::enter_action(toggle_action));
        }
        cell.focus_ring(1.0, -1.0, k.c.border_focus)
    } else {
        crate::composer::selector_trigger(
            crate::composer::Selector {
                key: crate::composer::WORKTREE_TRIGGER,
                role: "combobox",
                aria_label: aria_label.clone(),
                help: &aria_label,
                prefix: &ctx.prefix,
                value: display_value,
                show_prefix: ctx.show_prefix,
                open: props.open,
                disabled: props.disabled,
                weight: 1.1,
                compact: false,
            },
            move |s, tx| click(s, tx),
        )
    };

    if props.open && !props.disabled {
        let xs = t.number("font-size-xs").px();
        let style = TextStyle::new(xs, t.number("font-weight-regular").px())
            .lh((xs * t.number("line-height-tight").px()).ceil());
        let path_style = style.clone().mono();
        let on_create = Rc::new(on_create);
        let create_click = on_create.clone();
        let mut create_row = col()
            .key(crate::composer::WORKTREE_CREATE)
            .w_full()
            .min_w(0.0)
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xs).px())
            .gap(t.space(Space::Xxs).px())
            .role("option")
            .label(props.create_label)
            .help(props.create_description)
            .disabled(props.create_disabled)
            .focusable(!props.create_disabled)
            .focus_ring(1.0, -1.0, k.c.border_focus)
            .child(
                text(props.create_label)
                    .font(style.clone())
                    .color(t.color(if props.create_disabled {
                        "text-muted"
                    } else {
                        "text-primary"
                    }))
                    .truncate()
                    .a11y_hidden(),
            )
            .child(
                text(props.create_description)
                    .font(style.clone())
                    .color(t.color("text-muted"))
                    .truncate()
                    .a11y_hidden(),
            );
        if props.create_disabled {
            create_row = create_row.opacity(0.5);
        } else {
            create_row = create_row
                .hover(t.color("menu-item-hover-bg"))
                .on_press_tx(move |s, tx| create_click(s, tx))
                .on_key(layout::enter_action(on_create));
        }

        let mut list = col().w_full().min_w(0.0).max_h(280.0).scroll(ScrollSpec {
            stick_bottom: false,
        });

        let entry_count = props.entries.len();
        for (idx, entry) in props.entries.iter().enumerate() {
            let slug = entry.slug.to_owned();
            let choose_entry = choose.clone();
            let choose_action =
                Rc::new(move |s: &mut S, tx: &mut Tx| choose_entry(s, slug.clone(), tx));
            let choose_click = choose_action.clone();
            let path_text = if entry.display_path.is_empty() {
                entry.directory
            } else {
                entry.display_path
            };
            let mut label_col = col()
                .key(format!("session-worktree-option-{}", entry.slug))
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .justify_center()
                .gap(4.0)
                .role("option")
                .label(entry.label)
                .focus_selected(entry.selected)
                .disabled(!entry.selectable)
                .focusable(entry.selectable)
                .focus_ring(1.0, -1.0, k.c.border_focus)
                .child(
                    text(entry.label)
                        .font(style.clone())
                        .color(t.color(if entry.selectable || entry.selected {
                            "text-primary"
                        } else {
                            "text-muted"
                        }))
                        .truncate()
                        .a11y_hidden(),
                );
            if !path_text.is_empty() {
                label_col = label_col.child(
                    text(path_text)
                        .key(format!("session-worktree-path-{}", entry.slug))
                        .font(path_style.clone())
                        .color(t.color("text-muted"))
                        .literal_direction()
                        .truncate()
                        .a11y_hidden(),
                );
            }
            if !entry.directory.is_empty() {
                label_col = label_col.help(entry.directory);
            }
            if entry.selectable {
                label_col = label_col
                    .cursor(rune::Cursor::Pointer)
                    .on_press_tx(move |s, tx| choose_click(s, tx))
                    .on_key(layout::enter_action(choose_action));
            } else if !entry.selected {
                label_col = label_col.opacity(0.5);
            }

            let mut actions_col = col().items_end().justify_between().gap(4.0);
            if entry.removable {
                let del_slug = entry.slug.to_owned();
                let del_cb = on_delete.clone();
                let del_action =
                    Rc::new(move |s: &mut S, tx: &mut Tx| del_cb(s, del_slug.clone(), tx));
                let del_click = del_action.clone();
                actions_col = actions_col.child(
                    row()
                        .key(format!("session-worktree-delete-{}", entry.slug))
                        .role("button")
                        .label(props.delete_label)
                        .help(props.delete_label)
                        .focusable(true)
                        .size(20.0, 20.0)
                        .center()
                        .cursor(rune::Cursor::Pointer)
                        .fill(Color::TRANSPARENT)
                        .hover(t.color("status-error").alpha(0.12))
                        .focus_ring(1.0, -1.0, k.c.border_focus)
                        .on_press_tx(move |s, tx| del_click(s, tx))
                        .on_key(layout::enter_action(del_action))
                        .child(
                            rune::icon(&crate::shell::icons::TRASH, 12.0)
                                .color(t.color("text-secondary"))
                                .a11y_hidden(),
                        ),
                );
            } else if !entry.directory.is_empty() {
                actions_col = actions_col.child(el().size(20.0, 20.0).a11y_hidden());
            }

            if !entry.directory.is_empty() {
                let copy_dir = entry.directory.to_owned();
                let copy_cb = on_copy.clone();
                let copy_action =
                    Rc::new(move |s: &mut S, tx: &mut Tx| copy_cb(s, copy_dir.clone(), tx));
                let copy_click = copy_action.clone();
                let copy_btn = row()
                    .key(format!("session-worktree-copy-{}", entry.slug))
                    .role("button")
                    .label(props.copy_label)
                    .help(props.copy_label)
                    .focusable(true)
                    .size(20.0, 20.0)
                    .center()
                    .cursor(rune::Cursor::Pointer)
                    .fill(Color::TRANSPARENT)
                    .hover(t.color("surface-interactive-hover"))
                    .focus_ring(1.0, -1.0, k.c.border_focus)
                    .on_press_tx(move |s, tx| copy_click(s, tx))
                    .on_key(layout::enter_action(copy_action))
                    .child(
                        rune::icon(&crate::shell::icons::COPY, 12.0)
                            .color(t.color("text-secondary"))
                            .a11y_hidden(),
                    );
                let mut bottom_actions = row().items_center().gap(4.0).child(copy_btn);
                if props.can_open_in_file_manager {
                    let open_slug = entry.slug.to_owned();
                    let open_dir = entry.directory.to_owned();
                    let open_cb = on_open_in_file_manager.clone();
                    let open_action = Rc::new(move |s: &mut S, tx: &mut Tx| {
                        open_cb(s, open_slug.clone(), open_dir.clone(), tx);
                    });
                    let open_click = open_action.clone();
                    bottom_actions = bottom_actions.child(
                        row()
                            .key(format!("session-worktree-open-{}", entry.slug))
                            .role("button")
                            .label(props.open_in_file_manager_label)
                            .help(props.open_in_file_manager_label)
                            .focusable(true)
                            .size(20.0, 20.0)
                            .center()
                            .cursor(rune::Cursor::Pointer)
                            .fill(Color::TRANSPARENT)
                            .hover(t.color("surface-interactive-hover"))
                            .focus_ring(1.0, -1.0, k.c.border_focus)
                            .on_press_tx(move |s, tx| open_click(s, tx))
                            .on_key(layout::enter_action(open_action))
                            .child(
                                rune::icon(&crate::workspace_tree::icons::FOLDER_OPEN, 12.0)
                                    .color(t.color("text-secondary"))
                                    .a11y_hidden(),
                            ),
                    );
                }
                actions_col = actions_col.child(bottom_actions);
            }

            let mut item_row = row()
                .key(format!("session-worktree-row-{}", entry.slug))
                .w_full()
                .min_w(0.0)
                .min_h(59.0)
                .px(12.0)
                .py(10.0)
                .items_center()
                .gap(t.space(Space::Sm).px())
                .fill(if entry.selected {
                    t.color("menu-item-selected-bg")
                } else {
                    Color::TRANSPARENT
                })
                .hover(if entry.selected {
                    t.color("menu-item-selected-bg")
                } else {
                    t.color("menu-item-hover-bg")
                })
                .child(label_col);
            if idx + 1 < entry_count {
                item_row = item_row
                    .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
                    .border_layout();
            }
            if entry.removable || !entry.directory.is_empty() {
                item_row = item_row.child(actions_col);
            }

            list = list.child(item_row);
        }

        let menu_label = if ctx.prefix.is_empty() {
            display_value
        } else {
            ctx.prefix.as_str()
        };
        let max_width = if props.viewport_width > 0.0 {
            (props.viewport_width - 16.0).clamp(240.0, 520.0)
        } else {
            520.0
        };
        let min_width = max_width.min(440.0);
        let surface = col()
            .key(crate::composer::WORKTREE_MENU)
            .role("listbox")
            .label(menu_label)
            .focus_group()
            .focusable(true)
            .tab_index(-1)
            .focus_return(crate::composer::WORKTREE_TRIGGER)
            .modal_tx(true, move |s, _| close(s))
            .min_w(min_width)
            .max_w(max_width)
            .fill(t.color("surface-overlay"))
            .border(1.0, t.color("border-base"))
            .border_layout()
            .child(create_row)
            .child(el().w_full().h(1.0).fill(t.color("border-divider")))
            .child(list);
        let surface = k.elevate(surface, &k.elevation.floating);
        let anchored = rune_kit::popover::anchored(
            &k,
            surface,
            crate::composer::WORKTREE_TRIGGER,
            rune_kit::Placement::TopStart,
            crate::tokens::POPOVER_ATTACHED_GAP,
        )
        .transition(rune::Transition::none());
        overlays.push(anchored);
    }

    Some(trigger)
}

pub fn commit_message<S: 'static>(
    text: &TextEdit,
    label: &str,
    edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
) -> El {
    layout::textarea(text)
        .label(label)
        .placeholder(label)
        .on_edit(edit)
        .build(&field_kit(dark()))
        .remaining()
}

pub fn file<S: 'static>(
    path: String,
    kind: String,
    counts: Option<(u64, u64)>,
    help: String,
    disabled: bool,
    selected: bool,
    click: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let label = counts.map_or_else(
        || format!("{kind} {path}"),
        |(a, d)| format!("{kind} {path} +{a} −{d}"),
    );
    Button::new(label)
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .help(help)
        .disabled(disabled)
        .on_press_tx(click)
        .label_with(move |font, ink| {
            row()
                .full_width()
                .items_center()
                .separate(Space::Sm)
                .child(text(kind).font(font).color(ink))
                .child(
                    text(path)
                        .font(font)
                        .color(ink)
                        .truncate()
                        .remaining()
                        .shrink()
                        .literal_direction(),
                )
                .child(counts.map_or_else(rune::el, |(plus, minus)| super::changes(plus, minus)))
        })
        .build(&kit(dark()))
        .remaining()
        .shrink()
        .checked(selected)
}

pub fn with_file_drop<S: 'static>(
    button: El,
    drop: impl Fn(&mut S, [f32; 2], &mut Tx) + 'static,
) -> El {
    button.on_drag(move |s, drag, tx| {
        if drag.phase == Phase::Move {
            drag.data = 1.0;
        }
        if drag.phase == Phase::Up && !drag.cancelled() && drag.data != 0.0 {
            drop(s, drag.window_point(), tx);
        }
    })
}
