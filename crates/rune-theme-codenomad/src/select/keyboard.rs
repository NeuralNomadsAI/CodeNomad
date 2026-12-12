//! Shared type-erased pointer and keyboard handlers for [`super::Select`].

use rune::{El, Key, Mods, Tx};
use rune_kit::headless::{RovingFocus, list_nav::NavStep};
use std::rc::Rc;

pub(super) type TogglePressFn = Box<dyn Fn(El, bool, Option<String>) -> El>;
pub(super) type ToggleKeyFn = Box<dyn Fn(El, bool, bool, Option<String>, Option<String>) -> El>;
pub(super) type CloseModalFn = Box<dyn Fn(El) -> El>;
pub(super) type CloseNavFn = Box<dyn Fn(El, String, Vec<String>) -> El>;
pub(super) type ChooseRowFn = Box<dyn Fn(usize, String, String) -> Box<dyn FnOnce(El) -> El>>;
pub(super) type StepKeyFn =
    Box<dyn Fn(El, Vec<(String, bool)>, Option<usize>, Option<String>) -> El>;

pub(super) fn make_toggle_handlers<S: 'static>(
    f: impl Fn(&mut S, &mut Tx) + 'static,
) -> (TogglePressFn, ToggleKeyFn) {
    let f = Rc::new(f);
    let press = f.clone();
    let toggle_press: TogglePressFn = Box::new(move |el, open, first| {
        let press = press.clone();
        el.on_press(move |s: &mut S, tx: &mut Tx| {
            press(s, tx);
            if !open && let Some(target) = &first {
                tx.focus(target, tx.focus_visible());
            }
        })
    });
    let toggle_key: ToggleKeyFn = Box::new(move |el, open, step_closed, first, last| {
        let f = f.clone();
        el.on_key(move |s: &mut S, event, tx| {
            if event.mods.alt
                && !event.mods.ctrl
                && !event.mods.cmd
                && !event.mods.logo
                && !event.mods.shift
                && event.key == Key::Down
            {
                if !tx.key_repeat() {
                    if !open {
                        f(s, tx);
                    }
                    if let Some(target) = &first {
                        tx.focus(target, true);
                    }
                }
                return true;
            }
            if event.mods != Mods::default() {
                return false;
            }
            match event.key {
                Key::Enter => {
                    if !tx.key_repeat() {
                        f(s, tx);
                        if !open && let Some(target) = &first {
                            tx.focus(target, true);
                        }
                    }
                    true
                }
                Key::Text(ref ch) if ch == " " => {
                    if !tx.key_repeat() {
                        f(s, tx);
                        if !open && let Some(target) = &first {
                            tx.focus(target, true);
                        }
                    }
                    true
                }
                Key::Down if !step_closed => {
                    if !tx.key_repeat() {
                        if !open {
                            f(s, tx);
                        }
                        if let Some(target) = &first {
                            tx.focus(target, true);
                        }
                    }
                    true
                }
                Key::Up if !step_closed => {
                    if !tx.key_repeat() {
                        if !open {
                            f(s, tx);
                        }
                        if let Some(target) = &last {
                            tx.focus(target, true);
                        }
                    }
                    true
                }
                _ => false,
            }
        })
    });
    (toggle_press, toggle_key)
}

pub(super) fn make_close_handlers<S: 'static>(
    f: impl Fn(&mut S, &mut Tx) + 'static,
) -> (CloseModalFn, CloseNavFn) {
    let f = Rc::new(f);
    let modal = f.clone();
    let close_modal: CloseModalFn = Box::new(move |el| {
        let modal = modal.clone();
        el.modal_tx(true, move |s: &mut S, tx| modal(s, tx))
    });
    let close_nav: CloseNavFn = Box::new(move |el, trigger_key, keys| {
        let close = f.clone();
        el.on_key(move |s: &mut S, event, tx| {
            if event.mods != Mods::default() {
                return false;
            }
            if event.key == Key::Escape {
                close(s, tx);
                tx.return_focus(trigger_key.clone(), true);
                return true;
            }
            if keys.is_empty() {
                return false;
            }
            let current_idx = tx
                .focused()
                .and_then(|focused| keys.iter().position(|k| k == focused));
            let step = match event.key {
                Key::Down => NavStep::Down,
                Key::Up => NavStep::Up,
                Key::Home => NavStep::Home,
                Key::End => NavStep::End,
                _ => return false,
            };
            if let Some(index) = RovingFocus::vertical().active(current_idx).wrap(true).step(
                step,
                keys.len(),
                |_| false,
            ) {
                tx.focus(keys[index].clone(), true);
                return true;
            }
            false
        })
    });
    (close_modal, close_nav)
}

pub(super) fn make_choose_handlers<S: 'static>(
    f: impl Fn(&mut S, usize, &str, &mut Tx) + 'static,
) -> (ChooseRowFn, StepKeyFn) {
    let f = Rc::new(f);
    let pick = f.clone();
    let choose_row: ChooseRowFn = Box::new(move |index, value, trigger_key| {
        let pick = pick.clone();
        Box::new(move |el| {
            let choose = Rc::new(move |s: &mut S, tx: &mut Tx, ring| {
                pick(s, index, &value, tx);
                tx.return_focus(trigger_key.clone(), ring);
            });
            let click = choose.clone();
            el.on_press(move |s: &mut S, tx: &mut Tx| {
                let visible = tx.focus_visible();
                click(s, tx, visible)
            })
            .on_key(crate::primitives::enter_or_space_action(Rc::new(
                move |s: &mut S, tx: &mut Tx| choose(s, tx, true),
            )))
        })
    });
    let step_key: StepKeyFn = Box::new(move |el, options, selected_index, current| {
        let step = f.clone();
        let active = selected_index
            .filter(|&i| options.get(i).is_some_and(|o| !o.1))
            .or_else(|| {
                let current = current.as_ref()?;
                options
                    .iter()
                    .position(|(id, disabled)| !disabled && id == current)
            });
        el.chain_on_key(move |s: &mut S, event, tx| {
            if event.mods != Mods::default() {
                return false;
            }
            let direction = match event.key {
                Key::Down => NavStep::Down,
                Key::Up => NavStep::Up,
                _ => return false,
            };
            if tx.key_repeat() {
                return true;
            }
            let Some(next_index) = RovingFocus::vertical().active(active).wrap(false).step(
                direction,
                options.len(),
                |i| options[i].1,
            ) else {
                return true;
            };
            let next_value = options[next_index].0.as_str();
            let unchanged = selected_index.map_or_else(
                || current.as_deref() == Some(next_value),
                |sel| sel == next_index,
            );
            if !unchanged {
                step(s, next_index, next_value, tx);
            }
            true
        })
    });
    (choose_row, step_key)
}
