use super::*;

#[test]
fn conversation_preferences_show_the_tokens_choice_on_a_new_profile() {
    let state = Window::default();
    state.shared.borrow_mut().fixture();
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    runtime.frame(0.0);
    let (x, y) = runtime.find("settings-conversation").unwrap();
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    for _ in 0..8 {
        runtime.frame(0.02);
    }
    let tree = runtime.accessibility_json();
    let row = node(&tree, "usage-visibility-trigger").unwrap().to_string();
    assert!(row.contains("Tokens") && row.contains("Hidden"), "{row}");
}

#[test]
fn conversation_preferences_render_presets_headers_and_all_21_rows_in_solid_order() {
    let state = Window::default();
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture();
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let (x, y) = rt.find("settings-conversation").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..8 {
        rt.frame(0.02);
    }
    let tree = rt.accessibility_json();
    let mut headings = Vec::new();
    let mut columns = Vec::new();
    let mut rowheaders = Vec::new();
    let mut presets = Vec::new();
    fn collect(
        node: &rune::rune_json::Value,
        headings: &mut Vec<String>,
        columns: &mut Vec<String>,
        rowheaders: &mut Vec<String>,
        presets: &mut Vec<(String, bool)>,
    ) {
        let role = node["role"].as_str().unwrap_or_default();
        let name = node["name"].as_str().unwrap_or_default();
        match role {
            "heading" if !name.is_empty() => headings.push(name.to_owned()),
            "column-header" => columns.push(name.to_owned()),
            "row-header" => rowheaders.push(name.to_owned()),
            "radio-button" if matches!(name, "Nothing" | "Minimal" | "Balanced" | "Everything") => {
                let checked = node["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "checked"));
                presets.push((name.to_owned(), checked));
            }
            _ => {}
        }
        if let Some(children) = node["children"].as_array() {
            for child in children {
                collect(child, headings, columns, rowheaders, presets);
            }
        }
    }
    collect(
        &tree,
        &mut headings,
        &mut columns,
        &mut rowheaders,
        &mut presets,
    );
    assert!(
        headings.iter().any(|h| h == "Transcript detail presets"),
        "missing presets card heading: {headings:?}"
    );
    assert_eq!(columns, vec!["Item", "Default state"]);
    assert_eq!(
        presets,
        vec![
            ("Nothing".to_owned(), false),
            ("Minimal".to_owned(), false),
            ("Balanced".to_owned(), true),
            ("Everything".to_owned(), false),
        ]
    );
    let expected_rows = vec![
        "thinking",
        "Diagnostic",
        "Input",
        "Tokens",
        "System",
        "Tool groups",
        "shell",
        "read",
        "write",
        "edit",
        "patch",
        "webfetch",
        "websearch",
        "glob",
        "grep",
        "subagent",
        "execute",
        "skill",
        "question",
        "invalid",
        "Other",
    ];
    assert_eq!(rowheaders, expected_rows);
    let groups_key = "transcript-toolGroupVisibility-trigger";
    let groups_node = node(&tree, groups_key).unwrap();
    assert_eq!(groups_node["role"], "combo-box");
    let groups_row = groups_node.to_string();
    assert!(
        groups_row.contains("Tool groups") && groups_row.contains("Collapsed"),
        "{groups_row}"
    );
    assert_eq!(
        node(&tree, "transcript-read-trigger").unwrap()["role"],
        "combo-box"
    );
    // Enter opens the focused row picker and Tool groups offers Disabled.
    rt.update(|_, tx| tx.focus(groups_key, true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.transcript_picker.get(),
        Some(super::super::super::TranscriptRow::Groups)
    );
    let open_tree = rt.accessibility_json().to_string();
    assert!(
        open_tree.contains("Disabled"),
        "Tool groups must offer Disabled"
    );
    // A failed authoritative config read dismisses the open picker modal so Retry stays unobstructed.
    rt.update(|s, _| {
        s.shared.borrow_mut().fixture_config_read_failed(true);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.transcript_picker.get(), None);
    rt.update(|s, _| {
        s.shared.borrow_mut().fixture_config_read_failed(false);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.transcript_picker.get(), None);

    // ArrowRight on focused Balanced preset button must NOT activate or stage a preset change,
    // while Enter on focused Minimal preset button DOES activate Minimal.
    rt.update(|_, tx| tx.focus("transcript-preset-2", true));
    rt.frame(0.02);
    let balanced_rev = rt.state.shared.borrow().revision;
    rt.key(rune::KeyEvent {
        key: rune::Key::Right,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.shared.borrow().revision, balanced_rev);
    assert_eq!(rt.state.shared.borrow().transcript_preset(), "balanced");

    rt.update(|_, tx| tx.focus("transcript-preset-1", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.shared.borrow().revision > balanced_rev);
    assert_eq!(
        rt.state
            .shared
            .borrow()
            .transcript_mode(super::super::super::TranscriptRow::Diagnostics, true),
        "collapsed"
    );

    // Reopen, then ConnectionLost (mark_transport_lost) clears the open picker and disables controls
    // until a post-outage config read revalidates authority.
    rt.update(|_, tx| tx.focus(groups_key, true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.transcript_picker.get(),
        Some(super::super::super::TranscriptRow::Groups)
    );
    rt.update(|s, _| {
        s.shared.borrow_mut().mark_transport_lost();
    });
    rt.frame(0.02);
    assert_eq!(rt.state.transcript_picker.get(), None);
    assert!(!rt.state.shared.borrow().transcript_ready());
    assert_eq!(
        rt.state.shared.borrow().transcript_error(),
        Some("remoteRestore.unreachable")
    );
    let offline_tree = rt.accessibility_json();
    let offline_text = offline_tree.to_string();
    assert!(
        offline_text.contains("\"role\":\"alert\"") && offline_text.contains("Server unavailable"),
        "transport_lost must render the connection error alert in Chat: {offline_text}"
    );
    fn has_button(node: &Value, name: &str) -> bool {
        (node["role"] == "button" && node["name"] == name)
            || node["children"]
                .as_array()
                .is_some_and(|children| children.iter().any(|child| has_button(child, name)))
    }
    assert!(
        has_button(&offline_tree, "Retry"),
        "transport_lost must render the Retry button in Chat: {offline_text}"
    );
}

#[test]
fn ba87_visiting_chat_settings_never_mutates_filters_and_reflects_hidden_thinking() {
    fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_key(child, key))
    }

    let state = Window {
        section: Section::General,
        ..Window::default()
    };
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale("en");
        prefs.fixture_transcript(serde_json::json!({
            "showThinkingBlocks": false,
            "thinkingBlocksExpansion": "expanded",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "expanded",
                "tools": { "bash": "expanded", "read": "collapsed" }
            },
            "diagnosticsExpansion": "expanded",
            "toolInputsVisibility": "collapsed",
            "showUsageMetrics": false,
            "systemMessagesVisibility": "hidden",
            "toolGroupVisibility": "collapsed"
        }));
    }
    let rev_before = state.shared.borrow().revision;
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("en", || {
        rt.frame(0.0);
        // Visit Chat via the navigation sidebar (simulating pointer/accessibility selection).
        let (cx, cy) = rt
            .find("settings-conversation")
            .expect("settings-conversation nav entry");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        for _ in 0..3 {
            rt.frame(0.02);
        }
    });
    assert_eq!(rt.state.section, Section::Conversation);
    let prefs = rt.state.shared.borrow();
    assert_eq!(
        prefs.revision, rev_before,
        "BA87: simply visiting Settings > Chat must never mutate transcript preferences"
    );
    assert_eq!(
        prefs.transcript_mode(super::super::super::TranscriptRow::Thinking, false),
        "hidden",
        "BA87: open thread Thinking filter must remain hidden after visiting Chat"
    );
    assert_eq!(
        prefs.transcript_preset_display(),
        "custom",
        "BA87: active preset must stay Custom when visiting Chat"
    );
    drop(prefs);

    let tree = rt.accessibility_json();
    let thinking = find_key(&tree, "transcript-showThinkingBlocks-trigger")
        .expect("Thinking combobox in Settings > Chat");
    assert_eq!(
        thinking["value"].as_str(),
        Some("Hidden"),
        "BA87: Settings > Chat must display Thinking as Hidden (not Expanded): {thinking}"
    );
    // All 5 tiles including Custom must sit on a single row at wide desktop width (BA79).
    let preset_y = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect[1]
    };
    let y0 = preset_y("transcript-preset-0");
    for idx in 1..5 {
        let yi = preset_y(&format!("transcript-preset-{idx}"));
        assert!(
            (yi - y0).abs() < 1.0,
            "BA79: 5-tile preset row must keep tile {idx} on row 1 (y0={y0}, y{idx}={yi})"
        );
    }
}

#[test]
fn ba87_rapid_everything_then_custom_preserves_active_hidden_thinking() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut prefs = Preferences::default();
    prefs.backend = Some(backend.clone());
    prefs.fixture();
    prefs.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": false,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": {
            "preset": "custom",
            "thinking": "expanded",
            "tools": { "bash": "expanded", "read": "collapsed" }
        },
        "transcriptCustomPreset": {
            "showThinkingBlocks": true,
            "thinkingBlocksExpansion": "expanded",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "expanded",
                "tools": { "bash": "expanded", "read": "collapsed" }
            }
        }
    }));
    let rev_before = prefs.revision;
    // Rapidly clicking Everything then Custom coalesces Everything out of the unsent queue:
    // the active custom profile stays unchanged (Thinking remains Hidden, not stale Expanded).
    prefs.set_transcript(None, "everything");
    prefs.set_transcript(None, "custom");
    assert!(
        prefs.revision > rev_before,
        "BA87 test must actually stage transcript batches into the pending queue"
    );
    assert_eq!(
        prefs.transcript_mode(super::super::super::TranscriptRow::Thinking, true),
        "hidden",
        "BA87: rapid Everything -> Custom must keep active custom Thinking hidden instead of reading stale transcriptCustomPreset"
    );

    // Conversely, when a row edit restores a named preset ("everything"), a subsequent queued
    // "custom" click restores the saved transcriptCustomPreset snapshot (matching patch_for).
    let mut prefs2 = Preferences::default();
    prefs2.backend = Some(backend.clone());
    prefs2.fixture();
    prefs2.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": true,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": {
            "preset": "everything",
            "thinking": "expanded",
            "tools": {
                "bash": "expanded",
                "read": "expanded",
                "edit": "expanded",
                "write": "expanded",
                "glob": "expanded",
                "grep": "expanded",
                "webfetch": "expanded",
                "task": "expanded",
                "question": "expanded",
                "todowrite": "expanded",
                "other": "expanded"
            }
        },
        "toolOutputExpansion": "expanded",
        "diagnosticsExpansion": "collapsed",
        "systemMessagesVisibility": "expanded",
        "toolGroupVisibility": "expanded",
        "toolInputsVisibility": "expanded",
        "showUsageMetrics": true,
        "usageMetricsExpansion": "expanded",
        "transcriptCustomPreset": {
            "showThinkingBlocks": false,
            "thinkingBlocksExpansion": "collapsed",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "collapsed",
                "tools": { "bash": "collapsed", "read": "collapsed" }
            }
        }
    }));
    let rev2_before = prefs2.revision;
    prefs2.set_transcript(
        Some(super::super::super::TranscriptRow::Diagnostics),
        "expanded",
    );
    prefs2.set_transcript(None, "custom");
    assert!(
        prefs2.revision > rev2_before,
        "BA87 test must stage row edit and custom preset into the pending queue"
    );
    assert_eq!(
        prefs2.transcript_mode(super::super::super::TranscriptRow::Thinking, true),
        "hidden",
        "BA87: restoring Everything via row edit then selecting Custom must preview saved transcriptCustomPreset"
    );

    // Grouped row edits staged onto a named preset ("balanced") without an explicit `tools` table
    // must materialize unedited tool defaults locally instead of falling back to `expanded`.
    let mut prefs3 = Preferences::default();
    prefs3.backend = Some(backend);
    prefs3.fixture();
    prefs3.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": false,
        "toolCallExpansionDefaults": {
            "preset": "balanced"
        },
        "toolOutputExpansion": "expanded"
    }));
    let rev3_before = prefs3.revision;
    prefs3.set_transcript(
        Some(super::super::super::TranscriptRow::Thinking),
        "expanded",
    );
    prefs3.set_transcript(
        Some(super::super::super::TranscriptRow::Tool("bash")),
        "collapsed",
    );
    assert!(
        prefs3.revision > rev3_before,
        "BA87 test must stage grouped row edits into the pending queue"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::super::TranscriptRow::Thinking, true),
        "expanded"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::super::TranscriptRow::Tool("bash"), true),
        "collapsed"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::super::TranscriptRow::Tool("read"), true),
        "collapsed",
        "BA87: grouped row edits from balanced without explicit tools must preserve implicit read=collapsed default"
    );
}
