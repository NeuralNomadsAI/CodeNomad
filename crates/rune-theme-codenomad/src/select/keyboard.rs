//! Shared state composition and closed-state arrow stepping for [`super::Select`].
//!
//! Open-state listbox navigation (`Up`/`Down`/`Home`/`End`/`PageUp`/`PageDown`, type-ahead,
//! `Enter`/`Space` activation, `Tab` trapping, `Escape` / outside-press dismissal, and focus
//! return) is handled natively by Rune's `role="combobox"` + modal `role="listbox"`
//! `focus_group` together with `rune_kit::headless::{Dismiss, ListboxItem}`.

use rune::{El, Key, KeyHandler, Mods, StateAccess, TxHandler};
use rune_kit::headless::{ItemHandler, Lens, SelectEvent, SelectState, step_select_option};

pub(super) fn pin_lens<T, F: for<'a> Fn(StateAccess<'a>) -> &'a mut T + 'static>(f: F) -> F {
    f
}

pub(super) fn compose_state_tx(
    lens: Option<Lens<SelectState>>,
    user: Option<TxHandler>,
    event: SelectEvent,
) -> Option<TxHandler> {
    let Some(lens) = lens else {
        return user;
    };
    Some(TxHandler::from_erased(move |mut s, tx| {
        lens(s.reborrow()).step(event);
        if let Some(cb) = &user {
            cb.call(s, tx);
        }
    }))
}

pub(super) fn option_press_handler(
    lens: Option<Lens<SelectState>>,
    choose: Option<ItemHandler>,
    index: usize,
    value: String,
) -> Option<TxHandler> {
    if lens.is_none() && choose.is_none() {
        return None;
    }
    Some(TxHandler::from_erased(move |mut s, tx| {
        if let Some(lens) = &lens {
            lens(s.reborrow()).close();
        }
        if let Some(cb) = &choose {
            cb(s, index, &value, tx);
        }
    }))
}

pub(super) fn attach_closed_step(
    el: El,
    options: Vec<(String, bool)>,
    selected_index: Option<usize>,
    current: Option<String>,
    choose: ItemHandler,
) -> El {
    el.chain_on_key_handler(KeyHandler::from_erased(move |s, event, tx| {
        if event.mods != Mods::default() || !matches!(event.key, Key::Up | Key::Down) {
            return false;
        }
        if tx.key_repeat() {
            return true;
        }
        let down = event.key == Key::Down;
        let next_index = if let Some(sel) = selected_index.filter(|&i| i < options.len()) {
            if down {
                ((sel + 1)..options.len()).find(|&j| !options[j].1)
            } else {
                (0..sel).rev().find(|&j| !options[j].1)
            }
        } else {
            step_select_option(&options, current.as_deref(), down).and_then(|next| {
                options
                    .iter()
                    .position(|(value, disabled)| !disabled && value == next)
            })
        };
        let Some(next_index) = next_index else {
            return true;
        };
        let next_value = options[next_index].0.as_str();
        let unchanged = selected_index.map_or_else(
            || current.as_deref() == Some(next_value),
            |sel| sel == next_index,
        );
        if !unchanged {
            choose(s, next_index, next_value, tx);
        }
        true
    }))
}
