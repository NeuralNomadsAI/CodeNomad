use super::{
    TranscriptRow,
    conversation::{preset_label, row_label},
    transcript_preset::{PRESETS, PRESETS_WITH_CUSTOM},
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
use std::{
    cell::Cell,
    collections::BTreeMap,
    rc::{Rc, Weak},
};

pub(crate) const TRIGGER: &str = "transcript-filters-trigger";

mod sweep;

#[derive(Default)]
pub(super) struct Filters {
    scope: Option<Weak<()>>,
    preset_open: Cell<bool>,
    last_visible: BTreeMap<TranscriptRow, &'static str>,
    sweep: sweep::Sweep,
}

impl Filters {
    pub(super) fn is_open(&self, scope: &Rc<()>) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|owner| owner.ptr_eq(&Rc::downgrade(scope)))
    }

    pub(super) fn close_preset_menu(&self) {
        self.preset_open.set(false);
    }

    pub(super) fn preset_is_open(&self, scope: &Rc<()>) -> bool {
        self.is_open(scope) && self.preset_open.get()
    }
}

pub(crate) fn available(_s: &State) -> bool {
    true
}

pub(crate) fn is_open(s: &State) -> bool {
    s.settings.transcript_filters.is_open(&s.input_scope) && available(s)
}

pub(crate) fn open(s: &mut State) {
    if !available(s) {
        return;
    }
    s.settings.transcript_filters = Filters {
        scope: Some(Rc::downgrade(&s.input_scope)),
        ..Filters::default()
    };
    s.settings
        .shared
        .borrow_mut()
        .revalidate_transcript_on_open();
}

pub(crate) fn close(s: &mut State) {
    s.settings.transcript_filters = Filters::default();
}

pub(crate) fn initial_focus_target(s: &State) -> &'static str {
    let prefs = s.settings.shared.borrow();
    if prefs.transcript_ready() {
        "filters-preset-trigger"
    } else if prefs.transcript_error().is_some() && prefs.can_retry() {
        "filters-retry"
    } else {
        "transcript-filters"
    }
}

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

pub(crate) fn dismiss_on_escape(s: &State, cx: &rune::Cx<State>, body: El) -> El {
    if !is_open(s) {
        return body;
    }
    let anchor = if cx.layout(TRIGGER).is_some() {
        TRIGGER
    } else {
        crate::shell::HEADER_MENU_TRIGGER
    };
    body.on_key_preview(move |s: &mut State, event, tx| {
        if !handle_escape(s, event, tx) {
            return false;
        }
        tx.focus(anchor, true);
        true
    })
}

pub(crate) fn handle_escape(s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    if event.key != rune::Key::Escape
        || event.mods != rune::Mods::default()
        || tx.key_repeat()
        || !is_open(s)
        || s.settings.transcript_filters.preset_open.get()
    {
        return false;
    }
    close(s);
    true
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

#[test]
#[cfg(test)]
fn message_content_is_a_named_non_modal_popover() {
    use rune::{Env, Runtime};

    let mut rt = Runtime::new(
        crate::init(),
        |s, cx| {
            let mut layers = Vec::new();
            crate::strings::with_locale("en", || {
                overlay(s, &mut layers, false, 0.0);
                let anchor = rune::row()
                    .child(trigger(s, false).unwrap())
                    .child(rune::el().remaining());
                let body = layout::with_overlays(
                    layout::with_overlays(
                        layout::button("Outside", false, |s: &mut State| {
                            s.draft.replace_text("clicked");
                        })
                        .full_width()
                        .full_height()
                        .key("outside"),
                        vec![anchor],
                    ),
                    layers,
                );
                dismiss_on_escape(s, cx, body)
            })
        },
        (960.0, 760.0),
        Env::new(false, 1.0),
    );
    rt.on_key = Some(crate::shell::keys);
    rt.frame(0.02);
    let click = |rt: &mut Runtime<State>, key| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    };
    click(&mut rt, TRIGGER);
    let tree = rt.accessibility_json().to_string();
    let label = catalogue::message("en", "transcriptFilters.title").unwrap();
    let description = catalogue::message("en", "transcriptFilters.description").unwrap();
    assert!(tree.contains(description));
    assert!(
        rt.elements()
            .iter()
            .any(|el| { el.role == "heading" && el.text.as_deref() == Some(label) })
    );
    assert!(tree.contains("Outside"), "background must stay accessible");
    click(&mut rt, "transcript-filters-title");
    assert!(is_open(&rt.state));
    assert!(
        rt.state.draft.text.is_empty(),
        "click must stay on the popover"
    );
    rt.update(|_, tx| layout::clear_focus(tx));
    let escape = rune::KeyEvent {
        key: rune::Key::Escape,
        mods: Default::default(),
    };
    rt.key(escape.clone());
    rt.key_up(escape);
    rt.frame(0.02);
    assert!(!is_open(&rt.state));
    click(&mut rt, TRIGGER);
    click(&mut rt, "outside");
    assert!(!is_open(&rt.state));
    assert_eq!(rt.state.draft.text, "clicked");
}

#[cfg(test)]
#[test]
fn the_popup_uses_the_active_occurrence_and_dismisses_on_escape() {
    use rune::{Env, Key, KeyEvent, Runtime};
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 760.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    fn open(rt: &mut Runtime<State>) {
        let (x, y) = rt.find(TRIGGER).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("transcript-filters").is_some());
        assert!(rt.find("filters-preset-trigger").is_some());
        let tree = rt.accessibility_json();
        fn find<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
            if node["key"] == key {
                return Some(node);
            }
            node["children"]
                .as_array()?
                .iter()
                .find_map(|child| find(child, key))
        }
        let preset = find(&tree, "filters-preset-trigger").unwrap();
        let expected_name =
            crate::strings::with_locale("en", || t("settings.behavior.expansionPresets.ariaLabel"));
        let expected = crate::strings::with_locale("en", || preset_label("balanced"));
        assert_eq!(preset["name"], expected_name);
        assert_eq!(preset["value"], expected);
    }
    open(&mut rt);
    assert!(
        rt.accessibility_json().to_string().contains("focused"),
        "opening while preferences are unavailable must still move focus into the popover"
    );
    let mut focused_key = None;
    rt.update(|_, tx| focused_key = tx.focused().map(str::to_owned));
    assert_eq!(
        focused_key.as_deref(),
        Some("transcript-filters"),
        "unavailable preferences must focus the popover container when preset trigger is disabled"
    );
    let escape = KeyEvent {
        key: Key::Escape,
        mods: Default::default(),
    };
    rt.key(escape.clone());
    rt.key_up(escape);
    rt.frame(0.02);
    assert!(rt.find("transcript-filters").is_none());
    open(&mut rt);
    // Attach an enabled backend + snapshot, genuinely open the preset dropdown via click,
    // then verify a failed config read closes it and recovery keeps it closed.
    rt.update(|s, _| {
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.fixture();
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap());
    });
    rt.frame(0.02);
    let (px, py) = rt.find("filters-preset-trigger").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert!(
        rt.state.settings.transcript_filters.preset_open.get(),
        "clicking enabled filters-preset-trigger must open the menu"
    );
    rt.update(|s, _| {
        s.settings
            .shared
            .borrow_mut()
            .fixture_config_read_failed(true);
    });
    rt.frame(0.02);
    assert!(!rt.state.settings.transcript_filters.preset_open.get());
    // Re-opening while a retryable config read error is active focuses the Retry button.
    rt.update(|s, _| close(s));
    rt.frame(0.02);
    open(&mut rt);
    let mut retry_focused = None;
    rt.update(|_, tx| retry_focused = tx.focused().map(str::to_owned));
    assert_eq!(
        retry_focused.as_deref(),
        Some("filters-retry"),
        "retryable load error must focus the Retry button on open"
    );
    rt.update(|s, _| {
        s.settings
            .shared
            .borrow_mut()
            .fixture_config_read_failed(false);
    });
    rt.frame(0.02);
    assert!(!rt.state.settings.transcript_filters.preset_open.get());
    let rows = [TranscriptRow::Thinking, TranscriptRow::Diagnostics];
    let visibility = rows.map(|row| format!("filters-{}/visibility", row.control_key()));
    let before = rt
        .state
        .settings
        .shared
        .borrow()
        .transcript_mode(rows[0], true);
    let on = before == "hidden";
    let (x, y) = rt.find(&visibility[0]).unwrap();
    let (end_x, end_y) = rt.find(&visibility[1]).unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_move(end_x, end_y);
    rt.frame(0.02);
    assert_eq!(
        rt.state
            .settings
            .shared
            .borrow()
            .transcript_mode(rows[0], true),
        before
    );
    rt.pointer_up(end_x, end_y);
    rt.frame(0.02);
    for row in rows {
        assert_eq!(
            rt.state.settings.shared.borrow().transcript_mode(row, true) != "hidden",
            on
        );
    }

    // Pressing Enter while the preset trigger has keyboard focus opens the preset menu.
    rt.update(|_, tx| tx.focus("filters-preset-trigger", true));
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Default::default(),
    };
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(0.02);
    assert!(
        rt.state.settings.transcript_filters.preset_open.get(),
        "pressing Enter on focused filters-preset-trigger must open the preset menu"
    );
    rt.update(|s, _| crate::chat::suspend(s));
    rt.frame(0.02);
    assert!(rt.find("transcript-filters").is_none());
}

#[cfg(test)]
#[test]
fn preset_exposes_accessible_value_and_escape_closes_list_before_popup() {
    use rune::{Env, Key, KeyEvent, Runtime};

    fn a11y_node<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| a11y_node(child, key))
    }

    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    {
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.fixture();
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap());
    }
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 760.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);

    let (x, y) = rt.find(TRIGGER).unwrap();
    let title = crate::strings::with_locale("en", || t("transcriptFilters.title"));
    assert_eq!(
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(TRIGGER))
            .and_then(|el| el.help),
        Some(title.to_owned()),
        "closed trigger must expose hover tooltip"
    );
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.find("transcript-filters").is_some());
    assert!(
        a11y_node(&rt.accessibility_json(), "filters-preset-trigger").unwrap()["states"]
            .to_string()
            .contains("focused"),
        "opening Message content popover from trigger must focus filters-preset-trigger"
    );
    let open_trigger = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(TRIGGER))
        .expect("open trigger");
    assert_eq!(open_trigger.label.as_deref(), Some(title));
    assert_eq!(
        open_trigger.help, None,
        "open trigger must omit hover tooltip while popover is open"
    );

    let expected_label =
        crate::strings::with_locale("en", || t("settings.behavior.expansionPresets.ariaLabel"));
    let balanced = crate::strings::with_locale("en", || preset_label("balanced"));
    let everything = crate::strings::with_locale("en", || preset_label("everything"));
    let custom = crate::strings::with_locale("en", || preset_label("custom"));

    // #1676: AccessKit and web mirror expose the clean label and current value separately.
    let assert_preset_a11y = |rt: &Runtime<State>, value: &str, open: bool| {
        let tree = rt.accessibility_json();
        let node = a11y_node(&tree, "filters-preset-trigger").expect("missing preset trigger");
        assert_eq!(node["role"], "combo-box");
        assert_eq!(node["name"], expected_label);
        assert_eq!(node["value"], value);
        let states = node["states"].to_string();
        assert!(
            states.contains(if open { "expanded" } else { "collapsed" }),
            "{states}"
        );

        let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        let combo = mirror
            .iter()
            .find(|item| item["t"] == expected_label && item["o"] == "combobox")
            .unwrap_or_else(|| panic!("missing combobox in web mirror: {mirror:?}"));
        assert_eq!(combo["v"], value);
        assert_eq!(combo["x"], open);
    };

    assert_preset_a11y(&rt, balanced, false);

    // Open the preset dropdown list, then verify Escape closes only the list before the popup.
    let (px, py) = rt.find("filters-preset-trigger").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert!(rt.state.settings.transcript_filters.preset_open.get());
    assert!(rt.find("filters-preset-content").is_some());
    assert_preset_a11y(&rt, balanced, true);

    let press_escape = |rt: &mut Runtime<State>| {
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        };
        rt.key(esc.clone());
        rt.key_up(esc);
        rt.frame(0.02);
    };

    // First Escape closes only the preset listbox and returns focus to the preset trigger.
    press_escape(&mut rt);
    assert!(!rt.state.settings.transcript_filters.preset_open.get());
    assert!(rt.find("filters-preset-content").is_none());
    assert!(
        rt.find("transcript-filters").is_some(),
        "first Escape must keep Message content popup open"
    );
    assert_preset_a11y(&rt, balanced, false);
    let after_list_esc = rt.accessibility_json();
    assert!(
        a11y_node(&after_list_esc, "filters-preset-trigger").unwrap()["states"]
            .to_string()
            .contains("focused"),
        "closing preset list with Escape must return focus to filters-preset-trigger"
    );

    // Selecting a preset updates the accessible value while keeping the popup open.
    let (px, py) = rt.find("filters-preset-trigger").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    let everything_option = rt
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some(everything))
        .expect("missing Everything preset option");
    let [ox, oy, ow, oh] = everything_option.rect;
    rt.pointer_down(ox + ow / 2.0, oy + oh / 2.0);
    rt.pointer_up(ox + ow / 2.0, oy + oh / 2.0);
    rt.frame(0.02);
    assert!(!rt.state.settings.transcript_filters.preset_open.get());
    assert!(rt.find("transcript-filters").is_some());
    assert_preset_a11y(&rt, everything, false);

    // A manual row change switches the accessible value to Custom without polluting the name.
    rt.update(|s, _| {
        s.settings
            .shared
            .borrow_mut()
            .set_transcript(Some(TranscriptRow::Diagnostics), "hidden");
    });
    rt.frame(0.02);
    assert_preset_a11y(&rt, custom, false);

    // Second Escape closes the Message content popup and returns focus to its trigger.
    press_escape(&mut rt);
    assert!(rt.find("transcript-filters").is_none());
    let after_popup_esc = rt.accessibility_json();
    assert!(
        a11y_node(&after_popup_esc, TRIGGER).unwrap()["states"]
            .to_string()
            .contains("focused"),
        "closing Message content popup with Escape must return focus to trigger"
    );

    // Opening via keyboard from the focused trigger immediately focuses filters-preset-trigger,
    // so Enter opens the preset list and consecutive Escapes unwind list then popup.
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Default::default(),
    };
    rt.key(enter.clone());
    rt.key_up(enter.clone());
    rt.frame(0.02);
    assert!(rt.find("transcript-filters").is_some());
    assert!(
        a11y_node(&rt.accessibility_json(), "filters-preset-trigger").unwrap()["states"]
            .to_string()
            .contains("focused"),
        "keyboard-opening Message content popover must focus filters-preset-trigger"
    );
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(0.02);
    assert!(rt.find("filters-preset-content").is_some());
    press_escape(&mut rt);
    assert!(rt.find("filters-preset-content").is_none());
    assert!(rt.find("transcript-filters").is_some());
    assert!(
        a11y_node(&rt.accessibility_json(), "filters-preset-trigger").unwrap()["states"]
            .to_string()
            .contains("focused")
    );
    press_escape(&mut rt);
    assert!(rt.find("transcript-filters").is_none());
    assert!(
        a11y_node(&rt.accessibility_json(), TRIGGER).unwrap()["states"]
            .to_string()
            .contains("focused")
    );
}

#[cfg(test)]
#[test]
fn custom_preset_kept_in_popup_and_settings_across_reload_and_replacement() {
    use rune::{Env, Runtime};

    fn option_labels(rt: &Runtime<State>) -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|el| el.role == "option")
            .filter_map(|el| el.label)
            .collect()
    }

    fn click_settings_preset(
        shared: &Rc<std::cell::RefCell<super::Preferences>>,
        locale_code: &'static str,
        label: &str,
    ) {
        struct SettingsHarness {
            shared: Rc<std::cell::RefCell<super::Preferences>>,
            locale_code: &'static str,
        }
        let mut rt = Runtime::new(
            SettingsHarness {
                shared: Rc::clone(shared),
                locale_code,
            },
            |h, _| {
                let prefs = h.shared.borrow();
                crate::strings::with_locale(h.locale_code, || {
                    let mut layers = Vec::new();
                    let body = super::conversation::content(
                        &prefs,
                        None,
                        5,
                        &mut layers,
                        |_: &mut SettingsHarness, _| {},
                        |h: &mut SettingsHarness, row, mode| {
                            h.shared.borrow_mut().set_transcript(row, mode);
                        },
                    );
                    layout::with_overlays(body, layers)
                })
            },
            (960.0, 760.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.02);
        let button = rt
            .elements()
            .into_iter()
            .find(|el| el.role == "button" && el.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("missing Settings -> Chat preset button {label}"));
        let [bx, by, bw, bh] = button.rect;
        rt.pointer_down(bx + bw / 2.0, by + bh / 2.0);
        rt.pointer_up(bx + bw / 2.0, by + bh / 2.0);
        rt.frame(0.02);
    }

    fn settings_preset_labels(
        shared: &Rc<std::cell::RefCell<super::Preferences>>,
        locale_code: &'static str,
    ) -> Vec<String> {
        struct SettingsHarness {
            shared: Rc<std::cell::RefCell<super::Preferences>>,
            locale_code: &'static str,
        }
        let mut rt = Runtime::new(
            SettingsHarness {
                shared: Rc::clone(shared),
                locale_code,
            },
            |h, _| {
                let prefs = h.shared.borrow();
                crate::strings::with_locale(h.locale_code, || {
                    let mut layers = Vec::new();
                    let body = super::conversation::content(
                        &prefs,
                        None,
                        5,
                        &mut layers,
                        |_: &mut SettingsHarness, _| {},
                        |_: &mut SettingsHarness, _, _| {},
                    );
                    layout::with_overlays(body, layers)
                })
            },
            (960.0, 760.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.02);
        (0..5)
            .filter_map(|index| {
                let key = format!("transcript-preset-{index}");
                rt.elements()
                    .into_iter()
                    .find(|el| el.key.as_deref() == Some(key.as_str()))
                    .and_then(|el| el.label)
            })
            .collect()
    }

    fn row_modes(prefs: &super::Preferences) -> Vec<&'static str> {
        TranscriptRow::all()
            .map(|row| prefs.transcript_mode(row, true))
            .collect()
    }

    let make_runtime = |transcript_settings: Option<serde_json::Value>,
                        locale_code: &'static str| {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        {
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.fixture();
            prefs.fixture_locale(locale_code);
            if let Some(settings) = transcript_settings {
                prefs.fixture_transcript(settings);
            }
            prefs.backend =
                Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap());
        }
        let view_fn: fn(&State, &mut rune::Cx<State>) -> El = match locale_code {
            "fr" => |s, cx| crate::strings::with_locale("fr", || crate::view(s, cx)),
            _ => |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        };
        let mut rt = Runtime::new(s, view_fn, (960.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.02);
        rt
    };

    let open_popup_and_menu = |rt: &mut Runtime<State>| {
        if !is_open(&rt.state) {
            let (x, y) = rt.find(TRIGGER).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
        }
        if !rt.state.settings.transcript_filters.preset_open.get() {
            let (px, py) = rt.find("filters-preset-trigger").unwrap();
            rt.pointer_down(px, py);
            rt.pointer_up(px, py);
            rt.frame(0.02);
        }
    };

    let choose_option = |rt: &mut Runtime<State>, label: &str| {
        let option = rt
            .elements()
            .into_iter()
            .find(|el| el.role == "option" && el.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("missing preset option {label}"));
        let [ox, oy, ow, oh] = option.rect;
        rt.pointer_down(ox + ow / 2.0, oy + oh / 2.0);
        rt.pointer_up(ox + ow / 2.0, oy + oh / 2.0);
        rt.frame(0.02);
    };

    // 1. Fresh Balanced has no Custom choice in either the popup or Settings -> Chat.
    let mut rt = make_runtime(None, "en");
    open_popup_and_menu(&mut rt);
    assert_eq!(
        option_labels(&rt),
        vec!["Nothing", "Minimal", "Balanced", "Everything"]
    );
    assert_eq!(
        settings_preset_labels(&rt.state.settings.shared, "en"),
        vec!["Nothing", "Minimal", "Balanced", "Everything"]
    );

    // 2. Customize Shell and Input -> Custom appears in both surfaces.
    rt.update(|s, _| {
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.set_transcript(Some(TranscriptRow::Tool("bash")), "collapsed");
        prefs.set_transcript(Some(TranscriptRow::Inputs), "hidden");
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "custom"
    );
    let custom_modes = row_modes(&rt.state.settings.shared.borrow());
    assert_eq!(
        option_labels(&rt),
        vec!["Nothing", "Minimal", "Balanced", "Everything", "Custom"]
    );
    assert_eq!(
        settings_preset_labels(&rt.state.settings.shared, "en"),
        vec!["Nothing", "Minimal", "Balanced", "Everything", "Custom"]
    );

    // 3. Choose Balanced from the open popup menu -> rows change, Custom stays offered without flicker.
    choose_option(&mut rt, "Balanced");
    assert_eq!(
        rt.state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "balanced"
    );
    assert_ne!(row_modes(&rt.state.settings.shared.borrow()), custom_modes);
    open_popup_and_menu(&mut rt);
    assert_eq!(
        option_labels(&rt),
        vec!["Nothing", "Minimal", "Balanced", "Everything", "Custom"]
    );

    // 4. Simulate reload/restart from persisted Balanced + transcriptCustomPreset settings.
    let mut persisted_custom = super::transcript_preset::patch("balanced");
    persisted_custom["toolCallExpansionDefaults"]["preset"] = serde_json::json!("custom");
    persisted_custom["toolCallExpansionDefaults"]["tools"]["bash"] = serde_json::json!("collapsed");
    persisted_custom["toolInputsVisibility"] = serde_json::json!("hidden");
    let mut persisted_balanced = super::transcript_preset::patch("balanced");
    persisted_balanced["transcriptCustomPreset"] = persisted_custom;

    let mut reloaded = make_runtime(Some(persisted_balanced.clone()), "en");
    open_popup_and_menu(&mut reloaded);
    assert_eq!(
        reloaded
            .state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "balanced"
    );
    assert_eq!(
        option_labels(&reloaded),
        vec!["Nothing", "Minimal", "Balanced", "Everything", "Custom"]
    );
    assert_eq!(
        settings_preset_labels(&reloaded.state.settings.shared, "en"),
        vec!["Nothing", "Minimal", "Balanced", "Everything", "Custom"]
    );

    // Selecting Custom from the open list keeps the popup open and restores the exact Custom rows.
    choose_option(&mut reloaded, "Custom");
    assert!(reloaded.find("transcript-filters").is_some());
    assert_eq!(
        reloaded
            .state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "custom"
    );
    assert_eq!(
        row_modes(&reloaded.state.settings.shared.borrow()),
        custom_modes
    );

    // 5. Modify into a newer Custom state, switch to Minimal from Settings -> Chat, then restore
    //    Custom from Settings -> Chat and verify the popup reflects the newer Custom rows.
    reloaded.update(|s, _| {
        s.settings
            .shared
            .borrow_mut()
            .set_transcript(Some(TranscriptRow::Inputs), "expanded");
    });
    reloaded.frame(0.02);
    let newer_modes = row_modes(&reloaded.state.settings.shared.borrow());
    assert_ne!(newer_modes, custom_modes);
    click_settings_preset(&reloaded.state.settings.shared, "en", "Minimal");
    reloaded.frame(0.02);
    assert_eq!(
        reloaded
            .state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "minimal"
    );
    click_settings_preset(&reloaded.state.settings.shared, "en", "Custom");
    reloaded.frame(0.02);
    assert_eq!(
        reloaded
            .state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "custom"
    );
    assert_eq!(
        row_modes(&reloaded.state.settings.shared.borrow()),
        newer_modes
    );

    // 6. French locale renders localized labels including Custom in both surfaces.
    let mut fr = make_runtime(Some(persisted_balanced), "fr");
    open_popup_and_menu(&mut fr);
    assert_eq!(
        option_labels(&fr),
        vec!["Rien", "Minimal", "Équilibré", "Tout", "Personnalisé"]
    );
    assert_eq!(
        settings_preset_labels(&fr.state.settings.shared, "fr"),
        vec!["Rien", "Minimal", "Équilibré", "Tout", "Personnalisé"]
    );
}
