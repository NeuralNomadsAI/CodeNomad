use super::super::transcript_preset::{PRESETS, PRESETS_WITH_CUSTOM, preset_label, row_label};
use super::{
    TRIGGER, TranscriptRow, available, close, initial_focus_target, is_open, open, sweep, timeline,
};
use crate::{
    State, screen,
    strings::{locale, t},
};
use rune::{El, col};
use rune_theme_codenomad::{
    catalogue,
    layout::{self, Layout},
    shell::transcript_filters::{self as theme, RowIcon},
    toggle_sweep::Timing,
};
use std::rc::Rc;

pub(crate) fn trigger(s: &State, touch: bool) -> Option<El> {
    if !available(s) {
        return None;
    }
    let open_now = is_open(s);
    let label = t("transcriptFilters.title");
    Some(
        theme::trigger(
            label,
            open_now,
            touch,
            screen::action_tx(&s.input_scope, move |s, tx| {
                if is_open(s) {
                    close(s);
                } else {
                    open(s);
                    tx.focus_when_shown(
                        initial_focus_target(s),
                        tx.focus_visible() || tx.by_keys(),
                    );
                }
            }),
        )
        .key(TRIGGER),
    )
}

pub(crate) fn overlay(s: &State, overlay: &mut Vec<El>, touch: bool, max_width: f32) {
    overlay_anchored(s, overlay, touch, max_width, TRIGGER, None);
}

pub(crate) fn overlay_anchored(
    s: &State,
    overlay: &mut Vec<El>,
    touch: bool,
    max_width: f32,
    anchor: &str,
    bounds: Option<&str>,
) {
    if !is_open(s) {
        return;
    }
    let scope = Rc::downgrade(&s.input_scope);
    let filters = &s.settings.transcript_filters;
    let label = t("transcriptFilters.title");
    let popup_width = theme::clamped_width(max_width);
    let prefs = s.settings.shared.borrow();
    let mut selects = Vec::new();
    let disabled = !prefs.transcript_ready();
    if disabled {
        filters.preset_open.set(false);
    }
    let show_custom = prefs.transcript_custom_available();
    let presets: &'static [&'static str] = if show_custom {
        &PRESETS_WITH_CUSTOM
    } else {
        &PRESETS
    };
    let labels: Vec<&'static str> = presets.iter().copied().map(preset_label).collect();
    let preset_open = filters.preset_open.get();
    let current = preset_label(prefs.transcript_preset_display());
    let preset = theme::preset_picker(
        "filters-preset",
        t("settings.behavior.expansionPresets.ariaLabel"),
        &labels,
        popup_width,
    )
    .current(Some(current))
    .disabled(disabled)
    .open(preset_open)
    .on_toggle(screen::action(&s.input_scope, move |s| {
        s.settings.transcript_filters.preset_open.set(!preset_open);
    }))
    .on_close(screen::action(&s.input_scope, |s| {
        s.settings.transcript_filters.preset_open.set(false);
    }))
    .on_choose(move |s: &mut State, label, _| {
        s.settings.transcript_filters.preset_open.set(false);
        if let Some(i) = labels.iter().position(|option| *option == label) {
            let chosen = presets[i];
            let mut prefs = s.settings.shared.borrow_mut();
            if chosen != prefs.transcript_preset_display()
                && (chosen != "custom" || prefs.transcript_has_saved_custom())
            {
                prefs.set_transcript(None, chosen);
            }
        }
    });
    let key_scope = scope.clone();
    let top = col()
        .full_width()
        .on_key(move |s: &mut State, event, tx| {
            if !key_scope.ptr_eq(&Rc::downgrade(&s.input_scope))
                || disabled
                || preset_open
                || event.mods != rune::Mods::default()
                || event.key != rune::Key::Enter
                || tx.key_repeat()
            {
                return false;
            }
            if tx.focused() != Some("filters-preset-trigger") {
                return false;
            }
            s.settings.transcript_filters.preset_open.set(true);
            true
        })
        .children(prefs.transcript_error().map(|error| {
            theme::load_error(
                t(error),
                layout::button(
                    t("sessionList.loadError.retry"),
                    !prefs.can_retry(),
                    |s: &mut State| s.settings.shared.borrow_mut().retry_transcript(),
                )
                .key("filters-retry"),
            )
        }))
        .child(theme::preset_section(theme::build_preset_picker(
            preset,
            &mut selects,
        )));
    let all_rows: Vec<_> = TranscriptRow::all().collect();
    let total_rows = all_rows.len();
    let rows = col()
        .full_width()
        .children(all_rows.into_iter().enumerate().map(|(index, row)| {
            let title = row_label(row);
            let mode = sweep::mode(
                &filters.sweep,
                row,
                prefs.transcript_mode(row, true),
                filters.last_visible.get(&row).copied(),
            );
            let visible = mode != "hidden";
            let expanded = mode == "expanded";
            let visibility_name = if row == TranscriptRow::Groups {
                t(if visible {
                    "transcriptFilters.toolGroups.disable"
                } else {
                    "transcriptFilters.toolGroups.enable"
                })
                .to_owned()
            } else {
                action_name(
                    if visible {
                        "transcriptFilters.hide"
                    } else {
                        "transcriptFilters.show"
                    },
                    title,
                )
            };
            let expansion_name = action_name(
                if expanded {
                    "transcriptFilters.collapse"
                } else {
                    "transcriptFilters.expand"
                },
                title,
            );
            let timeline = row.timeline_key().map(|key| {
                let saved_on = filters
                    .timeline_sweep
                    .preview(&key)
                    .unwrap_or_else(|| prefs.timeline_visible(key, true));
                let available = visible && prefs.show_timeline();
                let timeline_name = action_name(
                    if saved_on {
                        "transcriptFilters.hideTimeline"
                    } else {
                        "transcriptFilters.showTimeline"
                    },
                    title,
                );
                let button = theme::timeline_toggle(
                    &timeline_name,
                    saved_on,
                    disabled || !available,
                    t("commands.common.disabled"),
                    screen::action_tx(&s.input_scope, move |s, _| {
                        timeline::click(s, key);
                    }),
                );
                if touch || disabled || !available {
                    button
                } else {
                    let scope = s.input_scope.clone();
                    filters.timeline_sweep.control(
                        button,
                        "timeline",
                        key,
                        saved_on,
                        Timing::OnRelease,
                        screen::action_tx(&s.input_scope, move |s, _| {
                            timeline::click(s, key);
                        }),
                        move |s: &mut State, controls, on, _| {
                            if s.current_scope(&scope)
                                && s.settings.transcript_filters.is_open(&scope)
                            {
                                timeline::apply(s, controls, on);
                            }
                        },
                    )
                }
            });
            theme::filter_row(
                row_icon(row),
                title,
                (
                    &visibility_name,
                    visible,
                    screen::action_tx(&s.input_scope, move |s, _| {
                        sweep::click(s, row, false);
                    }),
                ),
                (
                    &expansion_name,
                    expanded,
                    screen::action_tx(&s.input_scope, move |s, _| {
                        sweep::click(s, row, true);
                    }),
                ),
                timeline,
                disabled,
                t("commands.common.disabled"),
                index + 1 == total_rows,
                |button, expansion| {
                    if touch || disabled || expansion && !visible {
                        button
                    } else {
                        let scope = s.input_scope.clone();
                        filters.sweep.control(
                            button,
                            if expansion { "expansion" } else { "visibility" },
                            (row, expansion),
                            if expansion { expanded } else { visible },
                            Timing::OnRelease,
                            screen::action_tx(&s.input_scope, move |s, _| {
                                sweep::click(s, row, expansion);
                            }),
                            move |s: &mut State, controls, on, _| {
                                if s.current_scope(&scope)
                                    && s.settings.transcript_filters.is_open(&scope)
                                {
                                    sweep::apply(s, controls, on);
                                }
                            },
                        )
                    }
                },
            )
            .key(format!("filters-{}", row.control_key()))
        }));
    overlay.push(theme::popup(
        anchor,
        bounds,
        label,
        t("transcriptFilters.description"),
        top,
        rows,
        popup_width,
        s.window_size[1],
        screen::action_tx(&s.input_scope, |s, _| close(s)),
    ));
    overlay.extend(selects);
}

fn row_icon(row: TranscriptRow) -> RowIcon {
    match row {
        TranscriptRow::Thinking
        | TranscriptRow::ThinkingVisible
        | TranscriptRow::ThinkingDefault => RowIcon::Thinking,
        TranscriptRow::Diagnostics => RowIcon::Diagnostics,
        TranscriptRow::Inputs => RowIcon::Inputs,
        TranscriptRow::Usage | TranscriptRow::UsageVisible | TranscriptRow::UsageDefault => {
            RowIcon::Usage
        }
        TranscriptRow::System => RowIcon::System,
        TranscriptRow::Groups => RowIcon::Groups,
        TranscriptRow::Tool("bash") => RowIcon::Bash,
        TranscriptRow::Tool("read") => RowIcon::Read,
        TranscriptRow::Tool("write") => RowIcon::Write,
        TranscriptRow::Tool("edit") => RowIcon::Edit,
        TranscriptRow::Tool("patch") => RowIcon::Patch,
        TranscriptRow::Tool("webfetch" | "websearch") => RowIcon::Web,
        TranscriptRow::Tool("glob" | "grep") => RowIcon::Search,
        TranscriptRow::Tool("task") => RowIcon::Task,
        TranscriptRow::Tool("execute") => RowIcon::Code,
        TranscriptRow::Tool("skill") => RowIcon::Skill,
        TranscriptRow::Tool("question") => RowIcon::Question,
        TranscriptRow::Tool("invalid") => RowIcon::Invalid,
        TranscriptRow::Tool(_) => RowIcon::Other,
    }
}

fn action_name(key: &str, name: &str) -> String {
    catalogue::format(locale(), key, &[("name", name)])
}
