use super::{actions::Display, links};
use crate::{
    State, screen,
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, catalogue,
    layout::{self, Layout},
    markdown, transcript,
};
use std::borrow::Cow;

mod local_images;
mod mermaid;
#[cfg(test)]
mod streaming_perf_tests;

pub(super) use local_images::{
    Cache as LocalImagesCache, Conversation, ToolImageShadows, tool_image_paths,
};

pub(super) const PROSE_LIMIT: usize = 50_000;
pub(super) const TOOL_LIMIT: usize = 10_000;
pub(super) const HIGHLIGHT_LIMIT: usize = 100_000;
pub(super) const STEP: usize = 250_000;
const WINDOW_MEASURE_CACHE_LIMIT: usize = 256;

#[derive(Clone, Copy)]
struct WindowMeasureEntry {
    table_width: Option<f32>,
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
pub(super) struct WindowMeasureCache {
    entries: std::collections::HashMap<String, WindowMeasureEntry>,
    #[cfg(test)]
    pub(super) scans: usize,
}

impl WindowMeasureCache {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

pub(super) fn sample_bytes(s: &str) -> u64 {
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

pub(super) fn search_limit(
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
) -> usize {
    TOOL_LIMIT
        + if query.is_some_and(|query| query.active) {
            STEP
        } else {
            0
        }
}

pub(super) fn search_limit_for(
    s: &State,
    card_key: &str,
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
) -> usize {
    let revealed =
        query.is_some_and(|query| query.active) || s.transcript_display.search_revealed(card_key);
    TOOL_LIMIT + if revealed { STEP } else { 0 }
}

pub(super) fn clipped_tool_pane(
    s: &State,
    clip_key: &str,
    large: bool,
    build: impl FnOnce() -> El,
) -> El {
    let clip = s.transcript_display.tool_clock.clip_rect(clip_key);
    let nested = s.transcript_display.tool_clock.extend_clip(&clip);
    let content = s
        .transcript_display
        .tool_clock
        .with_active_clip(&nested, build);
    let watch_clip = clip.clone();
    let prev = std::cell::Cell::new(clip.get());
    markdown::tool_pane(content, large)
        .drawn_rect_into(&clip)
        .on_drawn_layout_tx(move |_: &mut State, _, tx| {
            let current = watch_clip.get();
            if current != prev.replace(current) {
                tx.wake_after(std::time::Duration::ZERO);
            }
            tx.live_only();
        })
}

pub(super) fn bounded_prose_matches(
    s: &State,
    key: &str,
    source: &str,
    limit: usize,
    conversation: Conversation<'_>,
    query: rune_theme_codenomad::timeline::search::Query<'_>,
) -> bool {
    let budget = limit.saturating_add(STEP.saturating_mul(s.transcript_display.steps(key)));
    let shown = prefix_only(source, budget);
    let truncated = shown.len() < source.len();
    let local = local_images::prepare(s, key, shown, truncated, conversation);
    let fallback = local.fallback_label();
    let image_search = local.image_search_text();
    markdown::prose_has_match_with_images(shown, truncated, query, &fallback, &image_search)
}

pub(super) fn bounded_prose_highlights_for(
    s: &State,
    card_key: &str,
    key: &str,
    source: &str,
    base_limit: usize,
    conversation: Conversation<'_>,
    query: rune_theme_codenomad::timeline::search::Query<'_>,
) -> bool {
    let revealed = query.active || s.transcript_display.search_revealed(card_key);
    let limit = base_limit + if revealed { STEP } else { 0 };
    let budget = limit.saturating_add(STEP.saturating_mul(s.transcript_display.steps(key)));
    let shown = prefix_only(source, budget);
    let truncated = shown.len() < source.len();
    let local = local_images::prepare(s, key, shown, truncated, conversation);
    let fallback = local.fallback_label();
    let image_search = local.image_search_text();
    markdown::prose_has_highlight_with_images(shown, truncated, query, &fallback, &image_search)
}

pub(super) fn skill_prose_matches(
    s: &State,
    card_key: &str,
    key: &str,
    source: &str,
    conversation: Conversation<'_>,
    query: rune_theme_codenomad::timeline::search::Query<'_>,
) -> bool {
    let revealed = query.active || s.transcript_display.search_revealed(card_key);
    let limit = PROSE_LIMIT + if revealed { STEP } else { 0 };
    bounded_prose_matches(s, key, source, limit, conversation, query)
}

pub(super) fn prose(s: &State, message: &str, key: String, source: &str, streaming: bool) -> El {
    prose_claimed(s, message, key, source, streaming, None, None)
}

pub(super) fn prose_claimed(
    s: &State,
    message: &str,
    key: String,
    source: &str,
    streaming: bool,
    part_index: Option<usize>,
    claimed: Option<&std::cell::Cell<bool>>,
) -> El {
    let query = s
        .transcript_display
        .search_highlight
        .as_ref()
        .filter(|hit| hit.message == message)
        .map(|hit| rune_theme_codenomad::timeline::search::Query {
            claimed,
            ..hit.text_query(part_index)
        });
    let revealed = query.is_some_and(|q| q.active)
        || s.transcript_display.search_revealed(&key)
        || s.transcript_display.search_revealed(message);
    let limit = PROSE_LIMIT + if revealed { STEP } else { 0 };
    prose_for(
        s,
        message,
        key,
        source,
        streaming,
        limit,
        Conversation::Root,
        query,
        true,
    )
}

pub(super) fn prose_search(
    s: &State,
    message: &str,
    card_key: &str,
    key: String,
    source: &str,
    conversation: Conversation<'_>,
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
) -> El {
    prose_pane_search(
        s,
        message,
        card_key,
        key,
        source,
        false,
        PROSE_LIMIT,
        conversation,
        query,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prose_pane_search(
    s: &State,
    message: &str,
    card_key: &str,
    key: String,
    source: &str,
    streaming: bool,
    base_limit: usize,
    conversation: Conversation<'_>,
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
) -> El {
    let revealed =
        query.is_some_and(|q| q.active) || s.transcript_display.search_revealed(card_key);
    let limit = base_limit + if revealed { STEP } else { 0 };
    prose_for(
        s,
        message,
        key,
        source,
        streaming,
        limit,
        conversation,
        query,
        false,
    )
}

pub(super) fn bounded_prose_matches_for(
    s: &State,
    card_key: &str,
    key: &str,
    source: &str,
    base_limit: usize,
    conversation: Conversation<'_>,
    query: rune_theme_codenomad::timeline::search::Query<'_>,
) -> bool {
    let revealed = query.active || s.transcript_display.search_revealed(card_key);
    let limit = base_limit + if revealed { STEP } else { 0 };
    bounded_prose_matches(s, key, source, limit, conversation, query)
}

#[cfg(test)]
pub(super) fn prose_at(s: &State, key: String, source: &str, streaming: bool, limit: usize) -> El {
    prose_for(
        s,
        "",
        key,
        source,
        streaming,
        limit,
        Conversation::Root,
        None,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn prose_for(
    s: &State,
    message: &str,
    key: String,
    source: &str,
    streaming: bool,
    limit: usize,
    conversation: Conversation<'_>,
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
    stable_source: bool,
) -> El {
    let group = key.clone();
    let scope = s.input_scope.clone();
    let link_scope = scope.clone();
    let unwrapped = s.transcript_display.unwrapped(&key);
    let diagram_sources = s.transcript_display.diagram_sources(&key);
    let steps = s.transcript_display.steps(&key);
    let version = s.transcript_display.stream_version();
    let memo_key = format!("{group}-markdown");
    let query = query.or_else(|| {
        s.transcript_display
            .search_highlight
            .as_ref()
            .filter(|hit| hit.message == message)
            .map(|hit| hit.text_query(None))
    });
    window_with_total_mode(
        s,
        key,
        &[source],
        limit,
        None,
        stable_source,
        |shown, units| {
            let truncated = shown.len() < source.len();
            let claim_active =
                query.is_some_and(|q| q.active && q.claimed.is_none_or(|claimed| !claimed.get()));
            let prose_query = query.map(|q| rune_theme_codenomad::timeline::search::Query {
                active: claim_active,
                claimed: None,
                ..q
            });
            let prebuilt_local = if claim_active
                && let Some(q) = query
                && let Some(claimed) = q.claimed
                && let Some(pq) = prose_query
            {
                let local = local_images::prepare(s, &group, shown, truncated, conversation);
                if markdown::prose_has_highlight_with_images(
                    shown,
                    truncated,
                    pq,
                    &local.fallback_label(),
                    &local.image_search_text(),
                ) {
                    claimed.set(true);
                }
                Some(local)
            } else {
                None
            };
            let active_locale = locale();
            let search_id = query
                .filter(|q| q.active)
                .and_then(|_| {
                    s.transcript_display
                        .search_highlight
                        .as_ref()
                        .filter(|hit| hit.message == message)
                        .map(|hit| hit.id)
                })
                .unwrap_or(0);
            let search_overrides = s
                .transcript_display
                .diagram_search_overrides(search_id, &group);
            let local_frame_stamp = local_images::frame_stamp(s, &group, conversation);
            let bare_frame_stamp = links::bare_paths::frame_stamp(s, &group);
            let link_stamp = links::help_stamp(s);
            let throttled_stream = streaming && units > TOOL_LIMIT;
            let frozen_truncated = throttled_stream && truncated;
            let highlight_code = units
                <= if streaming {
                    TOOL_LIMIT
                } else {
                    HIGHLIGHT_LIMIT
                };
            let table_width = s
                .transcript_display
                .window_measure_cache
                .borrow()
                .entries
                .get(&group)
                .and_then(|entry| entry.table_width);
            let stamp = (
                (
                    (throttled_stream && !truncated).then_some(version),
                    streaming,
                    truncated,
                    highlight_code,
                    steps,
                    std::rc::Rc::as_ptr(&scope) as usize,
                    active_locale,
                    &link_stamp,
                    bare_frame_stamp,
                    table_width.map(f32::to_bits),
                ),
                (
                    &unwrapped,
                    search_id,
                    prose_query.map(|q| (q.terms, q.ranked, q.active)),
                    query.filter(|q| q.active).map(|q| (q.terms, q.ranked)),
                    &diagram_sources,
                    &search_overrides,
                    local_frame_stamp,
                    frozen_truncated.then_some((
                        shown.len(),
                        sample_bytes(shown),
                        s.transcript_display.session_candidates_revision(),
                        s.transcript_display.non_append_content_revision(),
                    )),
                    (!throttled_stream).then_some(shown),
                ),
            );
            let build = || {
                #[cfg(test)]
                s.transcript_display
                    .markdown_builds
                    .set(s.transcript_display.markdown_builds.get() + 1);
                let local = prebuilt_local.unwrap_or_else(|| {
                    local_images::prepare(s, &group, shown, truncated, conversation)
                });
                let bare = links::bare_paths::prepare(s, &group, shown, streaming);
                let diagram_sources = diagram_sources.clone();
                // CodeFrame strips trailing line breaks. Live diagrams need to
                // know whether the final source line is complete.
                let line_ended = shown.ends_with(['\n', '\r']);
                let shown_tail = shown
                    .rsplit(['\n', '\r'])
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let search_overrides = search_overrides.clone();
                let search_terms = query
                    .filter(|q| q.active)
                    .map(|q| (q.terms.to_vec(), q.ranked));
                let diff_group = group.clone();
                let diff_scope = scope.clone();
                let image_scope = scope.clone();
                let image_search_terms = prose_query.map(|q| (q.terms.to_vec(), q.ranked));
                let (fallback_fn, image_search_fn, image_lookup, image_frame) =
                    local.into_render(image_scope, image_search_terms);
                let bare_resolve = |href: &str, inline: bool| bare.resolve(href, inline);
                let bare_resolver: Option<&dyn Fn(&str, bool) -> Option<String>> =
                    bare.has_links().then_some(&bare_resolve);
                markdown::prose_with_images_and_bare_paths(
                    shown,
                    table_width,
                    streaming,
                    truncated,
                    highlight_code,
                    prose_query,
                    links::on_open(link_scope.clone()),
                    links::on_menu(link_scope, active_locale),
                    links::help_for(s, active_locale),
                    {
                        let unwrapped = unwrapped.clone();
                        move |index, _| !unwrapped.contains(&index)
                    },
                    move |card, frame| {
                        let index = markdown::code_block_index(frame.index);
                        let group = group.clone();
                        let diagram_open = frame
                            .language
                            .is_some_and(|language| language.eq_ignore_ascii_case("mmd-open"));
                        let diagram = diagram_open
                            || frame
                                .language
                                .is_some_and(|language| language.eq_ignore_ascii_case("mmd"));
                        let copy = markdown::copy_button(
                            t("markdown.codeBlock.copy.label"),
                            screen::action_tx(&scope, {
                                let source = frame.source.to_owned();
                                move |s, tx| {
                                    s.transcript_display.children.cancel_copy();
                                    tx.copy(source.as_str());
                                }
                            }),
                        )
                        .key(format!("{group}-code-{index}-copy"));
                        let wrap = transcript::wrap_button(
                            t(if frame.wrapped {
                                "markdown.codeBlock.wrap.disable"
                            } else {
                                "markdown.codeBlock.wrap.enable"
                            }),
                            frame.wrapped,
                            false,
                            screen::action(&scope, {
                                let group = group.clone();
                                move |s| Display::toggle_code(s, &group, index)
                            }),
                        )
                        .key(format!("{group}-code-{index}-wrap"));
                        if diagram {
                            let search_hit =
                                search_terms.as_ref().is_some_and(|(terms, ranked)| {
                                    rune_theme_codenomad::timeline::search::Query {
                                        terms,
                                        ranked: *ranked,
                                        active: true,
                                        claimed: None,
                                    }
                                    .matches(frame.source)
                                });
                            let source_only = if search_hit {
                                search_overrides.get(&index).copied().unwrap_or(true)
                            } else {
                                diagram_sources.contains(&index)
                            };
                            let state = if !frame.open && !diagram_open {
                                mermaid::Fence::Closed
                            } else if streaming && !truncated {
                                // Text after an open fence (prose closing a quote) ends its last
                                // line. Markdown rewrites a container's whitespace (tabs after `>`),
                                // so only the visible characters are compared.
                                let last = frame.source.lines().last().unwrap_or_default();
                                fn visible(text: &str) -> impl Iterator<Item = char> + '_ {
                                    text.chars().rev().filter(|c| !c.is_whitespace())
                                }
                                let tail_is_last = visible(last)
                                    .zip(
                                        visible(&shown_tail)
                                            .map(Some)
                                            .chain(std::iter::repeat(None)),
                                    )
                                    .all(|(a, b)| b == Some(a));
                                mermaid::Fence::Streaming {
                                    line_ended: line_ended || !tail_is_last,
                                }
                            } else {
                                mermaid::Fence::Incomplete
                            };
                            return mermaid::frame(
                                state,
                                source_only,
                                frame.source,
                                format!("{group}-code-{index}"),
                                screen::action(&scope, move |s| {
                                    if search_hit {
                                        Display::set_diagram_search_override(
                                            s,
                                            search_id,
                                            &group,
                                            index,
                                            !source_only,
                                        );
                                    } else {
                                        Display::toggle_diagram_source(s, &group, index);
                                    }
                                }),
                                card,
                                wrap,
                                copy,
                            );
                        }
                        transcript::code_block_frame(frame.language, vec![wrap, copy], card)
                    },
                    move |card, frame| {
                        let copy = markdown::copy_button(
                            t("markdown.codeBlock.copy.label"),
                            screen::action_tx(&diff_scope, {
                                let source = frame.source.to_owned();
                                move |s, tx| {
                                    s.transcript_display.children.cancel_copy();
                                    tx.copy(source.as_str());
                                }
                            }),
                        )
                        .key(format!(
                            "{diff_group}-diff-{}-copy",
                            markdown::diff_block_index(frame.index)
                        ));
                        transcript::code_block_frame(
                            Some(t("toolCall.diff.label")),
                            vec![copy],
                            card,
                        )
                    },
                    &fallback_fn,
                    &image_search_fn,
                    image_lookup,
                    image_frame,
                    bare_resolver,
                )
            };
            markdown::hold_frame(memo_key, stamp, build)
        },
    )
}

pub(super) fn window(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    window_with_total_mode(s, key, parts, limit, None, false, render)
}

pub(super) fn window_with_total(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    total: Option<(usize, usize)>,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    window_with_total_mode(s, key, parts, limit, total, false, render)
}

pub(super) fn window_with_total_stable(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    total: Option<(usize, usize)>,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    window_with_total_mode(s, key, parts, limit, total, true, render)
}

fn window_with_total_mode(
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

fn measure_single_cached<'a>(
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

fn units(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
}

pub(super) fn exceeds_units(s: &str, limit: usize) -> bool {
    if s.len() <= limit {
        return false;
    }
    if s.len() > limit.saturating_mul(3) || s.is_ascii() {
        return true;
    }
    s.encode_utf16().nth(limit).is_some()
}

fn line_cut_floor(budget: usize) -> usize {
    // A preferred newline must be beyond the previous reveal's entire budget.
    budget - (budget / 10).min(STEP)
}

fn ascii_line_cut(s: &str, budget: usize) -> usize {
    let limit = budget.min(s.len());
    if limit == s.len() {
        return limit;
    }
    let min = line_cut_floor(budget);
    s.as_bytes()[min..limit]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(limit, |rel| min + rel + 1)
}

fn prefix_only(source: &str, budget: usize) -> &str {
    if source.len() <= budget {
        return source;
    }
    if source.is_ascii() {
        return &source[..ascii_line_cut(source, budget)];
    }
    let (bytes, _) = end(&[source], budget);
    &source[..bytes]
}

// Offsets match Solid's UTF-16 counts; Rust slicing always lands on UTF-8 boundaries.
fn end(parts: &[&str], budget: usize) -> (usize, usize) {
    let mut bytes = 0;
    let mut count = 0;
    let mut line = None;
    let min = line_cut_floor(budget);
    for c in parts.iter().flat_map(|s| s.chars()) {
        let next = count + c.len_utf16();
        if next > budget {
            return line.unwrap_or((bytes, count));
        }
        count = next;
        bytes += c.len_utf8();
        if c == '\n' && count > min {
            line = Some((bytes, count));
        }
    }
    (bytes, count)
}

fn end_pair(parts: &[&str], budget: usize, next_budget: usize) -> ((usize, usize), usize) {
    let min_first = line_cut_floor(budget);
    let min_next = line_cut_floor(next_budget);
    let mut bytes = 0;
    let mut count = 0;
    let mut first: Option<(usize, usize)> = None;
    let mut first_line = None;
    let mut next_line = None;
    for c in parts.iter().flat_map(|s| s.chars()) {
        let step = count + c.len_utf16();
        if first.is_none() && step > budget {
            first = Some(first_line.unwrap_or((bytes, count)));
        }
        if step > next_budget {
            return (
                first.unwrap_or_else(|| first_line.unwrap_or((bytes, count))),
                next_line.unwrap_or(count),
            );
        }
        count = step;
        bytes += c.len_utf8();
        if c == '\n' {
            if first.is_none() && count > min_first {
                first_line = Some((bytes, count));
            }
            if count > min_next {
                next_line = Some(count);
            }
        }
    }
    (first.unwrap_or((bytes, count)), count)
}

fn prefix_measured<'a>(
    parts: &[&'a str],
    budget: usize,
    total: usize,
) -> (Cow<'a, str>, usize, usize, usize) {
    let next_budget = budget.saturating_add(STEP);
    let ((bytes, count), next) = if total <= budget {
        ((parts.iter().map(|s| s.len()).sum(), total), total)
    } else if let [one] = parts
        && one.is_ascii()
    {
        let cut = ascii_line_cut(one, budget);
        let next = if total <= next_budget {
            total
        } else {
            ascii_line_cut(one, next_budget)
        };
        ((cut, cut), next)
    } else if total <= next_budget {
        (end(parts, budget), total)
    } else {
        end_pair(parts, budget, next_budget)
    };
    let shown = match parts {
        [one] => Cow::Borrowed(&one[..bytes]),
        _ => {
            let mut left = bytes;
            let mut shown = String::with_capacity(bytes);
            for part in parts {
                let take = left.min(part.len());
                shown.push_str(&part[..take]);
                left -= take;
                if left == 0 {
                    break;
                }
            }
            Cow::Owned(shown)
        }
    };
    (shown, count, total - count, next - count)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn prefix<'a>(parts: &[&'a str], budget: usize) -> (Cow<'a, str>, usize, usize, usize) {
        prefix_measured(parts, budget, parts.iter().map(|part| units(part)).sum())
    }
    #[test]
    fn utf16_windows_keep_line_cuts_and_count_the_next_step() {
        let (shown, width, hidden, more) = prefix(&["$ ", "🦀", "\n", "abc"], 3);
        assert_eq!((&*shown, width, hidden, more), ("$ ", 2, 6, 6));
        let line = format!("{}\n{}", "a".repeat(94), "b".repeat(600_000));
        let (_, width, hidden, more) = prefix(&[&line], 100);
        assert_eq!((width, hidden, more), (95, 600_000, 250_005));
    }

    #[test]
    fn markdown_diff_fence_exposes_copy_frame_and_square_code_blocks() {
        use rune::{Env, Runtime};
        const SOURCE: &str = "```diff\n-old\n+new\n```\n\n```rust\nlet x = 1;\n```\n";
        let s = crate::init();
        let mut rt = Runtime::new(
            s,
            |s, _| {
                crate::strings::with_locale("en", || {
                    prose_at(s, "example".into(), SOURCE, false, PROSE_LIMIT)
                })
            },
            (800.0, 500.0),
            Env::new(false, 1.0),
        );
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        rt.frame(0.016);
        let (x, y) = rt
            .find("example-diff-0-copy")
            .expect("markdown diff fence must expose a copy button via Markdown::diff_frame");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(clipboard.text().unwrap().trim_end(), "-old\n+new");
        // Code blocks must use square corners (radius == 0.0) per AGENTS.md and markdown.css.
        let code_block_has_rounded = rt
            .elements()
            .iter()
            .any(|el| el.rect[2] > 200.0 && el.rect[3] > 20.0 && el.radius > 0.0);
        assert!(
            !code_block_has_rounded,
            "markdown code/diff cards must have square corners (radius 0.0)"
        );
    }

    #[test]
    fn final_keyboard_reveal_focuses_content_even_when_unretained_tail_remains() {
        use rune::{Env, Key, Runtime};
        fn view(s: &State, _: &mut rune::Cx<State>) -> El {
            static SOURCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let source = SOURCE.get_or_init(|| "a".repeat(20_000));
            crate::strings::with_locale("en", || {
                window_with_total(
                    s,
                    "partial".into(),
                    &[source.as_str()],
                    10_000,
                    Some((source.len(), 100_000)),
                    |shown, _| text(shown),
                )
            })
        }
        let s = crate::init();
        let mut rt = Runtime::new(s, view, (800.0, 500.0), Env::new(false, 1.0));
        rt.frame(0.016);
        assert!(rt.find("reveal-partial").is_some());
        rt.update(|_, tx| tx.focus("reveal-partial", true));
        rt.frame(0.016);
        rt.update(|_, tx| assert_eq!(tx.focused(), Some("reveal-partial")));
        rt.key(Key::Enter.into());
        rt.frame(0.016);
        rt.frame(0.016);
        assert!(
            rt.find("reveal-partial").is_none(),
            "reveal button must disappear once all retained text is shown"
        );
        rt.update(|_, tx| {
            assert_eq!(
                tx.focused(),
                Some("partial-content"),
                "keyboard focus must move to content_key on final retained reveal even when unretained units remain"
            );
        });
    }

    #[test]
    fn fast_prefix_paths_match_reference_end_for_ascii_non_ascii_and_multipart() {
        // ASCII single part with newline inside [min, budget) and inside [min_next, next_budget)
        let ascii = format!(
            "{}\n{}\n{}\n{}",
            "a".repeat(94),
            "b".repeat(250_000),
            "c".repeat(10),
            "d".repeat(50_000)
        );
        let budget = 100;
        let next_budget = budget + STEP;
        assert_eq!(ascii_line_cut(&ascii, budget), end(&[&ascii], budget).0);
        assert_eq!(
            ascii_line_cut(&ascii, next_budget),
            end(&[&ascii], next_budget).0
        );
        assert_eq!(
            prefix_only(&ascii, budget),
            &ascii[..end(&[&ascii], budget).0]
        );
        let (shown, count, hidden, more) = prefix(&[&ascii], budget);
        let ref_first = end(&[&ascii], budget);
        let ref_next = end(&[&ascii], next_budget);
        assert_eq!(shown.as_ref(), &ascii[..ref_first.0]);
        assert_eq!(count, ref_first.1);
        assert_eq!(hidden, units(&ascii) - ref_first.1);
        assert_eq!(more, ref_next.1 - ref_first.1);

        // Non-ASCII where UTF-8 byte length > budget but UTF-16 unit length <= budget, with a newline > min.
        let cjk = format!("{}\n{}", "漢".repeat(92), "字".repeat(5));
        assert!(cjk.len() > budget && units(&cjk) <= budget);
        assert_eq!(prefix_only(&cjk, budget), cjk.as_str());

        // Non-ASCII multi-part exceeding next_budget: end_pair must match two independent end() calls.
        let p1 = format!("{}🦀\n{}", "é".repeat(91), "x".repeat(120_000));
        let p2 = format!("{}🦀\n{}", "y".repeat(129_950), "z".repeat(40_000));
        let parts = [p1.as_str(), p2.as_str()];
        let (pair_first, pair_next) = end_pair(&parts, budget, next_budget);
        assert_eq!(pair_first, end(&parts, budget));
        assert_eq!(pair_next, end(&parts, next_budget).1);
    }
}
