use super::*;

#[test]
fn canonical_round_trip_keeps_occurrences_and_text_separate() {
    let mut first = workspace();
    first.folder = "C:\\trial\\project".into();
    first.backend_id = Some("remote-one".into());
    first.server_id = Some("server-one".into());
    first.workspace_id = Some("workspace-one".into());
    first.active_session_id = Some("ses_same".into());
    first.view = ViewState {
        right_panel: Some(RightPanelTab::Files),
        files_mode: Some("changes"),
        selected_mission: None,
        ..ViewState::default()
    };
    first.view.pending_prompts.insert(
        "ses_same".into(),
        SavedPrompt {
            id: "msg_accepted".into(),
            draft_fingerprint: Some("0123456789abcdef".into()),
        },
    );
    first.drafts.insert("ses_same".into(), "first\n🦀".into());
    let mut second = first.clone();
    second.occurrence = 1;
    second.view = ViewState {
        right_panel: Some(RightPanelTab::Missions),
        files_mode: Some("history"),
        selected_mission: Some("mission-second".into()),
        ..ViewState::default()
    };
    second.drafts.insert("ses_same".into(), "second".into());
    second
        .drafts
        .insert("__no_session_draft__".into(), String::new());
    second.drafts.insert(
        "__recovered_draft__01234567-89ab-cdef-0123-456789abcdef".into(),
        "recovered".into(),
    );
    let input = Snapshot {
        revision: MAX_SAFE,
        saved_at: MAX_SAFE,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Blank, Tab::Workspace(first), Tab::Workspace(second)],
        active: Some(2),
    };
    let bytes = encode(&input).unwrap();
    assert_eq!(decode(&bytes).unwrap(), input);
    assert_eq!(encode(&decode(&bytes).unwrap()).unwrap(), bytes);
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["layout"], json!({}));
    assert_eq!(
        json["session"]["tabs"][1]["viewState"],
        json!({
            "version": 1, "rightPanelTab": "files", "filesMode": "changes"
        })
    );
    assert_eq!(
        json["session"]["tabs"][2]["viewState"]["missions"]["selected"],
        "mission-second"
    );
    for key in [
        "attachments",
        "scrollSnapshots",
        "unseenIdleSince",
        "generationRecovery",
    ] {
        assert_eq!(json["session"]["tabs"][1][key], json!({}));
    }
}

#[test]
fn right_panel_defaults_to_status_workspace_and_honors_explicit_tabs() {
    assert_eq!(RightPanelTab::default(), RightPanelTab::Status);
    assert_eq!(
        ViewState::default(),
        ViewState {
            restore_parent_session: None,
            right_panel: None,
            files_mode: Some("workspace"),
            selected_mission: None,
            preview_open: false,
            open_file: None,
            seen_interruptions: BTreeMap::new(),
            expanded_session_ids: BTreeSet::new(),
            pending_prompts: BTreeMap::new(),
            pending_commands: BTreeMap::new(),
            shell_drafts: BTreeSet::new(),
            archived_for_prompt_receipts: false,
            hidden_from_recents: false,
        }
    );

    // Default ViewState omits viewState on disk and decodes back to unset tab / workspace mode.
    let default_tab = workspace();
    let encoded = value(&snapshot(default_tab.clone()));
    assert!(encoded["session"]["tabs"][0].get("viewState").is_none());
    assert!(
        encoded["session"]["tabs"][0]
            .get("seenInterruptions")
            .is_none()
    );
    assert_eq!(from_value(&encoded).unwrap(), snapshot(default_tab.clone()));

    // Empty object and version-1 object without rightPanelTab both decode to unset tab / workspace mode.
    for view_json in [json!({}), json!({"version": 1})] {
        let mut raw = encoded.clone();
        raw["session"]["tabs"][0]["viewState"] = view_json;
        assert_eq!(from_value(&raw).unwrap(), snapshot(default_tab.clone()));
    }

    // Explicit "status", "files", and "missions" are honored and round-trip cleanly.
    let mut status_tab = workspace();
    status_tab.view = ViewState {
        right_panel: Some(RightPanelTab::Status),
        files_mode: Some("workspace"),
        selected_mission: None,
        ..ViewState::default()
    };
    let status_json = value(&snapshot(status_tab.clone()));
    assert_eq!(
        status_json["session"]["tabs"][0]["viewState"],
        json!({"version": 1, "rightPanelTab": "status", "filesMode": "workspace"})
    );
    assert_eq!(from_value(&status_json).unwrap(), snapshot(status_tab));

    let mut files_tab = workspace();
    files_tab.view = ViewState {
        right_panel: Some(RightPanelTab::Files),
        files_mode: Some("changes"),
        selected_mission: None,
        ..ViewState::default()
    };
    let files_json = value(&snapshot(files_tab.clone()));
    assert_eq!(
        files_json["session"]["tabs"][0]["viewState"],
        json!({"version": 1, "rightPanelTab": "files", "filesMode": "changes"})
    );
    assert_eq!(from_value(&files_json).unwrap(), snapshot(files_tab));

    let mut files_workspace_tab = workspace();
    files_workspace_tab.view = ViewState {
        right_panel: Some(RightPanelTab::Files),
        files_mode: Some("workspace"),
        ..ViewState::default()
    };
    let mut files_null_mode = encoded.clone();
    files_null_mode["session"]["tabs"][0]["viewState"] =
        json!({"version": 1, "rightPanelTab": "files", "filesMode": null});
    assert_eq!(
        from_value(&files_null_mode).unwrap(),
        snapshot(files_workspace_tab)
    );

    let mut missions_tab = workspace();
    missions_tab.view = ViewState {
        right_panel: Some(RightPanelTab::Missions),
        files_mode: Some("history"),
        selected_mission: Some("mission-alpha".into()),
        ..ViewState::default()
    };
    let missions_json = value(&snapshot(missions_tab.clone()));
    assert_eq!(
        missions_json["session"]["tabs"][0]["viewState"],
        json!({
            "version": 1,
            "rightPanelTab": "missions",
            "filesMode": "history",
            "missions": {"selected": "mission-alpha"}
        })
    );
    assert_eq!(from_value(&missions_json).unwrap(), snapshot(missions_tab));

    // seenInterruptions round-trips at the Solid top-level tab field without emitting viewState,
    // tolerates more than MAX_DRAFTS entries, and trims Solid snapshots above MAX_SEEN_INTERRUPTIONS
    // to the newest boundaries instead of rejecting the workspace.
    let mut seen_tab = workspace();
    for i in 0..30u64 {
        seen_tab
            .view
            .seen_interruptions
            .insert(format!("ses_aborted_{i}"), 900 + i);
    }
    let seen_json = value(&snapshot(seen_tab.clone()));
    assert!(seen_json["session"]["tabs"][0].get("viewState").is_none());
    assert_eq!(
        seen_json["session"]["tabs"][0]["seenInterruptions"]["ses_aborted_0"],
        json!(900)
    );
    assert_eq!(from_value(&seen_json).unwrap(), snapshot(seen_tab));

    let mut oversized_raw = encoded.clone();
    let mut many = serde_json::Map::new();
    for i in 0..(MAX_SEEN_INTERRUPTIONS as u64 + 10) {
        many.insert(format!("ses_many_{i}"), json!(1000 + i));
    }
    oversized_raw["session"]["tabs"][0]["seenInterruptions"] = Value::Object(many);
    let trimmed =
        from_value(&oversized_raw).expect("oversized seenInterruptions must trim, not fail");
    let Tab::Workspace(trimmed_ws) = &trimmed.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        trimmed_ws.view.seen_interruptions.len(),
        MAX_SEEN_INTERRUPTIONS
    );
    assert!(
        !trimmed_ws
            .view
            .seen_interruptions
            .contains_key("ses_many_0")
    );
    assert!(
        trimmed_ws
            .view
            .seen_interruptions
            .contains_key(&format!("ses_many_{}", MAX_SEEN_INTERRUPTIONS + 9))
    );
}

#[test]
fn rejects_malformed_future_and_unsupported_state() {
    assert_eq!(decode(b"{"), Err(Error::Malformed));
    let base = value(&snapshot(workspace()));
    for (key, entry, expected) in [
        ("version", json!(2), Error::Unsupported),
        ("version", Value::Null, Error::Malformed),
        ("revision", json!(-1), Error::Malformed),
        ("savedAt", json!(1.5), Error::Malformed),
        ("revision", json!(MAX_SAFE + 1), Error::Limit),
        ("layout", json!({"panel":"open"}), Error::Unsupported),
    ] {
        let mut input = base.clone();
        input[key] = entry;
        assert_eq!(from_value(&input), Err(expected), "{key}");
    }
    let mut input = base.clone();
    input.as_object_mut().unwrap().remove("version");
    assert_eq!(from_value(&input), Err(Error::Malformed));
    for (key, entry) in [
        ("attachments", json!({"ses_a":[]})),
        ("viewState", json!({"files":true})),
        ("auth", json!("secret")),
    ] {
        let mut input = base.clone();
        input["session"]["tabs"][0][key] = entry;
        assert_eq!(from_value(&input), Err(Error::Unsupported));
    }
    let mut input = base;
    input["session"]["activeTabIndex"] = json!(1);
    assert_eq!(from_value(&input), Err(Error::Malformed));
}

#[test]
fn measures_utf16_and_shared_string_budget_without_truncation() {
    let mut input = workspace();
    input
        .drafts
        .insert("ses".into(), "🦀".repeat(MAX_DRAFT / 2));
    assert_eq!(
        decode(&encode(&snapshot(input.clone())).unwrap()).unwrap(),
        snapshot(input.clone())
    );
    input.drafts.get_mut("ses").unwrap().push('a');
    assert_eq!(encode(&snapshot(input)), Err(Error::Limit));
    let mut input = workspace();
    for (key, len) in [("s1", MAX_DRAFT), ("s2", MAX_DRAFT), ("s3", MAX_DRAFT - 7)] {
        input.drafts.insert(key.into(), "a".repeat(len));
    }
    let exact = snapshot(input.clone());
    assert!(encode(&exact).is_ok());
    input.drafts.get_mut("s3").unwrap().push('a');
    assert_eq!(encode(&snapshot(input)), Err(Error::Limit));
    let mut raw = value(&exact);
    raw["session"]["tabs"][0]["drafts"]["s3"] = json!("a".repeat(MAX_DRAFT - 6));
    assert_eq!(from_value(&raw), Err(Error::Limit));
}

#[test]
fn enforces_count_byte_path_identity_and_selection_bounds() {
    let mut input = Snapshot {
        revision: 0,
        saved_at: 0,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Blank; MAX_TABS],
        active: Some(31),
    };
    assert!(encode(&input).is_ok());
    input.tabs.push(Tab::Blank);
    assert_eq!(encode(&input), Err(Error::Limit));
    let mut tab = workspace();
    for i in 0..MAX_DRAFTS {
        tab.drafts.insert(format!("s{i}"), String::new());
    }
    assert!(encode(&snapshot(tab.clone())).is_ok());
    tab.drafts.insert("extra".into(), String::new());
    assert_eq!(encode(&snapshot(tab)), Err(Error::Limit));
    for folder in [
        "relative/path",
        "C:relative",
        "\\\\?\\C:\\trial",
        "/bad\0path",
    ] {
        let mut tab = workspace();
        tab.folder = folder.into();
        assert_eq!(encode(&snapshot(tab)), Err(Error::Malformed));
    }
    for id in [
        "__proto__",
        "constructor",
        "prototype",
        "__recovered_draft__bad",
        "ses/bad",
    ] {
        let mut tab = workspace();
        tab.drafts.insert(id.into(), "draft".into());
        assert_eq!(encode(&snapshot(tab)), Err(Error::Malformed));
    }
    for backend in ["local", "bad/id", "constructor"] {
        let mut tab = workspace();
        tab.backend_id = Some(backend.into());
        assert_eq!(encode(&snapshot(tab)), Err(Error::Malformed));
    }
    let mut tab = workspace();
    tab.server_id = Some("server".into());
    assert_eq!(encode(&snapshot(tab)), Err(Error::Malformed));
    let empty = Snapshot {
        revision: 0,
        saved_at: 0,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![],
        active: None,
    };
    let mut bytes = encode(&empty).unwrap();
    bytes.resize(MAX_BYTES, b' ');
    assert_eq!(decode(&bytes).unwrap(), empty);
    bytes.push(b' ');
    assert_eq!(decode(&bytes), Err(Error::Limit));
}

#[test]
fn accepts_v1_null_session_and_safe_integer_json_numbers() {
    let mut raw = value(&Snapshot {
        revision: 0,
        saved_at: 0,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![],
        active: None,
    });
    raw["session"] = Value::Null;
    raw["revision"] = json!(1.0);
    assert_eq!(
        from_value(&raw).unwrap(),
        Snapshot {
            revision: 1,
            saved_at: 0,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![],
            active: None
        }
    );
}

#[test]
fn native_store_preserves_panel_widths_under_the_solid_layout_keys() {
    let mut input = snapshot(workspace());
    input.panel_widths = [Some(440), Some(295)];
    let mut raw = value(&input);
    assert_eq!(raw["layout"][PANEL_WIDTH_KEYS[0]], "440");
    assert_eq!(raw["layout"][PANEL_WIDTH_KEYS[1]], "295");
    assert_eq!(from_value(&raw), Ok(input.clone()));
    raw["layout"][PANEL_WIDTH_KEYS[1]] = json!("295.35");
    assert_eq!(from_value(&raw), Ok(input.clone()));
    input.panel_widths[0] = Some(0);
    assert_eq!(encode(&input), Err(Error::Limit));
}

#[test]
fn source_wrap_round_trips_the_solid_layout_key_without_affecting_window_state() {
    let mut input = snapshot(workspace());
    for (value_on_disk, wrap) in [("on", Some(true)), ("off", Some(false)), ("unknown", None)] {
        let mut raw = value(&input);
        raw["layout"][FILE_WRAP_KEY] = json!(value_on_disk);
        input.file_wrap = wrap;
        assert_eq!(from_value(&raw), Ok(input.clone()));
        assert_eq!(
            value(&input)["layout"][FILE_WRAP_KEY].as_str(),
            wrap.map(|_| value_on_disk)
        );
    }
}

#[test]
fn preview_open_and_open_file_round_trip_and_validate() {
    let mut preview_only = workspace();
    preview_only.view.preview_open = true;
    let preview_json = value(&snapshot(preview_only.clone()));
    assert_eq!(
        preview_json["session"]["tabs"][0]["viewState"],
        json!({
            "version": 1,
            "filesMode": "workspace",
            "previewOpen": true
        })
    );
    assert_eq!(from_value(&preview_json).unwrap(), snapshot(preview_only));

    let mut minimal_file = workspace();
    minimal_file.view.open_file = Some(SavedOpenFile {
        directory: "/trial/project".into(),
        path: "README.md".into(),
        source: false,
        session_preview: false,
        scroll_y: 0,
    });
    let minimal_json = value(&snapshot(minimal_file.clone()));
    assert_eq!(
        minimal_json["session"]["tabs"][0]["viewState"]["openFile"],
        json!({
            "directory": "/trial/project",
            "path": "README.md"
        })
    );
    assert_eq!(from_value(&minimal_json).unwrap(), snapshot(minimal_file));

    let mut full = workspace();
    full.view.preview_open = true;
    full.view.open_file = Some(SavedOpenFile {
        directory: "C:\\trial\\project".into(),
        path: "docs/guide.md".into(),
        source: true,
        session_preview: true,
        scroll_y: 340,
    });
    let full_json = value(&snapshot(full.clone()));
    assert_eq!(
        full_json["session"]["tabs"][0]["viewState"],
        json!({
            "version": 1,
            "filesMode": "workspace",
            "previewOpen": true,
            "openFile": {
                "directory": "C:\\trial\\project",
                "path": "docs/guide.md",
                "source": true,
                "sessionPreview": true,
                "scrollY": 340
            }
        })
    );
    assert_eq!(from_value(&full_json).unwrap(), snapshot(full));

    let base = value(&snapshot(workspace()));
    for (view_state, expected) in [
        (
            json!({"version": 1, "previewOpen": "yes"}),
            Error::Malformed,
        ),
        (
            json!({"version": 1, "openFile": {"directory": "relative/dir", "path": "a.md"}}),
            Error::Malformed,
        ),
        (
            json!({"version": 1, "openFile": {"directory": "/ok\0dir", "path": "a.md"}}),
            Error::Malformed,
        ),
        (
            json!({"version": 1, "openFile": {"directory": "/ok", "path": "   "}}),
            Error::Malformed,
        ),
        (
            json!({"version": 1, "openFile": {"directory": "/ok", "path": "bad\nname.md"}}),
            Error::Malformed,
        ),
        (
            json!({"version": 1, "openFile": {"directory": "/ok", "path": "a.md", "scrollY": -5}}),
            Error::Malformed,
        ),
        (
            json!({"version": 1, "openFile": {"directory": "/ok", "path": "a.md", "scrollY": 5_000_000_000u64}}),
            Error::Limit,
        ),
        (
            json!({"version": 1, "openFile": {"directory": "/ok", "path": "a.md", "extra": 1}}),
            Error::Unsupported,
        ),
    ] {
        let mut raw = base.clone();
        raw["session"]["tabs"][0]["viewState"] = view_state;
        assert_eq!(from_value(&raw), Err(expected));
    }
}
