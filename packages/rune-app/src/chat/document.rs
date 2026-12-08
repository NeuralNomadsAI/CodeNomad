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

pub(super) use local_images::{
    Cache as LocalImagesCache, Conversation, ToolImageShadows, tool_image_paths,
};

pub(super) const PROSE_LIMIT: usize = 50_000;
pub(super) const TOOL_LIMIT: usize = 10_000;
pub(super) const HIGHLIGHT_LIMIT: usize = 100_000;
pub(super) const STEP: usize = 250_000;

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
    let (shown, _, _, _) = prefix_measured(&[source], budget, units(source));
    let truncated = shown.len() < source.len();
    let local = local_images::prepare(s, key, &shown, truncated, conversation);
    let fallback = local.fallback_label();
    let image_search = local.image_search_text();
    markdown::prose_has_match_with_images(&shown, truncated, query, &fallback, &image_search)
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
    let (shown, _, _, _) = prefix_measured(&[source], budget, units(source));
    let truncated = shown.len() < source.len();
    let local = local_images::prepare(s, key, &shown, truncated, conversation);
    let fallback = local.fallback_label();
    let image_search = local.image_search_text();
    markdown::prose_has_highlight_with_images(&shown, truncated, query, &fallback, &image_search)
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
    window(s, key, &[source], limit, |shown, units| {
        let truncated = shown.len() < source.len();
        let mut local = local_images::prepare(s, &group, shown, truncated, conversation);
        let claim_active =
            query.is_some_and(|q| q.active && q.claimed.is_none_or(|claimed| !claimed.get()));
        let prose_query = query.map(|q| rune_theme_codenomad::timeline::search::Query {
            active: claim_active,
            claimed: None,
            ..q
        });
        if claim_active
            && let Some(q) = query
            && let Some(claimed) = q.claimed
            && let Some(pq) = prose_query
            && markdown::prose_has_highlight_with_images(
                shown,
                truncated,
                pq,
                &local.fallback_label(),
                &local.image_search_text(),
            )
        {
            claimed.set(true);
        }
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
        let local_stamp = (local.sentinel_ready, std::mem::take(&mut local.stamp));
        let bare = links::bare_paths::prepare(s, &group, shown, streaming);
        let link_stamp = links::help_stamp(s);
        let throttled_stream = streaming && units > TOOL_LIMIT;
        let highlight_code = units
            <= if streaming {
                TOOL_LIMIT
            } else {
                HIGHLIGHT_LIMIT
            };
        let stamp = (
            (
                throttled_stream.then_some(version),
                streaming,
                truncated,
                highlight_code,
                steps,
                std::rc::Rc::as_ptr(&scope) as usize,
                active_locale,
                &link_stamp,
                bare.stamp,
            ),
            (
                &unwrapped,
                search_id,
                prose_query.map(|q| (q.terms, q.ranked, q.active)),
                query.filter(|q| q.active).map(|q| (q.terms, q.ranked)),
                &diagram_sources,
                &search_overrides,
                &local_stamp,
                (!throttled_stream).then_some(shown),
            ),
        );
        let build = || {
            let diagram_sources = diagram_sources.clone();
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
                        let search_hit = search_terms.as_ref().is_some_and(|(terms, ranked)| {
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
                        return mermaid::frame(
                            frame.open || diagram_open || streaming,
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
                    transcript::code_block_frame(Some(t("toolCall.diff.label")), vec![copy], card)
                },
                &fallback_fn,
                &image_search_fn,
                image_lookup,
                image_frame,
                bare_resolver,
            )
        };
        markdown::hold_frame(memo_key, stamp, build)
    })
}

pub(super) fn window(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    window_with_total(s, key, parts, limit, None, render)
}

pub(super) fn window_with_total(
    s: &State,
    key: String,
    parts: &[&str],
    limit: usize,
    total: Option<(usize, usize)>,
    render: impl FnOnce(&str, usize) -> El,
) -> El {
    let steps = s.transcript_display.steps(&key);
    let budget = limit.saturating_add(steps.saturating_mul(STEP));
    let retained = total.map_or_else(
        || parts.iter().map(|part| units(part)).sum(),
        |(retained, _)| retained,
    );
    let (shown, units, hidden, more) = prefix_measured(parts, budget, retained);
    let hidden = hidden.max(total.map_or(0, |(_, total)| total).saturating_sub(units));
    let content_key = format!("{key}-content");
    let mut body = col().full_width().separate(Space::Sm).child(
        render(&shown, units)
            .key(content_key.clone())
            .focusable(steps > 0 && hidden == 0)
            .tab_index(-1),
    );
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
        body = body.child(
            layout::action_row()
                .child(text(status).key(notice.clone()))
                .children((more > 0).then(|| {
                    layout::button_tx(
                        &label,
                        false,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            tx.keep_on_screen(&content_key);
                            if more == hidden && tx.by_keys() {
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

// Offsets match Solid's UTF-16 counts; Rust slicing always lands on UTF-8 boundaries.
fn end(parts: &[&str], budget: usize) -> (usize, usize) {
    let mut bytes = 0;
    let mut count = 0;
    let mut line = None;
    let min = budget - budget / 10;
    for c in parts.iter().flat_map(|s| s.chars()) {
        let next = count + c.len_utf16();
        if next > budget {
            break;
        }
        count = next;
        bytes += c.len_utf8();
        if c == '\n' && count > min {
            line = Some((bytes, count));
        }
    }
    line.unwrap_or((bytes, count))
}

fn prefix_measured<'a>(
    parts: &[&'a str],
    budget: usize,
    total: usize,
) -> (Cow<'a, str>, usize, usize, usize) {
    let (bytes, count) = if total <= budget {
        (parts.iter().map(|s| s.len()).sum(), total)
    } else {
        end(parts, budget)
    };
    let next_budget = budget.saturating_add(STEP);
    let next = if total <= next_budget {
        total
    } else {
        end(parts, next_budget).1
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
}
