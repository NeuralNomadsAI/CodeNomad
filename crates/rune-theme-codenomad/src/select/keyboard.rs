//! Shared type-erased pointer and keyboard handlers for [`super::Select`].

use rune::{El, Key, Mods, Tx};
use std::rc::Rc;

pub(super) type TogglePressFn = Box<dyn Fn(El, bool, Option<String>) -> El>;
pub(super) type ToggleKeyFn = Box<dyn Fn(El, bool, bool, Option<String>, Option<String>) -> El>;
pub(super) type CloseModalFn = Box<dyn Fn(El) -> El>;
pub(super) type CloseNavFn = Box<dyn Fn(El, String, Vec<String>) -> El>;
pub(super) type ChooseRowFn = Box<dyn Fn(usize, String, String) -> Box<dyn Fn(El) -> El>>;
pub(super) type StepKeyFn =
    Box<dyn Fn(El, Vec<(String, String, bool)>, Option<usize>, Option<String>, bool) -> El>;

pub(super) fn make_toggle_handlers<S: 'static>(
    f: impl Fn(&mut S, &mut Tx) + 'static,
) -> (TogglePressFn, ToggleKeyFn) {
    let f = Rc::new(f);
    let press = f.clone();
    let toggle_press: TogglePressFn = Box::new(move |el, open, first| {
        let press = press.clone();
        el.on_press_tx(move |s: &mut S, tx| {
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
            if event.key == Key::Tab
                && !event.mods.ctrl
                && !event.mods.alt
                && !event.mods.cmd
                && !event.mods.logo
            {
                close(s, tx);
                return false;
            }
            if event.mods != Mods::default() {
                return false;
            }
            if event.key == Key::Escape {
                close(s, tx);
                tx.focus(trigger_key.clone(), true);
                return true;
            }
            if keys.is_empty() {
                return false;
            }
            let current_idx = tx
                .focused()
                .and_then(|focused| keys.iter().position(|k| k == focused));
            let next = match event.key {
                Key::Down => Some(current_idx.map_or(0, |i| (i + 1) % keys.len())),
                Key::Up => {
                    Some(current_idx.map_or(keys.len() - 1, |i| (i + keys.len() - 1) % keys.len()))
                }
                Key::Home => Some(0),
                Key::End => Some(keys.len() - 1),
                _ => None,
            };
            if let Some(index) = next {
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
            let click = pick.clone();
            let key = pick.clone();
            let click_val = value.clone();
            let key_val = value.clone();
            let click_focus = trigger_key.clone();
            let key_focus = trigger_key.clone();
            el.on_press_tx(move |s: &mut S, tx| {
                click(s, index, &click_val, tx);
                tx.focus(click_focus.clone(), tx.focus_visible());
            })
            .on_key(move |s: &mut S, event, tx| {
                if event.mods != Mods::default() {
                    return false;
                }
                match event.key {
                    Key::Enter => {
                        if !tx.key_repeat() {
                            key(s, index, &key_val, tx);
                            tx.focus(key_focus.clone(), true);
                        }
                        true
                    }
                    Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            key(s, index, &key_val, tx);
                            tx.focus(key_focus.clone(), true);
                        }
                        true
                    }
                    _ => false,
                }
            })
        })
    });
    let step_key: StepKeyFn = Box::new(move |el, options, selected_index, current, match_by_id| {
        let step = f.clone();
        el.chain_on_key(move |s: &mut S, event, tx| {
            if event.mods != Mods::default() {
                return false;
            }
            let delta = match event.key {
                Key::Down => 1isize,
                Key::Up => -1isize,
                _ => return false,
            };
            if tx.key_repeat() {
                return true;
            }
            let enabled: Vec<(usize, &str)> = options
                .iter()
                .enumerate()
                .filter(|(_, (_, _, dis))| !*dis)
                .map(|(i, (id, label, _))| {
                    (
                        i,
                        if match_by_id {
                            id.as_str()
                        } else {
                            label.as_str()
                        },
                    )
                })
                .collect();
            if enabled.is_empty() {
                return true;
            }
            let idx = selected_index
                .and_then(|sel| enabled.iter().position(|(i, _)| *i == sel))
                .or_else(|| {
                    current
                        .as_deref()
                        .and_then(|c| enabled.iter().position(|(_, val)| *val == c))
                });
            let next = match idx {
                Some(i) => (i as isize + delta).clamp(0, (enabled.len() - 1) as isize) as usize,
                None if delta > 0 => 0,
                None => enabled.len() - 1,
            };
            let (next_index, next_value) = enabled[next];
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
