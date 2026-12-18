use super::*;
use crate::{files::test_http::Http, strings::t};
use codenomad_client::plugins::Scope;
use rune::{Env, Runtime};

#[test]
fn unseen_acknowledged_install_stays_visible_past_120s_until_loaded_or_removed() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // POST /plugin-sources succeeds, then reconciliation GET fails (never saw configured_sources).
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/slow@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(
                200,
                json!({ "scope": "global", "spec": "@acme/slow@1.0.0", "reloadPending": true }),
            )
            .await;
        poll_until(&mut s, 10.0, |s| s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(500, json!({ "error": "temporary" }))
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.reading() && s.status_services.plugins.failed
        });

        // Crossing 120s MUST keep the unseen install visible as Not confirmed + Refresh.
        assert!(poll_at(&mut s, 131.0));
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert_eq!(
            s.status_services.plugins.pending_specs_for(snap),
            vec!["@acme/slow@1.0.0"]
        );
        assert!(
            !s.status_services
                .plugins
                .is_install_pending("/repo/a", "@acme/slow@1.0.0")
        );

        // Once seen in configured_sources, a subsequent GET omitting it prunes it.
        s.status_services.plugins.request_refresh();
        assert!(poll_at(&mut s, 132.0));
        let mut with_slow = sample_controls_snapshot("/repo/a", false, false, Some(REV_A));
        with_slow["configured"]["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "target": "@acme/slow@1.0.0",
                "scope": "global",
                "path": "/home/opencode.jsonc",
                "entryIndex": 1,
                "expectedRevision": REV_A
            }));
        http.accept().await.reply(200, with_slow).await;
        poll_until(&mut s, 132.0, |s| !s.status_services.plugins.reading());
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert_eq!(
            s.status_services.plugins.pending_specs_for(snap),
            vec!["@acme/slow@1.0.0"]
        );

        s.status_services.plugins.request_refresh();
        assert!(poll_at(&mut s, 133.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 133.0, |s| !s.status_services.plugins.reading());
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert!(s.status_services.plugins.pending_specs_for(snap).is_empty());
    });
}

#[test]
fn expired_reconciled_pending_install_not_in_configured_sources_stops_rendering() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // Add succeeds, then reconciliation GET succeeds WITHOUT the spec (e.g. removed elsewhere).
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/removed-elsewhere@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(
                200,
                json!({ "scope": "global", "spec": "@acme/removed-elsewhere@1.0.0", "reloadPending": true }),
            )
            .await;
        poll_until(&mut s, 10.0, |s| s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.write_unconfirmed
        });

        // Inside the 120s pending window, the spec renders as Installing.
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert_eq!(
            s.status_services.plugins.pending_specs_for(snap),
            vec!["@acme/removed-elsewhere@1.0.0"]
        );
        assert!(
            s.status_services
                .plugins
                .is_install_pending("/repo/a", "@acme/removed-elsewhere@1.0.0")
        );

        // Once the 120s window closes, the unconfigured spec is pruned instead of lingering as Not confirmed.
        assert!(poll_at(&mut s, 131.0));
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert!(
            s.status_services.plugins.pending_specs_for(snap).is_empty(),
            "expired reconciled spec absent from configured_sources must stop rendering"
        );
        assert!(s.status_services.plugins.pending_installs.is_empty());
    });
}

#[test]
fn failed_remove_preserves_pending_install_fences_move_and_ui_guards_stay_valid() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());

        let mut s = init_folded();
        s.status_services.plugins.expanded = true;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        assert!(poll_at(&mut s, 1.0));

        // Initial snapshot with:
        // - two duplicate global declarations of "@acme/dup" (entryIndex 0 & 1)
        // - an unmatched local-path source "/tmp/local-plugin.ts"
        // - the default runtime package "@acme/plugin"
        let snap_body = || {
            let mut snap = sample_controls_snapshot("/repo", false, false, Some(REV_A));
            snap["configured"]["sources"] = json!([
                { "scope": "global", "target": "@acme/dup", "entryIndex": 0, "path": "/home/u/.config/opencode/opencode.json", "expectedRevision": REV_A },
                { "scope": "global", "target": "@acme/dup", "entryIndex": 1, "path": "/home/u/.config/opencode/opencode.json", "expectedRevision": REV_A },
                { "scope": "project", "target": "/tmp/local-plugin.ts", "entryIndex": 0, "path": "/repo/opencode.json", "expectedRevision": REV_A }
            ]);
            snap
        };
        http.accept().await.reply(200, snap_body()).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // 1. Add "@acme/dup" to pending_installs, then attempt removal that fails with 422 dependent-rule.
        //    pending_installs must be preserved on failed DELETE and feedback_error must surface dependentRule.
        s.status_services
            .plugins
            .pending_installs
            .push(super::super::plugins::PendingInstall {
                directory: "/repo".into(),
                scope: Scope::Global,
                spec: "@acme/dup".into(),
                started_at: 1.0,
                expired_notified: false,
                seen_in_snapshot: true,
                reconciled: true,
            });
        let removal = codenomad_client::plugins::RemovalTarget {
            scope: Scope::Global,
            target: "@acme/dup".into(),
            entry_index: Some(0),
            path: Some("/home/u/.config/opencode/opencode.json".into()),
            expected_revision: REV_A.into(),
        };
        let mut tx = Tx::default();
        s.status_services.plugins.request_remove_confirm(
            removal.clone(),
            "plugin-remove-global-@acme/dup".into(),
            &mut tx,
        );
        assert!(poll_at(&mut s, 1.7));
        let wake = s.wake.clone();
        s.status_services.plugins.confirm_and_remove(&wake);
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /api/workspaces/owned/plugin-sources")
        );
        req.reply(
            422,
            json!({ "error": "Plugin source update refused", "code": "dependent-rule" }),
        )
        .await;
        poll_until(&mut s, 1.8, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        assert!(
            s.status_services
                .plugins
                .pending_installs
                .iter()
                .any(|item| item.spec == "@acme/dup"),
            "failed DELETE must preserve pending_installs entry"
        );
        let expected_err = t("instanceServiceStatus.plugins.sources.errors.dependentRule")
            .replace("{name}", "@acme/dup")
            .replace("{scope}", t(Scope::Global.i18n_key()));
        assert_eq!(
            s.status_services.plugins.feedback_error.as_deref(),
            Some(expected_err.as_str()),
            "dependent-rule must surface localized dependentRule error"
        );
        // Complete post-error reconcile GET.
        http.accept().await.reply(200, snap_body()).await;
        poll_until(&mut s, 1.8, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.write_unconfirmed
        });

        // 2. Late failed DELETE and package action after location_moved() must not leak feedback_error.
        s.status_services.plugins.request_remove_confirm(
            removal.clone(),
            "plugin-remove-global-@acme/dup".into(),
            &mut tx,
        );
        assert!(poll_at(&mut s, 2.5));
        let wake = s.wake.clone();
        s.status_services.plugins.confirm_and_remove(&wake);
        let del_req = http.accept().await;
        assert!(
            del_req
                .header
                .starts_with("DELETE /api/workspaces/owned/plugin-sources")
        );

        s.status_services.plugins.location_moved();
        s.status_services.plugins.feedback_error = None;
        del_req.reply(503, json!({ "error": "unavailable" })).await;
        poll_until(&mut s, 2.6, |s| !s.status_services.plugins.write_active);
        assert!(
            s.status_services.plugins.feedback_error.is_none(),
            "stale failed DELETE after location move must not overwrite feedback_error"
        );

        // Reconnect and confirm snapshot so we can test package action move fence too.
        s.status_services.plugins.online(true);
        assert!(poll_at(&mut s, 3.0));
        let mut saw_snap = false;
        while !saw_snap {
            let req = http.accept().await;
            if req.header.contains("/api/session/") {
                req.reply(
                    200,
                    json!({ "data": { "id": "session", "location": { "directory": "/repo" } } }),
                )
                .await;
            } else {
                saw_snap = true;
                req.reply(200, snap_body()).await;
            }
        }
        poll_until(&mut s, 3.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.mutations_locked()
        });

        let wake = s.wake.clone();
        s.status_services
            .plugins
            .run_package("@acme/plugin".into(), false, &wake);
        let pkg_req = http.accept().await;
        assert!(pkg_req.header.contains("/api/plugin/check"));
        s.status_services.plugins.location_moved();
        s.status_services.plugins.feedback_error = None;
        pkg_req.reply(503, json!({ "error": "down" })).await;
        poll_until(&mut s, 3.1, |s| {
            !s.status_services.plugins.package_busy("@acme/plugin")
        });
        assert!(
            s.status_services.plugins.feedback_error.is_none(),
            "stale failed package action after location move must not overwrite feedback_error"
        );

        // 3. UI checks:
        //    - Add Plugin Close button stays enabled when mutations are locked (write_unconfirmed) and !write_active.
        //    - Unmatched LocalPath source uses source.local + sources.unconfirmed details.
        //    - Duplicate (scope, target) removals get distinct menu keys.
        s.status_services.plugins.online(true);
        s.status_services.plugins.open_add();
        layout::with_source_palette(|| {
            let is_disabled = |el: &rune::rune_json::Value| {
                el["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "disabled"))
            };
            let mut rt = Runtime::new(s, render, (360.0, 720.0), Env::new(false, 1.0));
            rt.frame(4.0);
            let tree = rt.accessibility_json();
            let close = node(&tree, "plugins-add-close").expect("add close button");
            assert!(
                !is_disabled(close),
                "Add Plugin Close button must stay enabled while write_unconfirmed/locked: {close}"
            );

            let local_row = node(&tree, "plugin-src-/tmp/local-plugin.ts").expect("local row");
            let expected_local = t("instanceServiceStatus.plugins.source.local")
                .replace("{source}", "/tmp/local-plugin.ts");
            let desc = local_row["description"].as_str().unwrap_or_default();
            assert!(
                desc.contains(&expected_local),
                "local unmatched source must use source.local copy: {desc}"
            );
            assert!(
                desc.contains(t("instanceServiceStatus.plugins.sources.unconfirmed")),
                "unconfirmed unmatched source must include sources.unconfirmed detail: {desc}"
            );

            // Opening the overflow menu for "@acme/dup" renders a modal menu; verify distinct keys.
            rt.update(|s, _| {
                s.status_services.plugins.open_overflow_key = Some("src:@acme/dup".into());
            });
            rt.frame(4.1);
            let menu_tree = rt.accessibility_json();
            assert!(
                node(&menu_tree, "plugin-remove-global-@acme/dup").is_some(),
                "first duplicate removal keeps base key: {menu_tree}"
            );
            assert!(
                node(&menu_tree, "plugin-remove-global-@acme/dup#1").is_some(),
                "second duplicate removal must get disambiguated #entry_index key: {menu_tree}"
            );
        });
    });
}
