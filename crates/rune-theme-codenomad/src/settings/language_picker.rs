use super::{LANGUAGE_PICKER_WIDTH, icons};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, el, row, text};

/// Centered language dropdown matching Solid `LocaleSelector`: `[Languages icon  Centered Label  Chevron]`.
#[allow(clippy::too_many_arguments)]
pub fn build_language_picker<S: 'static>(
    key: &str,
    label: &str,
    options: &[&str],
    current: Option<&str>,
    open: bool,
    disabled: bool,
    layers: &mut Vec<El>,
    on_toggle: impl Fn(&mut S) + Clone + 'static,
    on_close: impl Fn(&mut S) + Clone + 'static,
    on_choose: impl Fn(&mut S, &'static str) + Clone + 'static,
) -> El {
    build_language_picker_in(
        key, label, options, current, open, disabled, layers, None, on_toggle, on_close, on_choose,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_language_picker_in<S: 'static>(
    key: &str,
    label: &str,
    options: &[&str],
    current: Option<&str>,
    open: bool,
    disabled: bool,
    layers: &mut Vec<El>,
    anchor_bounds: Option<&str>,
    on_toggle: impl Fn(&mut S) + Clone + 'static,
    on_close: impl Fn(&mut S) + Clone + 'static,
    on_choose: impl Fn(&mut S, &'static str) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let trigger_key = format!("{key}-trigger");
    let current_label = current.unwrap_or("");
    let trigger_h = t.length(Length::Selector).px();
    let label_font = rune::TextStyle::new(14.0, t.number("font-weight-regular").px()).lh(20.0);

    let toggle_click = on_toggle.clone();
    let toggle_key = on_toggle;
    let focus_selected_key = current
        .and_then(|cur| options.iter().position(|opt| *opt == cur))
        .or_else(|| (!options.is_empty()).then_some(0))
        .map(|i| format!("{key}-option-{i}"));
    let focus_last_key =
        (!options.is_empty()).then(|| format!("{key}-option-{}", options.len() - 1));
    let mut trigger = row()
        .key(trigger_key.clone())
        .role("combobox")
        .label(label)
        .a11y_value(current_label)
        .expanded(open && !disabled)
        .disabled(disabled)
        .focusable(!disabled)
        .w(LANGUAGE_PICKER_WIDTH)
        .h(trigger_h)
        .px(t.space(Space::Sm).px())
        .separate(Space::Xs)
        .center_y()
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .motion(rune::Spring::NONE)
        .child(
            rune::icon(&icons::LANGUAGES, 16.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            el().grow(1.0).shrink().min_w(0.0).center().child(
                text(current_label)
                    .font(label_font)
                    .color(if disabled {
                        t.color("text-muted")
                    } else {
                        t.color("text-primary")
                    })
                    .truncate()
                    .a11y_hidden(),
            ),
        )
        .child(
            crate::disclosure::selector_chevron(open && !disabled, 12.0)
                .color(t.color("text-muted")),
        );
    if disabled {
        trigger = trigger.opacity(0.55);
    } else {
        trigger = trigger
            .hover(t.color("surface-hover"))
            .on_press(move |s| toggle_click(s))
            .on_key(move |s, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match event.key {
                    rune::Key::Down => {
                        if !tx.key_repeat() {
                            if !open {
                                toggle_key(s);
                            }
                            if let Some(target) = &focus_selected_key {
                                tx.focus(target, true);
                            }
                        }
                        true
                    }
                    rune::Key::Up => {
                        if !tx.key_repeat() {
                            if !open {
                                toggle_key(s);
                            }
                            if let Some(target) = &focus_last_key {
                                tx.focus(target, true);
                            }
                        }
                        true
                    }
                    rune::Key::Enter => {
                        if !tx.key_repeat() {
                            toggle_key(s);
                            if !open && let Some(target) = &focus_selected_key {
                                tx.focus(target, true);
                            }
                        }
                        true
                    }
                    rune::Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            toggle_key(s);
                            if !open && let Some(target) = &focus_selected_key {
                                tx.focus(target, true);
                            }
                        }
                        true
                    }
                    _ => false,
                }
            });
    }
    let trigger = trigger.focus_ring(2.0, 2.0, kit.c.border_focus);

    if open && !disabled {
        let option_keys: Vec<String> = (0..options.len())
            .map(|i| format!("{key}-option-{i}"))
            .collect();
        let mut list = col()
            .key(format!("{key}-list"))
            .role("listbox")
            .label(label)
            .focus_group()
            .full_width()
            .min_w(0.0)
            .pad(Space::Xs)
            .separate(Space::Xxs);
        for (index, &option) in options.iter().enumerate() {
            let selected = current == Some(option);
            let chosen_value: &'static str = crate::catalogue::LANGUAGE_NAMES
                .iter()
                .map(|(_, name)| *name)
                .find(|name| *name == option)
                .unwrap_or("");
            let pick_click = on_choose.clone();
            let pick_key = on_choose.clone();
            let return_trigger = trigger_key.clone();
            let return_trigger_key = trigger_key.clone();
            let fill = if selected {
                t.color("menu-item-selected-bg")
            } else {
                rune::Color::TRANSPARENT
            };
            let item = row()
                .key(option_keys[index].clone())
                .role("option")
                .label(option)
                .focus_selected(selected)
                .focusable(true)
                .full_width()
                .min_w(0.0)
                .h(32.0)
                .px(t.space(Space::Sm).px())
                .center_y()
                .fill(fill)
                .hover(t.color("menu-item-hover-bg"))
                .child(
                    text(option)
                        .text_role(TextRole::Body)
                        .color(t.color("text-primary"))
                        .grow(1.0)
                        .shrink()
                        .truncate()
                        .a11y_hidden(),
                )
                .on_press_tx(move |s, tx| {
                    if !chosen_value.is_empty() {
                        pick_click(s, chosen_value);
                    }
                    tx.focus(return_trigger.clone(), true);
                })
                .on_key(move |s, event, tx| {
                    if event.mods != rune::Mods::default() {
                        return false;
                    }
                    match event.key {
                        rune::Key::Enter => {
                            if !tx.key_repeat() {
                                if !chosen_value.is_empty() {
                                    pick_key(s, chosen_value);
                                }
                                tx.focus(return_trigger_key.clone(), true);
                            }
                            true
                        }
                        rune::Key::Text(ref ch) if ch == " " => {
                            if !tx.key_repeat() {
                                if !chosen_value.is_empty() {
                                    pick_key(s, chosen_value);
                                }
                                tx.focus(return_trigger_key.clone(), true);
                            }
                            true
                        }
                        _ => false,
                    }
                })
                .focus_ring(1.0, 0.0, kit.c.border_focus);
            list = list.child(item);
        }
        let close_esc = on_close.clone();
        let close_modal = on_close;
        let esc_trigger = trigger_key.clone();
        let keys_for_nav = option_keys;
        let popover = col()
            .key(format!("{key}-popover"))
            .w(LANGUAGE_PICKER_WIDTH)
            .min_h(0.0)
            .shrink()
            .max_h(320.0)
            .fill(t.color("surface-overlay"))
            .border(1.0, t.color("border-base"))
            .child(rune_kit::popover::fit_scroll(list))
            .focus_return(trigger_key.clone())
            .modal_tx(true, move |s, _| close_modal(s))
            .modal_click_outside(true)
            .on_key(move |s, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                if event.key == rune::Key::Escape {
                    close_esc(s);
                    tx.focus(esc_trigger.clone(), true);
                    return true;
                }
                if keys_for_nav.is_empty() {
                    return false;
                }
                let current_idx = tx
                    .focused()
                    .and_then(|focused| keys_for_nav.iter().position(|k| k == focused));
                let next = match event.key {
                    rune::Key::Down => {
                        Some(current_idx.map_or(0, |i| (i + 1) % keys_for_nav.len()))
                    }
                    rune::Key::Up => Some(current_idx.map_or(keys_for_nav.len() - 1, |i| {
                        (i + keys_for_nav.len() - 1) % keys_for_nav.len()
                    })),
                    rune::Key::Home => Some(0),
                    rune::Key::End => Some(keys_for_nav.len() - 1),
                    _ => None,
                };
                if let Some(index) = next {
                    tx.focus(keys_for_nav[index].clone(), true);
                    return true;
                }
                false
            });
        let anchored = rune_kit::popover::anchored(
            kit,
            popover,
            &trigger_key,
            rune_kit::Placement::BottomStart,
            t.popover_gap(),
        );
        layers.push(match anchor_bounds {
            Some(bounds) => anchored.anchored_in(bounds),
            None => anchored,
        });
    }
    trigger
}
