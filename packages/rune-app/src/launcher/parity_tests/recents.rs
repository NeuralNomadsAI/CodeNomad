use super::*;
use crate::{
    files::test_http::{Http, Request},
    launcher::{self, recent},
    platform, settings, strings,
};
use codenomad_client::bounded;
use serde_json::json;

async fn recent_patch(http: &Http, current: serde_json::Value) -> Request {
    let mut request = http.accept().await;
    if request.header.starts_with("GET /api/storage/state/ui") {
        request.reply(200, current).await;
        request = http.accept().await;
    }
    assert!(request.header.starts_with("PATCH /api/storage/state/ui"));
    request
}

#[test]
fn selection_local_open_preserves_other_windows_recent() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = base_home_state();
        s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
        settings::fixture_state(&mut s, json!({"recentFolders":[]}));
        // Another window has already saved /a since this window read its history.
        let current = json!({"recentFolders":[{"path":"/a","lastAccessed":10}]});
        launcher::menus::remember_recent(&mut s, "/b", 20);
        let request = recent_patch(&http, current).await;
        let rows = request.body["recentFolders"].as_array().unwrap();
        assert!(rows.iter().any(|r| r["path"] == "/b"));
        assert!(rows.iter().any(|r| r["path"] == "/a"), "lost /a: {rows:?}");
    });
}

async fn recent_snapshot(read: Request, revision: &str, doc: &serde_json::Value) {
    assert!(
        read.header
            .starts_with("GET /api/storage/state/ui?authoritative=1 ")
    );
    let header = format!(
        "HTTP/1.1 200 OK\r\nX-CodeNomad-Recent-Folders-Revision: {revision}\r\nConnection: close\r\n\r\n"
    );
    read.send(&header, doc.to_string().as_bytes()).await;
}

#[test]
fn concurrent_recent_opens_rebase_only_after_a_refused_replacement() {
    use launcher::menus::remember_recent;

    platform::block_on(async {
        let http = Http::new().await;
        let initial = json!({"recentFolders":[]});
        let mut a = base_home_state();
        let mut b = base_home_state();
        for s in [&mut a, &mut b] {
            s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
            settings::fixture_state(s, initial.clone());
        }
        remember_recent(&mut a, "/a", 10);
        let one = http.accept().await;
        remember_recent(&mut b, "/b", 20);
        let two = http.accept().await;
        recent_snapshot(one, "initial", &initial).await;
        let first = http.accept().await;
        recent_snapshot(two, "initial", &initial).await;
        let second = http.accept().await;
        let saved = first.body.clone();
        assert_eq!(saved["recentFolders"][0]["path"], "/a");
        first.reply(200, saved.clone()).await;
        let mut last = second;
        if last
            .header
            .contains("x-codenomad-recent-folders-revision: initial")
        {
            last.reply(412, json!({})).await;
            recent_snapshot(http.accept().await, "after-a", &saved).await;
            last = http.accept().await;
            assert!(
                last.header
                    .contains("x-codenomad-recent-folders-revision: after-a")
            );
        }
        assert_eq!(
            last.body["recentFolders"],
            json!([
                {"path":"/b","lastAccessed":20}, {"path":"/a","lastAccessed":10}
            ])
        );
        let accepted = last.body.clone();
        last.reply(200, accepted.clone()).await;
        settle_recent(&mut b).await;
        assert_eq!(
            settings::recent_folders_raw(&b).unwrap(),
            accepted["recentFolders"].as_array().unwrap().clone()
        );
    });
}

async fn settle_recent(s: &mut State) {
    crate::files::test_http::wait(async {
        while !launcher::menus::poll_recent_save(s) {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[test]
fn recent_conflict_never_falls_back_to_an_unconditional_or_partial_write() {
    platform::block_on(async {
        for reply in ["legacy", "partial", "malformed", "uncertain", "conflict"] {
            let http = Http::new().await;
            let mut s = base_home_state();
            s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
            let initial = json!({"recentFolders":[]});
            settings::fixture_state(&mut s, initial.clone());
            launcher::menus::remember_recent(&mut s, "/a", 10);
            recent_snapshot(http.accept().await, "first", &initial).await;
            let patch = http.accept().await;
            if reply == "uncertain" {
                patch.reply(503, json!({})).await;
            } else {
                patch.reply(412, json!({})).await;
                let read = http.accept().await;
                match reply {
                    "legacy" => read.reply(200, initial).await,
                    "partial" => read.send(
                        "HTTP/1.1 206 Partial Content\r\nX-CodeNomad-Recent-Folders-Revision: new\r\nConnection: close\r\n\r\n",
                        br#"{"recentFolders":[]}"#,
                    ).await,
                    "malformed" => recent_snapshot(read, "new", &json!({"recentFolders":{}})).await,
                    _ => {
                        recent_snapshot(read, "second", &initial).await;
                        http.accept().await.reply(412, json!({})).await;
                        recent_snapshot(http.accept().await, "third", &initial).await;
                        http.accept().await.reply(412, json!({})).await;
                    }
                }
            }
            settle_recent(&mut s).await;
            http.quiet().await;
        }
    });
}

#[test]
fn uncertain_recent_write_is_not_replayed_by_a_queued_open() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = base_home_state();
        s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
        let initial = json!({"recentFolders":[]});
        settings::fixture_state(&mut s, initial.clone());
        launcher::menus::remember_recent(&mut s, "/a", 10);
        let first = recent_patch(&http, initial.clone()).await;
        launcher::menus::remember_recent(&mut s, "/b", 20);
        first.reply(503, json!({})).await;
        settle_recent(&mut s).await;
        // The server may have applied /a and subsequently removed it.
        let second = recent_patch(&http, initial).await;
        assert_eq!(
            second.body["recentFolders"],
            json!([{"path":"/b","lastAccessed":20}])
        );
    });
}

#[test]
fn selection_queued_sidecar_removal_is_sent_or_reports_failure() {
    let mut s = base_home_state();
    settings::fixture_state(&mut s, json!({"sidecarRecents":{"docs":1}}));
    let (out, rx) = bounded(1);
    let l = s.screen.launcher_mut().unwrap();
    let host = l.connection.as_ref().unwrap().client_id.clone();
    l.sidecar_recent_save_job = Some((host, false, rx));
    launcher::remove_sidecar_recent(&mut s, "docs", &mut rune::Tx::default());
    assert!(
        !settings::sidecar_recents_raw(&s)
            .unwrap()
            .contains_key("docs")
    );
    out.try_send(codenomad_client::settings::PatchOutcome::Uncertain)
        .unwrap();
    assert!(launcher::menus::poll_sidecar_recent_save(&mut s));
    assert!(
        s.screen
            .launcher()
            .unwrap()
            .sidecar_recent_save_job
            .is_some()
            || s.notifications
                .queued_messages()
                .iter()
                .any(|(cat, _)| *cat == shell::notifications::Category::Settings),
        "the queued removal was dropped without reporting a failure"
    );
}

#[test]
fn review_window_queued_sidecar_removal_failure_reaches_host_after_server_switch() {
    platform::block_on(async {
        let host = Http::new().await;
        let mut s = base_home_state();
        s.screen.launcher_mut().unwrap().connection = Some(host.backend.clone());
        settings::notification_fixture_for(&s, host.backend.clone(), json!({"settings":{}}));
        settings::fixture_state(&mut s, json!({"sidecarRecents":{"docs":1}}));
        launcher::remember_sidecar_recent(&mut s, "tools", 2);
        let pending = host.accept().await;
        assert_eq!(pending.body["sidecarRecents"], json!({"tools":2}));
        let mut tx = rune::Tx::default();
        launcher::remove_sidecar_recent(&mut s, "docs", &mut tx);

        let remote = launcher::saved_server::Selection::fixture_connected(
            serde_json::from_value(json!({
                "id":"studio", "name":"Studio", "baseUrl":"https://studio.test"
            }))
            .unwrap(),
            Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
            "remote".into(),
        );
        assert!(launcher::saved_server::activate(
            s.screen.launcher_mut().unwrap(),
            Some(remote),
        ));
        pending.reply(500, json!({})).await;
        crate::files::test_http::wait(async {
            while !launcher::menus::poll_sidecar_recent_save(&mut s) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        shell::notifications::poll(&mut s, &mut tx);
        let failure = strings::with_locale(settings::app_locale(&s), || {
            strings::t("settings.preferenceSaveFailed")
        });
        assert!(
            shell::notifications::test_update_bubbles(&s)
                .iter()
                .any(|(body, _)| *body == failure),
            "no removal failure reached the host notification bubble"
        );
    });
}

#[test]
fn selection_legacy_recent_can_be_removed_by_exact_path() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = base_home_state();
        let path = "~/old";
        s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
        let sibling = json!({"path":"~/Old","lastAccessed":9});
        let current = json!({"recentFolders":[{"path":path,"lastAccessed":10},sibling]});
        settings::fixture_state(&mut s, current.clone());
        let visible = |s: &State| {
            recent::collect_recent_entries(s)
                .iter()
                .any(|e| e.path == path)
        };
        assert!(visible(&s));
        launcher::remove_recent(&mut s, path, &mut rune::Tx::default());
        assert!(!visible(&s));
        let request = recent_patch(&http, current).await;
        assert_eq!(request.body["recentFolders"], json!([sibling]));
    });
}

#[test]
fn recents_deduplicate_open_elsewhere_and_exclude_temporary_projects() {
    strings::with_locale("fr", || {
        let mut s = base_home_state();
        let alpha = Project {
            id: "p-alpha".into(),
            path: "/Users/alice/work/alpha".into(),
            temporary: false,
        };
        let beta_one = Project {
            id: "p-beta-1".into(),
            path: "/Users/alice/work/beta".into(),
            temporary: false,
        };
        let beta_two = Project {
            id: "p-beta-2".into(),
            path: "/Users/alice/work/beta/".into(),
            temporary: false,
        };
        let unregistered = Project {
            id: "p-synthetic".into(),
            path: "/srv/unregistered/synthetic".into(),
            temporary: false,
        };
        let temp_proj = Project {
            id: "p-temp".into(),
            path: "/Users/alice/.config/codenomad/temporary-workspaces/20261121-195300-abcd".into(),
            temporary: true,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.projects = vec![alpha, beta_one, beta_two, unregistered, temp_proj];
        }
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 9000 },
                    { "path": "/Users/alice/work/beta", "lastAccessed": 8000 },
                    { "path": "/Users/alice/work/beta/", "lastAccessed": 7000 },
                    { "path": "/Users/alice/.config/codenomad/temporary-workspaces/20261121-195300-abcd", "lastAccessed": 1_763_754_780_000u64 }
                ]
            }),
        );

        let entries = recent::collect_recent_entries(&s);
        // Unregistered server project ("synthetic") must NOT appear in recents.
        // Duplicate "beta" entries / server instances must collapse into one row.
        assert_eq!(entries.len(), 2, "entries={entries:?}");
        assert!(
            !entries.iter().any(|e| e.path.contains("synthetic")),
            "unregistered server project must not pollute recents"
        );

        let alpha_entry = entries.iter().find(|e| e.path.ends_with("/alpha")).unwrap();
        assert!(alpha_entry.open_tab_key.is_some());
        assert!(!alpha_entry.open_elsewhere);

        let beta_entry = entries.iter().find(|e| e.path.ends_with("/beta")).unwrap();
        assert!(beta_entry.open_tab_key.is_none());
        assert!(
            beta_entry.open_elsewhere,
            "beta open on server outside current window must be marked open_elsewhere"
        );

        assert!(
            !entries
                .iter()
                .any(|e| e.path.contains("temporary-workspaces"))
        );

        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let elements = rt.elements();
        let find_el = |key: &str| {
            elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
        };

        // OUVERT badge renders for current-window tab only.
        let _ = find_el(&recent::open_badge_key("/Users/alice/work/alpha"));

        // Beta is open elsewhere -> NO OUVERT badge, YES green status dot + description.
        assert!(
            rt.find(&recent::open_badge_key("/Users/alice/work/beta"))
                .is_none()
        );
        assert!(
            elements
                .iter()
                .any(|n| n.key.as_deref() == Some("project-p-beta-1-open-elsewhere")),
            "beta must render green open-elsewhere status dot"
        );
        let beta_row = find_el("project-p-beta-1");
        assert_eq!(
            beta_row.description.as_deref(),
            Some(strings::t("folderSelection.recent.openElsewhere"))
        );
    });
}
