use super::super::actions::Display;
use super::{
    STEP,
    slicing::{prefix_measured, units},
};
use crate::{
    State, screen,
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, catalogue,
    layout::{self, Layout},
};
use std::borrow::Cow;

const WINDOW_MEASURE_CACHE_LIMIT: usize = 256;

#[derive(Clone, Copy)]
pub(super) struct WindowMeasureEntry {
    pub(super) table_width: Option<f32>,
    budget: usize,
    len: usize,
    ptr: usize,
    sample: u64,
    full_hash: Option<u64>,
    non_append_rev: u64,
    provided_retained: Option<usize>,
    total_units: usize,
    cut_bytes: usize,
    cut_units: usize,
    next_units: usize,
}

#[derive(Default)]
pub(in crate::chat) struct WindowMeasureCache {
    pub(super) entries: std::collections::HashMap<String, WindowMeasureEntry>,
    #[cfg(test)]
    pub(in crate::chat) scans: usize,
}

impl WindowMeasureCache {
    pub(in crate::chat) fn clear(&mut self) {
        self.entries.clear();
    }
}

pub(in crate::chat) fn sample_bytes(s: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let bytes = s.as_bytes();
    let mut h = DefaultHasher::new();
    bytes.len().hash(&mut h);
    if bytes.len() <= 48 {
        bytes.hash(&mut h);
    } else {
        let mid = bytes.len() / 2;
        bytes[..16].hash(&mut h);
        bytes[mid - 8..mid + 8].hash(&mut h);
        bytes[bytes.len() - 16..].hash(&mut h);
    }
    h.finish()
}

fn hash_bytes(s: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    s.as_bytes().hash(&mut h);
    h.finish()
}

pub(in crate::chat) fn window(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    window_with_total_mode(s, key, parts, limit, None, false, render)
}

#[cfg(test)]
pub(in crate::chat) fn window_with_total(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    total: Option<(usize, usize)>,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    window_with_total_mode(s, key, parts, limit, total, false, render)
}

pub(in crate::chat) fn window_with_total_stable(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    total: Option<(usize, usize)>,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    window_with_total_mode(s, key, parts, limit, total, true, render)
}

pub(super) fn window_with_total_mode(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    total: Option<(usize, usize)>,
    stable_source: bool,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    let steps = s.transcript_display.steps(&key);
    let budget = limit.saturating_add(steps.saturating_mul(STEP));
    let (shown, units, retained_hidden, more) = if let [one] = parts {
        measure_single_cached(
            s,
            &key,
            one,
            budget,
            total.map(|(retained, _)| retained),
            stable_source,
        )
    } else {
        let retained = total.map_or_else(
            || parts.iter().map(|part| units(part)).sum(),
            |(retained, _)| retained,
        );
        prefix_measured(parts, budget, retained)
    };
    let hidden = retained_hidden.max(total.map_or(0, |(_, total)| total).saturating_sub(units));
    let content_key = format!("{key}-content");
    let mut body = col().full_width().separate(Space::Sm).child(
        render(&shown, units)
            .key(content_key.clone())
            .focusable(steps > 0 && retained_hidden == 0)
            .tab_index(-1),
    );
    // Kit needs the actual column width to build a table scrollbar. Measure
    // outside the Markdown memo so panel resizes also update cached messages.
    if parts.len() == 1 && shown.contains('|') {
        let scope = s.input_scope.clone();
        let target = key.clone();
        body = body.on_layout_tx(move |s: &mut State, [_, _, width, _], tx| {
            if s.current_scope(&scope)
                && width.is_finite()
                && width > 0.0
                && let Some(entry) = s
                    .transcript_display
                    .window_measure_cache
                    .borrow_mut()
                    .entries
                    .get_mut(&target)
                && entry.table_width != Some(width)
            {
                entry.table_width = Some(width);
                s.revision += 1;
            } else {
                tx.live_only();
            }
        });
    }
    if hidden > 0 {
        let status = catalogue::format(
            locale(),
            if hidden == 1 {
                "messageBlock.hiddenText.one"
            } else {
                "messageBlock.hiddenText.other"
            },
            &[("count", &hidden.to_string())],
        );
        let label = if more == hidden {
            t("messageBlock.hiddenText.showAll").into()
        } else {
            catalogue::format(
                locale(),
                "messageBlock.hiddenText.showMore",
                &[("count", &more.to_string())],
            )
        };
        let notice = format!("{key}-notice");
        let target = key.clone();
        let final_reveal = more == retained_hidden;
        body = body.child(
            layout::action_row()
                .child(text(status).key(notice.clone()))
                .children((more > 0).then(|| {
                    layout::button_tx(
                        &label,
                        false,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            tx.keep_on_screen(&content_key);
                            if final_reveal && tx.by_keys() {
                                tx.focus(&content_key, true);
                            }
                            Display::reveal_next(s, &target);
                        }),
                    )
                    .key(format!("reveal-{key}"))
                    .described_by(notice)
                })),
        );
    }
    body.key(key)
}

pub(super) fn measure_single_cached<'a>(
    s: &State,
    key: &str,
    one: &'a str,
    budget: usize,
    provided_retained: Option<usize>,
    stable_source: bool,
) -> (Cow<'a, str>, usize, usize, usize) {
    let non_append_rev = s.transcript_display.non_append_content_revision();
    let ptr = one.as_ptr() as usize;
    let len = one.len();
    let sample = sample_bytes(one);
    let full_hash = (!stable_source).then(|| hash_bytes(one));
    let mut cache = s.transcript_display.window_measure_cache.borrow_mut();
    if let Some(entry) = cache.entries.get_mut(key)
        && entry.budget == budget
        && entry.non_append_rev == non_append_rev
        && entry.provided_retained.is_some() == provided_retained.is_some()
        && entry.cut_bytes <= len
        && one.is_char_boundary(entry.cut_bytes)
    {
        let exact_match = entry.len == len
            && entry.provided_retained == provided_retained
            && if stable_source {
                entry.ptr == ptr && entry.sample == sample
            } else {
                entry.full_hash.is_some() && entry.full_hash == full_hash
            };
        if exact_match {
            return (
                Cow::Borrowed(&one[..entry.cut_bytes]),
                entry.cut_units,
                entry.total_units.saturating_sub(entry.cut_units),
                entry.next_units.saturating_sub(entry.cut_units),
            );
        }
        let next_budget = budget.saturating_add(STEP);
        if stable_source
            && len > entry.len
            && entry.total_units > budget
            && one.is_char_boundary(entry.len)
            && sample_bytes(&one[..entry.len]) == entry.sample
        {
            let total_units = match provided_retained {
                Some(retained) => retained,
                None => entry.total_units.saturating_add(units(&one[entry.len..])),
            };
            let next_units = if total_units <= next_budget {
                Some(total_units)
            } else if entry.total_units > next_budget {
                Some(entry.next_units)
            } else {
                None
            };
            if let Some(next_units) = next_units {
                entry.len = len;
                entry.ptr = ptr;
                entry.sample = sample;
                entry.full_hash = None;
                entry.provided_retained = provided_retained;
                entry.total_units = total_units;
                entry.next_units = next_units;
                return (
                    Cow::Borrowed(&one[..entry.cut_bytes]),
                    entry.cut_units,
                    total_units.saturating_sub(entry.cut_units),
                    next_units.saturating_sub(entry.cut_units),
                );
            }
        }
    }
    #[cfg(test)]
    {
        cache.scans += 1;
    }
    let retained = provided_retained.unwrap_or_else(|| units(one));
    let (shown, count, retained_hidden, more) = prefix_measured(&[one], budget, retained);
    let entry = WindowMeasureEntry {
        table_width: cache.entries.get(key).and_then(|entry| entry.table_width),
        budget,
        len,
        ptr,
        sample,
        full_hash,
        non_append_rev,
        provided_retained,
        total_units: retained,
        cut_bytes: shown.len(),
        cut_units: count,
        next_units: count.saturating_add(more),
    };
    if !cache.entries.contains_key(key) && cache.entries.len() >= WINDOW_MEASURE_CACHE_LIMIT {
        cache.entries.clear();
    }
    cache.entries.insert(key.to_owned(), entry);
    (shown, count, retained_hidden, more)
}
