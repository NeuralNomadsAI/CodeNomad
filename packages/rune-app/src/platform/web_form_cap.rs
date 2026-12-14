//! Browser-side capture-phase replacement cap for Rune's hidden form `<textarea>`.
//!
//! Runs strictly before Rune's `bridge.js` bubble-phase `input` / `compositionend` listeners so
//! large browser text replacements (autocorrect, dictation, spellcheck, IME commit, drag-drop)
//! are bounded to `MAX_FORM_EDITOR_UTF16` before `web_edit` passes them into `TextEdit`.

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, PartialEq)]
enum Selection {
    Restore,
    Caret(usize),
}

#[cfg(any(target_arch = "wasm32", test))]
fn dom_limit(prev_len: usize, doc_utf16: usize, max_utf16: usize) -> usize {
    max_utf16.saturating_sub(doc_utf16.saturating_sub(prev_len))
}

#[cfg(any(target_arch = "wasm32", test))]
fn bound_dom_replacement(
    prev: &[u16],
    next: &[u16],
    selected: Option<std::ops::Range<usize>>,
    doc_utf16: usize,
    max_utf16: usize,
) -> Option<(Vec<u16>, Selection)> {
    let limit = dom_limit(prev.len(), doc_utf16, max_utf16);
    if next.len() <= limit {
        return None;
    }
    let (prefix, suffix) = replacement_edges(prev, next, selected);
    let mut take = limit.saturating_sub(prefix + suffix);
    if take > 0 && is_high_surrogate(next[prefix + take - 1]) {
        take -= 1;
    }
    if take == 0 {
        return Some((prev.to_vec(), Selection::Restore));
    }
    let caret = prefix + take;
    let mut out = Vec::with_capacity(caret + suffix);
    out.extend_from_slice(&next[..caret]);
    out.extend_from_slice(&next[next.len() - suffix..]);
    Some((out, Selection::Caret(caret)))
}

#[cfg(any(target_arch = "wasm32", test))]
fn replacement_edges(
    prev: &[u16],
    next: &[u16],
    selected: Option<std::ops::Range<usize>>,
) -> (usize, usize) {
    // A replacement may repeat either edge of the selection. Autocorrect can edit elsewhere.
    if let Some(range) = selected
        && prev.get(range.clone()).is_some()
        && !prev.get(range.start).is_some_and(|&u| is_low_surrogate(u))
        && !prev.get(range.end).is_some_and(|&u| is_low_surrogate(u))
        && next.len() >= prev.len() - range.len()
        && next.starts_with(&prev[..range.start])
        && next.ends_with(&prev[range.end..])
    {
        return (range.start, prev.len() - range.end);
    }
    let min_len = prev.len().min(next.len());
    let mut prefix = 0usize;
    while prefix < min_len && prev[prefix] == next[prefix] {
        prefix += 1;
    }
    if prefix > 0 && is_high_surrogate(next[prefix - 1]) {
        prefix -= 1;
    }
    let mut suffix = 0usize;
    while suffix < (min_len - prefix)
        && prev[prev.len() - 1 - suffix] == next[next.len() - 1 - suffix]
    {
        suffix += 1;
    }
    if suffix > 0 && is_low_surrogate(next[next.len() - suffix]) {
        suffix -= 1;
    }
    (prefix, suffix)
}

#[cfg(any(target_arch = "wasm32", test))]
fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

#[cfg(any(target_arch = "wasm32", test))]
fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::{Selection, bound_dom_replacement, dom_limit};
    use rune_theme_codenomad::form_controls::MAX_FORM_EDITOR_UTF16;
    use std::sync::Mutex;
    use wasm_bindgen::{JsCast, closure::Closure};

    struct CapState {
        installed: bool,
        active_doc_utf16: Option<usize>,
        password_limit: Option<usize>,
        prev_dom: Vec<u16>,
        prev_selection: Option<(u32, u32, String)>,
    }

    static STATE: Mutex<CapState> = Mutex::new(CapState {
        installed: false,
        active_doc_utf16: None,
        password_limit: None,
        prev_dom: Vec::new(),
        prev_selection: None,
    });

    pub(crate) fn sync(doc_utf16: Option<usize>) {
        if let Ok(mut guard) = STATE.lock() {
            let prev = guard.active_doc_utf16;
            guard.active_doc_utf16 = doc_utf16;
            if doc_utf16.is_none() && prev.is_some() {
                guard.prev_dom.clear();
                guard.prev_selection = None;
            }
        }
    }

    pub(crate) fn sync_password(limit: Option<usize>) {
        if let Ok(mut guard) = STATE.lock() {
            guard.password_limit = limit;
        }
    }

    pub(crate) fn install() {
        let Ok(mut guard) = STATE.lock() else {
            return;
        };
        if guard.installed {
            return;
        }
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        guard.installed = true;
        drop(guard);
        let target: &web_sys::EventTarget = document.as_ref();

        let snapshot_cb = Closure::<dyn FnMut(web_sys::Event)>::new(|event: web_sys::Event| {
            let Ok(mut guard) = STATE.lock() else {
                return;
            };
            if guard.active_doc_utf16.is_none() {
                return;
            }
            let Some(textarea) = event_textarea(&event) else {
                return;
            };
            if is_composing(&event) && event.type_() == "beforeinput" {
                return;
            }
            guard.prev_dom = textarea.value().encode_utf16().collect();
            guard.prev_selection = selection(&textarea);
        });
        for kind in ["focusin", "beforeinput", "compositionstart"] {
            let _ = target.add_event_listener_with_callback_and_bool(
                kind,
                snapshot_cb.as_ref().unchecked_ref(),
                true,
            );
        }
        snapshot_cb.forget();

        let clamp_cb = Closure::<dyn FnMut(web_sys::Event)>::new(|event: web_sys::Event| {
            let Ok(mut guard) = STATE.lock() else {
                return;
            };
            let kind = event.type_();
            if kind != "compositionupdate"
                && let Some(limit) = guard.password_limit
                && let Some(input) = event
                    .target()
                    .and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok())
                && input.type_() == "password"
            {
                // Rune's secure replacement bypasses its normal input-paste handler.
                // Bound the JS string before the bridge copies it into WASM.
                if string_length(input.as_ref(), "value") > limit {
                    input.set_value("");
                    event.stop_immediate_propagation();
                }
                return;
            }
            let Some(doc_utf16) = guard.active_doc_utf16 else {
                return;
            };
            let Some(textarea) = event_textarea(&event) else {
                return;
            };
            let selected = guard
                .prev_selection
                .as_ref()
                .map(|(start, end, _)| *start as usize..*end as usize);
            if kind == "compositionupdate" || (kind == "input" && is_composing(&event)) {
                // compositionupdate can queue a bridge read before the DOM changes. Check its
                // announced text too; writing the live preedit can cancel compositionend.
                let prev_len = guard.prev_dom.len();
                let limit = dom_limit(prev_len, doc_utf16, MAX_FORM_EDITOR_UTF16);
                let kept = prev_len.saturating_sub(selected.map_or(0, |range| range.len()));
                if textarea.text_length() as usize > limit
                    || (kind == "compositionupdate"
                        && string_length(event.as_ref(), "data") > limit.saturating_sub(kept))
                {
                    event.stop_immediate_propagation();
                }
                return;
            }
            let raw = textarea.value();
            let next: Vec<u16> = raw.encode_utf16().collect();
            let clamped = bound_dom_replacement(
                &guard.prev_dom,
                &next,
                selected,
                doc_utf16,
                MAX_FORM_EDITOR_UTF16,
            );
            if let Some((bounded, selection)) = clamped {
                let text = String::from_utf16_lossy(&bounded);
                textarea.set_value(&text);
                match selection {
                    Selection::Restore => {
                        if let Some((start, end, direction)) = &guard.prev_selection {
                            let _ = textarea
                                .set_selection_range_with_direction(*start, *end, direction);
                        }
                    }
                    Selection::Caret(pos) => {
                        let _ = textarea.set_selection_range(pos as u32, pos as u32);
                    }
                }
                guard.prev_dom = bounded;
            } else {
                guard.prev_dom = next;
            }
            guard.prev_selection = selection(&textarea);
        });
        for kind in ["input", "compositionupdate", "compositionend"] {
            let _ = target.add_event_listener_with_callback_and_bool(
                kind,
                clamp_cb.as_ref().unchecked_ref(),
                true,
            );
        }
        clamp_cb.forget();
    }

    fn string_length(target: &wasm_bindgen::JsValue, key: &str) -> usize {
        js_sys::Reflect::get(target, &key.into())
            .ok()
            .and_then(|value| value.dyn_into::<js_sys::JsString>().ok())
            .map_or(0, |value| value.length() as usize)
    }

    fn selection(textarea: &web_sys::HtmlTextAreaElement) -> Option<(u32, u32, String)> {
        Some((
            textarea.selection_start().ok()??,
            textarea.selection_end().ok()??,
            textarea.selection_direction().ok()??,
        ))
    }

    fn event_textarea(event: &web_sys::Event) -> Option<web_sys::HtmlTextAreaElement> {
        event
            .target()?
            .dyn_into::<web_sys::HtmlTextAreaElement>()
            .ok()
    }

    fn is_composing(event: &web_sys::Event) -> bool {
        js_sys::Reflect::get(event.as_ref(), &"isComposing".into())
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use web::{install, sync, sync_password};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn install() {}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sync(_doc_utf16: Option<usize>) {}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sync_password(_limit: Option<usize>) {}

#[cfg(test)]
mod tests {
    use super::{
        Selection::{Caret, Restore},
        bound_dom_replacement,
    };

    #[test]
    fn keeps_the_admissible_prefix_even_if_it_overlaps_the_selection() {
        let prev: Vec<u16> = "abcd".encode_utf16().collect();
        for (replacement, doc_len, expected, caret) in [
            ("zb", 20_480, "azcd", 2),
            ("b😀", 20_480, "abcd", 2),
            ("😀b", 20_479, "a😀cd", 3),
        ] {
            let next: Vec<u16> = format!("a{replacement}cd").encode_utf16().collect();
            assert_eq!(
                bound_dom_replacement(&prev, &next, Some(1..2), doc_len, 20_480),
                Some((expected.encode_utf16().collect(), Caret(caret))),
                "{replacement}"
            );
        }
    }

    #[test]
    fn rejecting_the_first_character_keeps_the_replaced_text() {
        let prev: Vec<u16> = "abcd".encode_utf16().collect();
        let replace = |text: &str| {
            let next: Vec<u16> = text.encode_utf16().collect();
            bound_dom_replacement(&prev, &next, Some(1..2), 20_480, 20_480)
        };
        assert_eq!(replace("a😀cd"), Some((prev.clone(), Restore)));
        assert_eq!(replace("acd"), None);
        assert_eq!(
            replace("az😀cd"),
            Some(("azcd".encode_utf16().collect(), Caret(2)))
        );
    }

    #[test]
    fn bounds_large_multiline_dom_replacement_before_bridge_dispatch() {
        let prev: Vec<u16> = "ab".encode_utf16().collect();
        let inserted = "x\n".repeat(25_000);
        let next_str = format!("a{inserted}b");
        let next: Vec<u16> = next_str.encode_utf16().collect();
        let (bounded, caret) = bound_dom_replacement(&prev, &next, None, 2, 20_480)
            .expect("must clamp oversized insert");
        assert_eq!(bounded.len(), 20_480);
        assert_eq!(caret, Caret(20_479));
        assert_eq!(bounded[0], b'a' as u16);
        assert_eq!(*bounded.last().unwrap(), b'b' as u16);
    }

    #[test]
    fn preserves_surrogate_pairs_and_passes_within_budget_edits() {
        let prev: Vec<u16> = "hi".encode_utf16().collect();
        let ok: Vec<u16> = "hi!".encode_utf16().collect();
        assert_eq!(bound_dom_replacement(&prev, &ok, None, 2, 10), None);

        // 5 remaining UTF-16 units with 3 surrogate-pair emojis (6 units): keeps 2 emojis (4 units).
        let emoji_next: Vec<u16> = "hi🦀🦀🦀".encode_utf16().collect();
        let (bounded, caret) = bound_dom_replacement(&prev, &emoji_next, None, 2, 7)
            .expect("must clamp at surrogate pair");
        assert_eq!(String::from_utf16(&bounded).unwrap(), "hi🦀🦀");
        assert_eq!(caret, Caret(6));
    }

    #[test]
    fn accounts_for_unmirrored_document_units_outside_dom_window() {
        let prev: Vec<u16> = "tail".encode_utf16().collect();
        let next: Vec<u16> = "tail123456".encode_utf16().collect();
        let (bounded, caret) = bound_dom_replacement(&prev, &next, Some(0..0), 20_477, 20_480)
            .expect("must respect full document UTF-16 budget");
        assert_eq!(String::from_utf16(&bounded).unwrap(), "tail123");
        assert_eq!(caret, Caret(7));
    }
}
