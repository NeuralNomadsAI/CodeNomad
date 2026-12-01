use super::*;
use crate::{
    composer::draft::Attachment,
    platform::storage::Store,
    workspace::{decode, encode},
};

const ACTIVE: &str = "c80fc15d-3d5c-4c87-94de-fc0fb5eb7355";

struct Profile(PathBuf);

impl Profile {
    fn new() -> crate::history::Result<Self> {
        let parent = std::env::temp_dir();
        #[cfg(unix)]
        let parent = fs::canonicalize(parent)?;
        let root = parent.join(codenomad_client::http::client_id()?);
        fs::create_dir(&root)?;
        Ok(Self(root))
    }

    fn source(&self) -> PathBuf {
        self.0.join("tauri/client-state.json")
    }

    fn rune(&self) -> PathBuf {
        self.0.join("rune")
    }

    fn fixture(&self) -> crate::history::Result<Value> {
        // The partitions are the byte-for-byte output of Solid's encodeClientSnapshotV2.
        let fixture: Value = serde_json::from_str(include_str!("tauri-v3.json"))?;
        let source = self.source();
        let directory = self.0.join("tauri/partitions");
        fs::create_dir_all(&directory)?;
        fs::write(source, serde_json::to_vec_pretty(&fixture["clientState"])?)?;
        for (key, body) in fixture["partitions"]
            .as_object()
            .ok_or("missing fixture partitions")?
        {
            fs::write(
                directory.join(key),
                body.as_str().ok_or("invalid partition fixture")?,
            )?;
        }
        Ok(fixture)
    }

    async fn start(&self) -> crate::history::Result<(Store, Option<Vec<u8>>)> {
        let store = Store::open(self.rune()).await?;
        let sources = vec![self.source()];
        let bytes =
            super::super::persistence::load_desktop_snapshot(&store, &self.rune(), sources).await?;
        Ok((store, bytes))
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn imports_partitioned_tauri_state_without_changing_any_source_file() -> crate::history::Result<()>
{
    crate::platform::block_on(async {
        let profile = Profile::new()?;
        let fixture = profile.fixture()?;
        let before = fs::read(profile.source())?;
        let mtime = fs::metadata(profile.source())?.modified()?;
        let (_store, imported) = profile.start().await?;
        let imported = imported.ok_or("expected an import")?;
        let snapshot = decode(&imported).map_err(|_| "invalid imported Rune state")?;
        assert_eq!(fs::read(profile.rune().join("state.json"))?, imported);
        assert_eq!(snapshot.panel_widths, [Some(348), Some(586)]);
        assert_eq!(snapshot.file_wrap, Some(true));
        assert_eq!(snapshot.active, Some(2));
        let [Tab::Workspace(root), Tab::Blank, Tab::Workspace(linked)] = snapshot.tabs.as_slice()
        else {
            return Err("tab order changed".into());
        };
        assert_eq!(root.folder, "/projects/code");
        assert_eq!(root.workspace_id.as_deref(), Some("ws_root"));
        assert_eq!(
            root.drafts[super::super::NO_SESSION_DRAFT_ID],
            "nouvelle conversation"
        );
        assert_eq!(linked.folder, "D:/projects/code/.codenomad/worktrees/try");
        assert_eq!(linked.backend_id, None);
        assert_eq!(linked.server_id, None);
        assert_eq!(linked.workspace_id.as_deref(), Some("ws_worktree"));
        assert_eq!(linked.active_session_id.as_deref(), Some("ses_child"));
        assert_eq!(
            linked.view.restore_parent_session.as_deref(),
            Some("ses_parent")
        );
        assert_eq!(linked.occurrence, 1);
        assert_eq!(linked.project_name.as_deref(), Some("Essai"));
        assert_eq!(linked.drafts["ses_child"], "écrire [pasted #1]");
        assert_eq!(linked.drafts["ses_parent"], "parent");
        let (draft, incomplete) = linked.attachment_parts["ses_child"].restore();
        assert!(!incomplete);
        assert!(matches!(
            draft.attachments.as_slice(),
            [Attachment::Pasted { id: 1, text }] if text.as_ref() == "ligne un\nligne deux"
        ));
        assert_eq!(fs::read(profile.source())?, before);
        assert_eq!(fs::metadata(profile.source())?.modified()?, mtime);
        let partitions = fixture["partitions"]
            .as_object()
            .ok_or("missing fixture partitions")?;
        let directory = profile.0.join("tauri/partitions");
        assert_eq!(fs::read_dir(profile.0.join("tauri"))?.count(), 2);
        assert_eq!(fs::read_dir(&directory)?.count(), partitions.len());
        for (key, body) in partitions {
            assert_eq!(
                fs::read_to_string(directory.join(key))?,
                body.as_str().ok_or("missing body")?
            );
        }
        Ok(())
    })
}

#[test]
fn existing_rune_changes_and_an_explicit_clear_win_over_tauri() -> crate::history::Result<()> {
    crate::platform::block_on(async {
        let profile = Profile::new()?;
        profile.fixture()?;
        let (store, imported) = profile.start().await?;
        let mut edited = decode(&imported.ok_or("expected an import")?)
            .map_err(|_| "invalid imported Rune state")?;
        edited.revision += 1;
        edited.panel_widths[0] = Some(415);
        edited.active = Some(0);
        let Some(Tab::Workspace(tab)) = edited.tabs.first_mut() else {
            return Err("missing imported project".into());
        };
        tab.drafts
            .insert("ses_after".into(), "Edited in Rune".into());
        let edited = encode(&edited).map_err(|_| "invalid edited Rune state")?;
        store.save(edited.clone()).await?;
        drop(store);

        let (store, reopened) = profile.start().await?;
        assert_eq!(reopened, Some(edited));
        assert!(store.clear_startup_state().await?.all_ok());
        drop(store);
        let (_store, cleared) = profile.start().await?;
        assert!(cleared.is_none());
        assert_eq!(
            panel_layout::load_native(&profile.rune()),
            [Some(348), Some(586)]
        );
        assert!(profile.source().is_file());
        Ok(())
    })
}

#[test]
fn missing_corrupt_unknown_and_incomplete_tauri_states_open_blank() -> crate::history::Result<()> {
    crate::platform::block_on(async {
        let profile = Profile::new()?;
        let (store, blank) = profile.start().await?;
        assert!(blank.is_none());
        drop(store);
        let fixture = profile.fixture()?;
        for contents in [
            "{",
            r#"{"version":4,"snapshot":{}}"#,
            r#"{"version":3,"windows":{}}"#,
            r#"{"version":1,"snapshot":{"version":1,"revision":0,"savedAt":0,"layout":{}}}"#,
            r#"{"version":1,"snapshot":{"version":9,"revision":0,"savedAt":0,"layout":{},"session":null}}"#,
            r#"{"version":1,"restoreEnabled":false,"snapshot":{"version":1,"revision":0,"savedAt":0,"layout":{},"session":null}}"#,
        ] {
            fs::write(profile.source(), contents)?;
            let (_store, blank) = profile.start().await?;
            assert!(blank.is_none(), "{contents}");
            assert!(!profile.rune().join("state.json").exists(), "{contents}");
        }
        let record = &fixture["clientState"]["windows"][ACTIVE];
        let current = json!({
            "version":3, "activeWindowId":ACTIVE, "windowOrder":[ACTIVE],
            "windows":{(ACTIVE):record},
        });
        fs::write(profile.source(), serde_json::to_vec(&current)?)?;
        let key = record["snapshot"]["sessionPartition"]
            .as_str()
            .ok_or("missing manifest key")?;
        let manifest = profile.0.join("tauri/partitions").join(key);
        fs::write(&manifest, br#"{"format":2,"session":null}"#)?;
        let (store, blank) = profile.start().await?;
        assert!(blank.is_none(), "digest mismatch");
        drop(store);
        fs::remove_file(manifest)?;
        let (_store, blank) = profile.start().await?;
        assert!(blank.is_none(), "missing partition");
        Ok(())
    })
}

#[test]
fn reads_legacy_candidates_only_before_a_shared_file_exists() -> crate::history::Result<()> {
    let profile = Profile::new()?;
    let legacy = profile.0.join("legacy.json");
    let older = profile.0.join("older.json");
    for (path, saved_at, draft) in [(&legacy, 3, "legacy draft"), (&older, 2, "old draft")] {
        let bytes = serde_json::to_vec(&json!({
            "version":1, "restoreEnabled":true, "snapshot":{
                "version":1, "revision":1, "savedAt":saved_at, "layout":{},
                "session":{"activeTabIndex":0,"tabs":[
                    {"kind":"workspace","folder":"/project","drafts":{"ses_1":draft}}
                ]}
            }
        }))?;
        fs::write(path, bytes)?;
    }
    let app_tauri = profile.0.join("tauri-app-legacy.json");
    let sources = [profile.source(), legacy, older, app_tauri];
    let snapshot = decode(&load(&sources).ok_or("missing legacy import")?)
        .map_err(|_| "invalid legacy import")?;
    let [Tab::Workspace(tab)] = snapshot.tabs.as_slice() else {
        return Err("missing legacy project".into());
    };
    assert_eq!(tab.drafts["ses_1"], "legacy draft");
    fs::create_dir_all(profile.0.join("tauri"))?;
    fs::remove_file(&sources[1])?;
    assert!(load(&sources).is_some());
    fs::write(&sources[3], br#"{"version":1,"restoreEnabled":false}"#)?;
    assert!(load(&sources).is_none());
    fs::remove_file(&sources[3])?;
    fs::write(&sources[1], br#"{"version":1,"restoreEnabled":false}"#)?;
    assert!(load(&sources).is_none());
    fs::write(profile.source(), br#"{"version":1,"restoreEnabled":false}"#)?;
    assert!(load(&sources).is_none());
    Ok(())
}

#[test]
fn an_unreadable_draft_partition_keeps_the_other_tabs_and_drafts() -> crate::history::Result<()> {
    let profile = Profile::new()?;
    profile.fixture()?;
    fs::remove_file(profile.0.join(
        "tauri/partitions/382564ff512e277d7a3e583c69e8669a7006a1b00a5aac2e15409ef92de2c803",
    ))?;
    let snapshot = decode(&load(&[profile.source()]).ok_or("expected surviving drafts")?)
        .map_err(|_| "invalid imported Rune state")?;
    assert_eq!(snapshot.active, Some(2));
    let [Tab::Workspace(_), Tab::Blank, Tab::Workspace(linked)] = snapshot.tabs.as_slice() else {
        return Err("tab order changed".into());
    };
    assert_eq!(linked.drafts["ses_child"], "écrire [pasted #1]");
    assert!(!linked.drafts.contains_key("ses_parent"));
    Ok(())
}

#[test]
fn an_empty_manifest_cannot_claim_unreferenced_partitions() -> crate::history::Result<()> {
    let profile = Profile::new()?;
    let partitions = profile.0.join("tauri/partitions");
    fs::create_dir_all(&partitions)?;
    let manifest = br#"{"format":2,"session":null}"#;
    let actual_key = sha256_bytes_hex(manifest);
    fs::write(partitions.join(&actual_key), manifest)?;
    let keys = ["0".repeat(64), actual_key.clone()];
    let invalid = json!({
        "version":2, "restoreEnabled":true, "protocolVersion":1, "partitionKeys":keys,
        "snapshot":{"version":2,"revision":0,"savedAt":0,"layout":{},
            "sessionPartition":actual_key,"partitionKeys":keys}
    });
    fs::write(profile.source(), serde_json::to_vec(&invalid)?)?;
    assert!(load(&[profile.source()]).is_none());
    Ok(())
}

#[test]
fn file_and_text_mentions_keep_their_own_targets() -> crate::history::Result<()> {
    let record = json!({
        "version":1,"restoreEnabled":true,"snapshot":{
            "version":1,"revision":1,"savedAt":1,"layout":{},
            "session":{"activeTabIndex":0,"tabs":[{
                "kind":"workspace","folder":"/project","activeSessionId":"ses_linked",
                "drafts":{"ses_linked":"read @./README#1.md and @./src/"},
                "attachments":{"ses_linked":[
                    {"type":"file","filename":"README#1.md","url":"file:///checkout/branch/README#1.md",
                        "source":{"type":"file","path":"./README#1.md","mime":"text/plain"}},
                    {"type":"file","filename":"queued#2.md","url":"file:///D:/checkout/branch/queued%232.md",
                        "source":{"type":"file","path":"file:///D:/checkout/branch/queued%232.md","mime":"text/plain"}},
                    {"type":"text","filename":"./src/","display":"path: ./src/",
                        "source":{"type":"text","value":"./src/"}}
                ]}
            }]}
        }
    });
    let (_, bytes) =
        import_record(&record, 1, Path::new("unused")).ok_or("draft import should succeed")?;
    let snapshot = decode(&bytes).map_err(|_| "invalid Rune draft")?;
    let [Tab::Workspace(tab)] = snapshot.tabs.as_slice() else {
        return Err("missing project".into());
    };
    let (draft, incomplete) = tab.attachment_parts["ses_linked"].restore();
    assert!(!incomplete);
    assert!(matches!(
        draft.attachments.as_slice(),
        [Attachment::Project { uri, .. }, Attachment::Project { uri: queued, .. }, Attachment::Path(path)]
            if uri == "file:///checkout/branch/README%231.md"
                && queued == "file:///D:/checkout/branch/queued%232.md" && path == "./src"
    ));
    Ok(())
}

#[test]
fn import_uses_rune_payload_budget_without_dropping_the_window() -> crate::history::Result<()> {
    let payload = "x".repeat(230 * 1024);
    let drafts: BTreeMap<_, _> = (0..5)
        .map(|index| (format!("ses_{index}"), "[pasted #1]"))
        .collect();
    let attachments: BTreeMap<_, _> = drafts
        .keys()
        .map(|id| {
            (id, json!([{"type":"text","filename":"paste-1.txt","source":{"type":"text","value":payload}}]))
        })
        .collect();
    let tab = json!({"kind":"workspace","folder":"/project","activeSessionId":"ses_0"});
    let mut workspace = match import_tab(&tab, None).ok_or("project import failed")? {
        Tab::Workspace(workspace) => workspace,
        _ => return Err("missing project".into()),
    };
    for (id, value) in &drafts {
        let value = json!(value);
        add_draft(&mut workspace, id, Some(&value)).ok_or("draft import failed")?;
        add_parts(&mut workspace, id, &attachments[id], |source| {
            source["value"].as_str().map(str::to_owned)
        })
        .ok_or("attachment import failed")?;
    }
    let snapshot = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [Some(350), Some(550)],
        file_wrap: None,
        tabs: vec![Tab::Workspace(workspace)],
        active: Some(0),
    };
    assert!(encode(&snapshot).is_err());
    let (bytes, partial) = encode_for_save(&snapshot).map_err(|_| "budgeted save failed")?;
    assert!(partial);
    let restored = decode(&bytes).map_err(|_| "invalid Rune draft")?;
    assert_eq!(restored.panel_widths, snapshot.panel_widths);
    let [Tab::Workspace(workspace)] = restored.tabs.as_slice() else {
        return Err("missing project".into());
    };
    assert_eq!(workspace.drafts.len(), 5);
    assert_eq!(workspace.attachment_drafts.len(), 5);
    assert!(!workspace.attachment_parts["ses_0"].restore().1);
    assert!(
        workspace
            .attachment_parts
            .values()
            .any(|parts| parts.restore().1)
    );
    Ok(())
}

#[test]
fn remote_project_keeps_its_profile_server_and_drafts_in_rune_state() -> crate::history::Result<()>
{
    let record = json!({
        "version":1,"restoreEnabled":true,"snapshot":{
            "version":1,"revision":3,"savedAt":7,"layout":{},
            "session":{"activeTabIndex":0,"tabs":[{
                "kind":"workspace", "folder":"/project", "backendId":"remote_profile",
                "serverId":"installation-2", "activeSessionId":"ses_child",
                "drafts":{"ses_child":"Unsaved remote draft"}
            }]}
        }
    });
    let (_, bytes) =
        import_record(&record, 1, Path::new("unused")).ok_or("remote import should succeed")?;
    let saved = decode(&bytes).map_err(|_| "invalid imported Rune state")?;
    let [Tab::Workspace(tab)] = saved.tabs.as_slice() else {
        return Err("missing remote destination".into());
    };
    assert_eq!(tab.backend_id.as_deref(), Some("remote_profile"));
    assert_eq!(tab.server_id.as_deref(), Some("installation-2"));
    assert_eq!(tab.active_session_id.as_deref(), Some("ses_child"));
    assert_eq!(tab.drafts["ses_child"], "Unsaved remote draft");
    Ok(())
}

#[test]
fn import_keeps_an_active_sidecar_as_a_sidecar_tab() -> crate::history::Result<()> {
    let record = json!({
        "version":1,"restoreEnabled":true,"snapshot":{
            "version":1,"revision":3,"savedAt":7,"layout":{},
            "session":{"activeTabIndex":1,"tabs":[
                {"kind":"blank"}, {"kind":"sidecar","sidecarId":"sidecar-documentation"}
            ]}
        }
    });
    let (_, bytes) =
        import_record(&record, 1, Path::new("unused")).ok_or("SideCar import should succeed")?;
    let snapshot = decode(&bytes).map_err(|_| "invalid imported Rune state")?;
    assert_eq!(snapshot.active, Some(1));
    assert_eq!(
        snapshot.tabs,
        [Tab::Blank, Tab::SideCar("sidecar-documentation".into())]
    );
    Ok(())
}

#[test]
fn import_prioritizes_active_drafts_when_attachments_exceed_rune_capacity()
-> crate::history::Result<()> {
    let active = "ses_zz";
    let rows = json!([{"type":"agent","source":{"type":"agent","name":"reviewer"}}]);
    let mut attachments: BTreeMap<_, _> = (0..MAX_DRAFTS)
        .map(|index| (format!("ses_{index:02}"), rows.clone()))
        .collect();
    attachments.insert(active.into(), rows);
    let record = json!({
        "version":1,"restoreEnabled":true,"snapshot":{
            "version":1,"revision":3,"savedAt":7,
            "layout":{(super::super::PANEL_WIDTH_KEYS[0]):"350"},
            "session":{"activeTabIndex":0,"tabs":[{
                "kind":"workspace","folder":"/project","activeSessionId":active,
                "drafts":{(active):"Review this","ses_23":"Requires an attachment"},
                "attachments":attachments
            }]}
        }
    });
    let (_, bytes) = import_record(&record, 1, Path::new("unused"))
        .ok_or("too many attachments must not discard the whole window")?;
    let snapshot = decode(&bytes).map_err(|_| "invalid imported Rune state")?;
    assert_eq!(snapshot.panel_widths, [Some(350), None]);
    let [Tab::Workspace(tab)] = snapshot.tabs.as_slice() else {
        return Err("missing project".into());
    };
    assert_eq!(tab.attachment_drafts.len(), MAX_DRAFTS);
    assert_eq!(tab.active_session_id.as_deref(), Some(active));
    assert_eq!(tab.drafts[active], "Review this");
    assert_eq!(tab.drafts["ses_23"], "Requires an attachment");
    assert!(tab.attachment_drafts.contains("ses_23"));
    assert!(!tab.attachment_drafts.contains("ses_22"));
    assert!(!tab.attachment_parts[active].restore().1);
    Ok(())
}

#[test]
fn import_retries_when_the_tauri_root_changes_during_partition_reads() -> crate::history::Result<()>
{
    let profile = Profile::new()?;
    profile.fixture()?;
    let source = profile.source();
    let old_partition = profile
        .0
        .join("tauri/partitions/382564ff512e277d7a3e583c69e8669a7006a1b00a5aac2e15409ef92de2c803");
    let next = json!({
        "version":1,"restoreEnabled":true,"snapshot":{
            "version":1,"revision":98,"savedAt":99,"layout":{},
            "session":{"activeTabIndex":0,"tabs":[{
                "kind":"workspace","folder":"/new-project","activeSessionId":"ses_new",
                "drafts":{"ses_new":"Complete draft from new publication"}
            }]}
        }
    });
    let mut publishes = 0;
    let (_, bytes) = read_stable(&source, |path, root| {
        if publishes == 0 {
            let unpublished = profile.0.join("tauri/next.json");
            fs::write(&unpublished, serde_json::to_vec(&next).ok()?).ok()?;
            fs::rename(unpublished, path).ok()?;
            fs::remove_file(&old_partition).ok()?;
            publishes += 1;
        }
        decode_snapshot(path, root)
    })
    .ok_or("stable replacement should be imported")?;
    assert_eq!(publishes, 1);
    let snapshot = decode(&bytes).map_err(|_| "invalid Rune draft")?;
    let [Tab::Workspace(tab)] = snapshot.tabs.as_slice() else {
        return Err("missing project".into());
    };
    assert_eq!(tab.folder, "/new-project");
    assert_eq!(tab.drafts["ses_new"], "Complete draft from new publication");
    Ok(())
}

#[test]
fn repeated_references_do_not_exhaust_the_distinct_partition_budget() -> crate::history::Result<()>
{
    let profile = Profile::new()?;
    let partitions = profile.0.join("tauri/partitions");
    fs::create_dir_all(&partitions)?;
    let first = br#"{"format":2,"draft":"repeated draft"}"#;
    let last = br#"{"format":2,"draft":"late draft"}"#;
    let first_key = sha256_bytes_hex(first);
    let last_key = sha256_bytes_hex(last);
    fs::write(partitions.join(&first_key), first)?;
    fs::write(partitions.join(&last_key), last)?;
    let keys = json!(BTreeSet::from([&first_key, &last_key]));
    let mut graph = Graph::new(&partitions, &keys).ok_or("invalid graph")?;
    for _ in 0..=MAX_KEYS {
        assert_eq!(
            graph
                .read(&first_key)
                .and_then(|row| row["draft"].as_str().map(str::to_owned)),
            Some("repeated draft".to_owned())
        );
    }
    assert_eq!(
        graph
            .read(&last_key)
            .and_then(|row| row["draft"].as_str().map(str::to_owned)),
        Some("late draft".to_owned())
    );
    Ok(())
}

#[test]
fn corrupt_workspace_cannot_materialize_unbounded_repeated_drafts() -> crate::history::Result<()> {
    let profile = Profile::new()?;
    let partitions = profile.0.join("tauri/partitions");
    fs::create_dir_all(&partitions)?;
    let write = |document: Value| -> crate::history::Result<String> {
        let body = serde_json::to_vec(&document)?;
        let key = sha256_bytes_hex(&body);
        fs::write(partitions.join(&key), body)?;
        Ok(key)
    };
    let draft = write(json!({"format":2,"draft":"x".repeat(MAX_DRAFT)}))?;
    let sessions: BTreeMap<_, _> = (0..4096)
        .map(|index| {
            (
                format!("ses_{index}"),
                json!({"documentPartition":draft,"partitionKeys":[draft]}),
            )
        })
        .collect();
    let workspace = write(json!({"format":2,"sessions":sessions}))?;
    let manifest = write(json!({
        "format":2,"session":{"activeTabIndex":0,"tabs":[
            {"kind":"workspace","folder":"/project","workspacePartition":workspace}
        ]}
    }))?;
    let keys = BTreeSet::from([&draft, &workspace, &manifest]);
    let record = json!({
        "version":2,"restoreEnabled":true,"protocolVersion":1,"partitionKeys":keys,
        "snapshot":{"version":2,"revision":0,"savedAt":0,"layout":{},
            "sessionPartition":manifest,"partitionKeys":keys}
    });
    fs::write(profile.source(), serde_json::to_vec(&record)?)?;
    assert!(load(&[profile.source()]).is_none());
    Ok(())
}

#[test]
fn rune_text_budget_keeps_the_window_and_the_active_draft() -> crate::history::Result<()> {
    let active = "ses_active";
    let draft = "x".repeat(MAX_DRAFT);
    let record = json!({
        "version":1,"restoreEnabled":true,"snapshot":{
            "version":1,"revision":3,"savedAt":7,
            "layout":{(super::super::PANEL_WIDTH_KEYS[0]):"350"},
            "session":{"activeTabIndex":0,"tabs":[{
                "kind":"workspace","folder":"/project","activeSessionId":active,
                "drafts":{(active):draft,"ses_1":draft,"ses_2":draft}
            }]}
        }
    });
    let (_, bytes) = import_record(&record, 1, Path::new("unused"))
        .ok_or("text budget should preserve the window")?;
    let snapshot = decode(&bytes).map_err(|_| "invalid imported Rune state")?;
    assert_eq!(snapshot.panel_widths, [Some(350), None]);
    assert_eq!(snapshot.active, Some(0));
    let [Tab::Workspace(tab)] = snapshot.tabs.as_slice() else {
        return Err("missing project".into());
    };
    assert_eq!(tab.drafts[active], draft);
    assert_eq!(tab.drafts.len(), 2);
    Ok(())
}

#[test]
fn malformed_draft_value_does_not_discard_usable_state() -> crate::history::Result<()> {
    let active = "ses_active";
    let record = json!({
        "version":1,"restoreEnabled":true,"snapshot":{
            "version":1,"revision":3,"savedAt":7,
            "layout":{(super::super::PANEL_WIDTH_KEYS[0]):"350"},
            "session":{"activeTabIndex":0,"tabs":[
                {"kind":"workspace","folder":"/first","activeSessionId":active,
                    "drafts":{(active):"restore this"}},
                {"kind":"workspace","folder":"/second","drafts":{"ses_invalid":null}}
            ]}
        }
    });
    let (_, bytes) = import_record(&record, 1, Path::new("unused"))
        .ok_or("malformed draft should preserve the window")?;
    let snapshot = decode(&bytes).map_err(|_| "invalid imported Rune state")?;
    assert_eq!(snapshot.panel_widths, [Some(350), None]);
    assert_eq!(snapshot.active, Some(0));
    let [Tab::Workspace(first), Tab::Workspace(second)] = snapshot.tabs.as_slice() else {
        return Err("missing project".into());
    };
    assert_eq!(first.drafts[active], "restore this");
    assert!(second.drafts.is_empty());
    Ok(())
}

#[test]
fn corrupt_active_child_does_not_prevent_parent_restore() -> crate::history::Result<()> {
    for active in ["ses invalid", "ses_cn_schedule_invalide"] {
        let tab = json!({
            "kind":"workspace", "folder":"/project",
            "activeSessionId":active, "activeParentSessionId":"ses_parent"
        });
        let Some(Tab::Workspace(tab)) = import_tab(&tab, None) else {
            return Err("missing project".into());
        };
        assert_eq!(tab.active_session_id.as_deref(), Some("ses_parent"));
    }
    Ok(())
}

#[test]
fn incomplete_remote_tab_cannot_be_restored_as_local() {
    let remote = json!({
        "kind":"workspace", "folder":"/project", "serverId":"remote-server",
        "workspaceId":"remote_a~ws_1", "drafts":{(NO_SESSION_DRAFT_ID):"remote only"}
    });
    assert!(import_tab(&remote, None).is_none());
    let mut scoped_only = remote;
    if let Some(fields) = scoped_only.as_object_mut() {
        fields.remove("serverId");
    }
    assert!(import_tab(&scoped_only, None).is_none());
}

#[cfg(any(unix, windows))]
#[test]
fn linked_profile_directory_cannot_redirect_import() -> crate::history::Result<()> {
    let profile = Profile::new()?;
    profile.fixture()?;
    let link = profile.0.join("other-profile");
    let target = profile.0.join("tauri");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link)?;
    #[cfg(windows)]
    {
        use std::{os::windows::process::CommandExt, process::Command};
        let result = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .args([&link, &target])
            .creation_flags(0x0800_0000)
            .output()?;
        assert!(result.status.success());
    }
    let redirected = link.join("client-state.json");
    assert!(redirected.is_file());
    assert!(load(&[redirected]).is_none());
    assert!(load(&[profile.source()]).is_some());
    #[cfg(windows)]
    fs::remove_dir(link)?;
    Ok(())
}
