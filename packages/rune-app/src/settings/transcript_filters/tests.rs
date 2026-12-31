use super::super::transcript_preset::preset_label;
use super::{TRIGGER, TranscriptRow, close, dismiss_on_escape, is_open, overlay, trigger};
use crate::{State, strings::t, test_ui::find_node};
use rune::El;
use rune_theme_codenomad::{
    catalogue,
    layout::{self, Layout},
};

#[test]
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
                dismiss_on_escape(s, cx, body, crate::shell::HEADER_MENU_TRIGGER)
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
        let preset = find_node(&tree, "filters-preset-trigger").unwrap();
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

#[test]
fn preset_exposes_accessible_value_and_escape_closes_list_before_popup() {
    use rune::{Env, Key, KeyEvent, Runtime};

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
        find_node(&rt.accessibility_json(), "filters-preset-trigger").unwrap()["states"]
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

    // AccessKit and web mirror expose the clean label and current value separately.
    let assert_preset_a11y = |rt: &Runtime<State>, value: &str, open: bool| {
        let tree = rt.accessibility_json();
        let node = find_node(&tree, "filters-preset-trigger").expect("missing preset trigger");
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
        find_node(&after_list_esc, "filters-preset-trigger").unwrap()["states"]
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
        find_node(&after_popup_esc, TRIGGER).unwrap()["states"]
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
        find_node(&rt.accessibility_json(), "filters-preset-trigger").unwrap()["states"]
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
        find_node(&rt.accessibility_json(), "filters-preset-trigger").unwrap()["states"]
            .to_string()
            .contains("focused")
    );
    press_escape(&mut rt);
    assert!(rt.find("transcript-filters").is_none());
    assert!(
        find_node(&rt.accessibility_json(), TRIGGER).unwrap()["states"]
            .to_string()
            .contains("focused")
    );
}

#[test]
fn custom_preset_kept_in_popup_across_reload_and_replacement() {
    use rune::{Env, Runtime};

    fn option_labels(rt: &Runtime<State>) -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|el| el.role == "option")
            .filter_map(|el| el.label)
            .collect()
    }

    fn row_modes(prefs: &super::super::Preferences) -> Vec<&'static str> {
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

    // 1. Fresh Balanced has no Custom choice.
    let mut rt = make_runtime(None, "en");
    open_popup_and_menu(&mut rt);
    assert_eq!(
        option_labels(&rt),
        vec!["Nothing", "Minimal", "Balanced", "Everything"]
    );

    // 2. Customize Shell and Input -> Custom appears.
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
    let mut persisted_custom = super::super::transcript_preset::patch("balanced");
    persisted_custom["toolCallExpansionDefaults"]["preset"] = serde_json::json!("custom");
    persisted_custom["toolCallExpansionDefaults"]["tools"]["bash"] = serde_json::json!("collapsed");
    persisted_custom["toolInputsVisibility"] = serde_json::json!("hidden");
    let mut persisted_balanced = super::super::transcript_preset::patch("balanced");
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

    // 5. Modify into a newer Custom state, switch to Minimal, then restore Custom and verify the
    //    newer Custom rows.
    reloaded.update(|s, _| {
        s.settings
            .shared
            .borrow_mut()
            .set_transcript(Some(TranscriptRow::Inputs), "expanded");
    });
    reloaded.frame(0.02);
    let newer_modes = row_modes(&reloaded.state.settings.shared.borrow());
    assert_ne!(newer_modes, custom_modes);
    open_popup_and_menu(&mut reloaded);
    choose_option(&mut reloaded, "Minimal");
    assert_eq!(
        reloaded
            .state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "minimal"
    );
    open_popup_and_menu(&mut reloaded);
    choose_option(&mut reloaded, "Custom");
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

    // 6. French locale renders localized labels including Custom.
    let mut fr = make_runtime(Some(persisted_balanced), "fr");
    open_popup_and_menu(&mut fr);
    assert_eq!(
        option_labels(&fr),
        vec!["Rien", "Minimal", "Équilibré", "Tout", "Personnalisé"]
    );
}

#[test]
fn timeline_toggles_sit_far_right_preserve_saved_state_when_disabled_and_sweep() {
    use rune::{Env, Runtime};

    let make_runtime = |settings: serde_json::Value| {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        {
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.fixture();
            prefs.fixture_transcript(settings);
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
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        rt
    };

    // 1. Applicable rows place timeline-visibility after visibility and expansion; non-applicable rows omit it.
    let mut settings = super::super::transcript_preset::patch("balanced");
    settings["timelineVisibility"]["bash"] = serde_json::json!(true);
    settings["timelineVisibility"]["system"] = serde_json::json!(true);
    settings["timelineVisibility"]["thinking"] = serde_json::json!(false);
    let mut rt = make_runtime(settings);
    let (vis_x, _) = rt.find("filters-bash/visibility").expect("bash visibility");
    let (exp_x, _) = rt.find("filters-bash/expansion").expect("bash expansion");
    let (tl_x, _) = rt
        .find("filters-bash/timeline-visibility")
        .expect("bash timeline toggle");
    assert!(vis_x < exp_x && exp_x < tl_x);

    for row in [
        TranscriptRow::Diagnostics,
        TranscriptRow::Inputs,
        TranscriptRow::Usage,
        TranscriptRow::Groups,
    ] {
        let key = format!("filters-{}/timeline-visibility", row.control_key());
        assert!(
            rt.find(&key).is_none(),
            "unexpected timeline toggle on {row:?}"
        );
    }

    // 2. Hidden rows disable the toggle while preserving saved ON/OFF ARIA state and labels.
    let has_state = |node: &rune::rune_json::Value, wanted: &str| {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(wanted)))
    };
    let tree = rt.accessibility_json();
    let sys_node = find_node(
        find_node(&tree, "filters-systemMessagesVisibility").expect("system row"),
        "timeline-visibility",
    )
    .expect("system timeline toggle");
    assert!(has_state(sys_node, "disabled"));
    assert_eq!(sys_node["name"], "Hide System on the timeline");
    assert!(has_state(sys_node, "checked"));

    let thinking_node = find_node(
        find_node(&tree, "filters-showThinkingBlocks").expect("thinking row"),
        "timeline-visibility",
    )
    .expect("thinking timeline toggle");
    assert!(has_state(thinking_node, "disabled"));
    assert_eq!(thinking_node["name"], "Show thinking on the timeline");
    assert!(has_state(thinking_node, "unchecked"));

    // 3. Clicking and pointer-sweeping timeline toggles updates timelineVisibility and switches preset to Custom.
    let (bx, by) = rt.find("filters-bash/timeline-visibility").unwrap();
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(0.02);
    assert!(
        !rt.state
            .settings
            .shared
            .borrow()
            .timeline_visible("bash", true)
    );
    assert_eq!(
        rt.state
            .settings
            .shared
            .borrow()
            .transcript_preset_display(),
        "custom"
    );

    let (rx, ry) = rt.find("filters-read/timeline-visibility").unwrap();
    let (wx, wy) = rt.find("filters-write/timeline-visibility").unwrap();
    rt.pointer_down(rx, ry);
    rt.frame(0.02);
    rt.pointer_move(wx, wy);
    rt.frame(0.02);
    assert!(
        rt.state
            .settings
            .shared
            .borrow()
            .timeline_visible("read", true)
    );
    rt.pointer_up(wx, wy);
    rt.frame(0.02);
    assert!(
        !rt.state
            .settings
            .shared
            .borrow()
            .timeline_visible("read", true)
    );
    assert!(
        !rt.state
            .settings
            .shared
            .borrow()
            .timeline_visible("write", true)
    );

    // 4. Hiding the global timeline disables visible rows' timeline toggles while keeping saved state.
    let mut hidden_tl = super::super::transcript_preset::patch("everything");
    hidden_tl["showMessageTimeline"] = serde_json::json!(false);
    hidden_tl["timelineVisibility"]["bash"] = serde_json::json!(false);
    let rt_hidden = make_runtime(hidden_tl);
    let tree_hidden = rt_hidden.accessibility_json();
    let read_node = find_node(
        find_node(&tree_hidden, "filters-read").expect("read row"),
        "timeline-visibility",
    )
    .expect("read timeline toggle");
    assert!(has_state(read_node, "disabled"));
    assert_eq!(read_node["name"], "Hide read on the timeline");
    assert!(has_state(read_node, "checked"));
    let bash_node = find_node(
        find_node(&tree_hidden, "filters-bash").expect("bash row"),
        "timeline-visibility",
    )
    .expect("bash timeline toggle");
    assert!(has_state(bash_node, "disabled"));
    assert_eq!(bash_node["name"], "Show shell on the timeline");
    assert!(has_state(bash_node, "unchecked"));
}
