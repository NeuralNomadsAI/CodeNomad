use super::super::{actions::Display, links};
use super::{
    HIGHLIGHT_LIMIT, PROSE_LIMIT, STEP, TOOL_LIMIT, bounded_prose_matches,
    local_images::{self, Conversation},
    mermaid,
    slicing::prefix_only,
    text_window::{sample_bytes, window_with_total_mode},
};
use crate::{
    State, screen,
    strings::{locale, t},
};
use rune::El;
use rune_theme_codenomad::{markdown, transcript};

pub(in crate::chat) fn bounded_prose_highlights_for(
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

pub(in crate::chat) fn skill_prose_matches(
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

pub(in crate::chat) fn prose(
    s: &State,
    message: &str,
    key: String,
    source: &str,
    streaming: bool,
) -> El {
    prose_claimed(s, message, key, source, streaming, None, None)
}

pub(in crate::chat) fn prose_claimed(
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

pub(in crate::chat) fn prose_search(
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
pub(in crate::chat) fn prose_pane_search(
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

pub(in crate::chat) fn bounded_prose_matches_for(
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
pub(in crate::chat) fn prose_at(
    s: &State,
    key: String,
    source: &str,
    streaming: bool,
    limit: usize,
) -> El {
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
                        let index = frame.index;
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
                        .key(format!("{diff_group}-diff-{}-copy", frame.index));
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
                    Default::default(),
                )
            };
            markdown::hold_frame(memo_key, stamp, build)
        },
    )
}
