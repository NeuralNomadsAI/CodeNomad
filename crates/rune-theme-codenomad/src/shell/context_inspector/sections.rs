use super::{
    BREAKDOWN_INFO_KEY, BreakdownView, CacheCompactionView, STEPS_DELTA_CHART_KEY,
    STEPS_PROMPT_CHART_KEY, StepsView, WindowSummaryView,
};
use crate::{
    Space, TextRole,
    button::ControlSize,
    card::{Card, CardBorder, CardPadding},
    chip::{Chip, ChipTone},
    feedback::{Feedback, FeedbackTone},
    info_trigger, kit,
    layout::Layout,
    section_header::{HeaderScale, SectionHeader},
    tokens,
    usage::numbers::{compact, exact},
};
use rune::{Direction, El, col, row, spacer, text};
use rune_kit::{BarChart, DescriptionList, DescriptionListLayout, LineChart, Progress};

const HORIZONTAL_LABEL_WIDTH: f32 = 148.0;
const WINDOW_PROGRESS_HEIGHT: f32 = 6.0;
const BUCKET_PROGRESS_HEIGHT: f32 = 4.0;
const PROMPT_CHART_HEIGHT: f32 = 110.0;
const DELTA_CHART_HEIGHT: f32 = 96.0;

fn format_chart_tokens(locale: &'static str, value: f32) -> String {
    if !value.is_finite() || value <= 0.0 {
        return exact(locale, 0);
    }
    compact(locale, value.round() as u64)
}

fn format_chart_signed_delta(locale: &'static str, value: f32) -> String {
    if !value.is_finite() {
        return "–".to_owned();
    }
    let rounded = value.round();
    if rounded == 0.0 {
        return exact(locale, 0);
    }
    let abs_tokens = rounded.abs() as u64;
    let formatted = compact(locale, abs_tokens);
    if rounded > 0.0 {
        format!("+{formatted}")
    } else {
        format!("-{formatted}")
    }
}

fn section_card(key: &str, children: impl IntoIterator<Item = El>, dark: bool) -> El {
    Card::secondary()
        .key(key)
        .frame_border(CardBorder::Subtle)
        .pad_style(CardPadding::Panel)
        .separate(Space::Sm)
        .children(children)
        .build_for(dark)
}

fn build_description_list(
    key: &str,
    label: &str,
    rows: Vec<(&str, String)>,
    narrow: bool,
    dark: bool,
) -> El {
    let k = kit(dark);
    let mut list = DescriptionList::new()
        .key(key)
        .label(label)
        .control_size(ControlSize::Small)
        .layout(if narrow {
            DescriptionListLayout::Stacked
        } else {
            DescriptionListLayout::Horizontal
        })
        .dividers(true);
    if !narrow {
        list = list.label_width(HORIZONTAL_LABEL_WIDTH);
    }
    for (term, value) in rows {
        list = list.item(term, value);
    }
    list.build(&k)
}

pub(super) fn render_window_section(window: WindowSummaryView<'_>, narrow: bool, dark: bool) -> El {
    let t = tokens(dark);
    let k = kit(dark);
    let mut header = SectionHeader::new(window.section_title).scale(HeaderScale::Compact);
    if let Some(vt) = window.progress_value_text.as_deref() {
        header = header.trailing(
            Chip::new(vt)
                .key("context-inspector-window-ratio")
                .tone(ChipTone::InsetBordered)
                .build(),
        );
    }
    let mut items = vec![header.build_for(dark)];
    if let Some(ratio) = window.ratio {
        let clamped = ratio.clamp(0.0, 1.0);
        let color = if clamped >= 0.8 {
            t.color("status-error")
        } else if clamped >= 0.6 {
            t.color("status-warning")
        } else {
            t.color("status-success")
        };
        let mut progress = Progress::new(Some(clamped))
            .height(WINDOW_PROGRESS_HEIGHT)
            .color(color)
            .track_color(t.color("surface-inset"));
        if let Some(vt) = window.progress_value_text.as_deref() {
            progress = progress.value_text(vt);
        }
        items.push(
            progress
                .build(&k)
                .key("context-inspector-window-progress")
                .label(window.progress_label),
        );
    }
    items.push(build_description_list(
        "context-inspector-window-list",
        window.section_title,
        window.rows,
        narrow,
        dark,
    ));
    section_card("context-inspector-window-section", items, dark)
}

pub(super) fn render_breakdown_section<S: 'static>(
    breakdown: BreakdownView<'_>,
    on_toggle_info: Box<dyn Fn(&mut S)>,
    dark: bool,
) -> El {
    let t = tokens(dark);
    let k = kit(dark);
    let info_btn = info_trigger::tip(
        breakdown.info_label,
        breakdown.info_tip,
        breakdown.info_open,
        move |s: &mut S| on_toggle_info(s),
    )
    .key(BREAKDOWN_INFO_KEY);

    let header = SectionHeader::new(breakdown.section_title)
        .scale(HeaderScale::Compact)
        .inline_after_title(info_btn)
        .trailing(
            Chip::new(breakdown.estimated_total_chip)
                .key("context-inspector-estimated-total")
                .tone(ChipTone::InsetBordered)
                .build(),
        )
        .build_for(dark);

    let mut items = vec![header];
    if breakdown.buckets.is_empty() {
        items.push(
            Feedback::inline(FeedbackTone::Neutral, breakdown.empty_label)
                .key("context-inspector-breakdown-empty")
                .build_for(dark),
        );
    } else {
        let total = breakdown.buckets.len();
        let mut list = col()
            .key("context-inspector-buckets")
            .role("list")
            .label(breakdown.section_title)
            .full_width()
            .separate(Space::Sm);
        for (idx, bucket) in breakdown.buckets.into_iter().enumerate() {
            let mut label_el = text(bucket.label.as_str())
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .truncate()
                .min_w(0.0)
                .shrink();
            if bucket.literal_label {
                label_el = label_el.literal_direction();
            }
            let value_display = match &bucket.share_label {
                Some(share) => format!("{} ({share})", bucket.tokens_label),
                None => bucket.tokens_label.clone(),
            };
            let top = row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .separate(Space::Xs)
                .child(label_el)
                .child(crate::chip::metadata(&bucket.count_label))
                .child(spacer())
                .child(
                    text(value_display.as_str())
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary"))
                        .single_line(),
                );
            let mut entry = col()
                .key(format!("context-inspector-bucket-{idx}"))
                .role("listitem")
                .label(format!(
                    "{}: {}, {}",
                    bucket.label, bucket.count_label, value_display
                ))
                .position_in_set(idx + 1, total)
                .full_width()
                .separate(Space::Xxs)
                .child(top);
            if let Some(share) = bucket.share {
                let mut bar = Progress::new(Some(share.clamp(0.0, 1.0)))
                    .height(BUCKET_PROGRESS_HEIGHT)
                    .color(t.color("accent-primary"))
                    .track_color(t.color("surface-inset"));
                if let Some(share_text) = bucket.share_label.as_deref() {
                    bar = bar.value_text(share_text);
                }
                entry = entry.child(bar.build(&k).a11y_hidden());
            }
            list = list.child(entry);
        }
        items.push(list);
    }
    section_card("context-inspector-breakdown-section", items, dark)
}

pub(super) fn render_cache_compaction_section(
    cache: CacheCompactionView<'_>,
    narrow: bool,
    dark: bool,
) -> El {
    let tone = if cache.compacted {
        ChipTone::Compacting
    } else {
        ChipTone::Metadata
    };
    let header = SectionHeader::new(cache.section_title)
        .scale(HeaderScale::Compact)
        .trailing(
            Chip::new(cache.compaction_badge)
                .key("context-inspector-compaction-badge")
                .tone(tone)
                .build(),
        )
        .build_for(dark);
    let list = build_description_list(
        "context-inspector-cache-list",
        cache.section_title,
        cache.rows,
        narrow,
        dark,
    );
    section_card("context-inspector-cache-section", [header, list], dark)
}

pub(super) fn render_steps_section<S: 'static>(
    steps: StepsView<'_>,
    on_hover_prompt: Box<dyn Fn(&mut S, Option<usize>)>,
    on_hover_delta: Box<dyn Fn(&mut S, Option<usize>)>,
    narrow: bool,
    dark: bool,
) -> El {
    let t = tokens(dark);
    let k = kit(dark);
    let mut header = SectionHeader::new(steps.section_title)
        .scale(HeaderScale::Compact)
        .maybe_status(steps.tail_note.as_deref());
    if let Some(latest) = steps.latest_summary {
        header = header.trailing(
            Chip::new(latest)
                .key("context-inspector-steps-latest")
                .tone(ChipTone::InsetBordered)
                .build(),
        );
    }

    let mut items = vec![header.build_for(dark)];
    if steps.points.is_empty() {
        items.push(
            Feedback::inline(FeedbackTone::Neutral, steps.empty_label)
                .key("context-inspector-steps-empty")
                .build_for(dark),
        );
    } else {
        let max_x_labels = if narrow { 4 } else { 8 };
        let labels: Vec<String> = steps.points.iter().map(|p| p.label.clone()).collect();
        let prompt_values: Vec<f32> = steps.points.iter().map(|p| p.prompt).collect();

        let prompt_locale = steps.locale;
        let prompt_chart = LineChart::new(STEPS_PROMPT_CHART_KEY)
            .label(steps.prompt_series_label)
            .labels(labels.clone())
            .series(steps.prompt_series_label, prompt_values)
            .height(PROMPT_CHART_HEIGHT)
            .max_x_labels(max_x_labels)
            .format(move |v| format_chart_tokens(prompt_locale, v))
            .hovered(steps.hovered_prompt)
            .on_hover(move |s: &mut S, i| on_hover_prompt(s, i))
            .build(&k)
            .dir(Direction::Ltr);

        let delta_locale = steps.locale;
        let delta_chart = if steps.points.len() <= max_x_labels {
            let delta_bars: Vec<(String, f32)> = steps
                .points
                .iter()
                .map(|p| (p.label.clone(), p.delta))
                .collect();
            BarChart::new(STEPS_DELTA_CHART_KEY)
                .label(steps.delta_series_label)
                .bars(delta_bars)
                .height(DELTA_CHART_HEIGHT)
                .format(move |v| format_chart_signed_delta(delta_locale, v))
                .hovered(steps.hovered_delta)
                .on_hover(move |s: &mut S, i| on_hover_delta(s, i))
                .build(&k)
                .dir(Direction::Ltr)
        } else {
            let delta_values: Vec<f32> = steps.points.iter().map(|p| p.delta).collect();
            LineChart::new(STEPS_DELTA_CHART_KEY)
                .label(steps.delta_series_label)
                .labels(labels)
                .series(steps.delta_series_label, delta_values)
                .height(DELTA_CHART_HEIGHT)
                .max_x_labels(max_x_labels)
                .format(move |v| format_chart_signed_delta(delta_locale, v))
                .hovered(steps.hovered_delta)
                .on_hover(move |s: &mut S, i| on_hover_delta(s, i))
                .build(&k)
                .dir(Direction::Ltr)
        };

        items.push(
            col()
                .full_width()
                .separate(Space::Xs)
                .child(
                    text(steps.prompt_series_label)
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary")),
                )
                .child(prompt_chart),
        );
        items.push(
            col()
                .full_width()
                .separate(Space::Xs)
                .child(
                    text(steps.delta_series_label)
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary")),
                )
                .child(delta_chart),
        );
    }
    section_card("context-inspector-steps-section", items, dark)
}
