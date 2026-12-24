use super::*;
use crate::{settings::transcript_filters, transport::Event};

#[test]
fn audit_prefs_sidecars_switch_reflects_confirmed_value_after_failed_save() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let saved = json!({"sidecarsOverDirectHttps":true});
        prefs.fixture_server(saved.clone());
        prefs.set_sidecars_over_direct_https(false);
        let write = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(write.body["sidecarsOverDirectHttps"], false);
        write.reply(503, json!({})).await;
        let read = poll_next_request(&mut prefs, &listener).await;
        read.reply(200, saved).await;
        wait_until(|| {
            prefs.poll();
            !prefs.sidecars_over_direct_https_pending()
        })
        .await;
        assert!(prefs.sidecars_over_direct_https());
        prefs.set_sidecars_over_direct_https(false);
        assert!(prefs.sidecars_over_direct_https_pending());
        let retry = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(retry.body, json!({"sidecarsOverDirectHttps":false}));
        retry
            .reply(200, json!({"sidecarsOverDirectHttps":false}))
            .await;
        wait_until(|| prefs.poll()).await;
        assert!(!prefs.sidecars_over_direct_https());
        assert!(!prefs.server.has_unconfirmed());
    });
}

#[test]
fn audit_prefs_reselecting_a_failed_builtin_palette_saves_it_again() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let saved = prefs.saved(Owner::State).unwrap().clone();
        let slate = built_in().iter().find(|p| p.id == "slate").unwrap();
        prefs.set_palette(slate);
        let write = poll_next_request(&mut prefs, &listener).await;
        write.reply(503, json!({})).await;
        let read = poll_next_request(&mut prefs, &listener).await;
        read.reply(200, saved).await;
        wait_until(|| {
            prefs.poll();
            prefs.general_error().is_some()
        })
        .await;
        assert_ne!(prefs.palette_slot(true).unwrap().builtin_id, Some("slate"));
        prefs.set_palette(slate);
        assert!(
            prefs.poll(),
            "reselecting the reverted palette must start a save"
        );
        let retry = request(&listener).await;
        assert_eq!(
            retry.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "slate"
        );
        let saved = retry.body.clone();
        retry.reply(200, saved).await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(prefs.palette_slot(true).unwrap().builtin_id, Some("slate"));
        assert!(prefs.general_error().is_none());
        assert!(!prefs.state.has_unconfirmed());
    });
}

#[test]
fn audit_prefs_queued_usage_hide_preserves_the_last_expansion() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture_atomic().await;
        prefs.fixture_transcript(
            json!({"showUsageMetrics":true,"usageMetricsExpansion":"collapsed"}),
        );
        prefs.set_transcript(Some(Row::Usage), "expanded");
        prefs.set_transcript(Some(Row::Usage), "hidden");
        prefs.set_transcript(Some(Row::UsageVisible), "visible");
        assert_eq!(prefs.usage_visibility(true), "expanded");

        let hide = poll_next_request(&mut prefs, &listener).await;
        let mut saved =
            json!({"settings":{"showUsageMetrics":false,"usageMetricsExpansion":"expanded"}});
        assert_eq!(hide.body, saved);
        hide.reply(200, saved.clone()).await;
        let show = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(show.body, json!({"settings":{"showUsageMetrics":true}}));
        saved["settings"]["showUsageMetrics"] = json!(true);
        show.reply(200, saved).await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(prefs.usage_visibility(false), "expanded");
        assert!(prefs.transcript_error().is_none());
    });
}

#[test]
fn audit_prefs_failed_config_refresh_leaves_editors_recoverable() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.invalidate(Owner::Config);
        let read = poll_next_request(&mut prefs, &listener).await;
        prefs.stage_file_save(json!([]));
        read.reply(503, json!({})).await;
        wait_until(|| prefs.poll()).await;
        assert!(!prefs.shortcuts_pending(), "shortcut editor remains locked");
        assert!(prefs.shortcuts_failed());
        prefs.retry_shortcuts();
        let read = poll_next_request(&mut prefs, &listener).await;
        assert!(
            read.first
                .starts_with("GET /api/storage/config/ui?authoritative=1 ")
        );
        read.reply(200, json!({"settings":{}})).await;
        let write = poll_next_request(&mut prefs, &listener).await;
        let saved = json!({"settings":{"hotkeyOverrides":{"file-save":[]}}});
        assert_eq!(write.body, saved);
        write.reply(200, saved).await;
        wait_until(|| prefs.poll()).await;
        assert!(!prefs.shortcuts_failed() && !prefs.shortcuts_pending());
        assert!(prefs.shortcut("file-save").is_some_and(<[_]>::is_empty));
    });
}

#[test]
fn audit_prefs_failed_config_refresh_leaves_advanced_toggle_recoverable() {
    use crate::settings::advanced::Toggle;

    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.invalidate(Owner::Config);
        let read = poll_next_request(&mut prefs, &listener).await;
        prefs.set_advanced_toggle(Toggle::EmptySessions, false);
        read.reply(503, json!({})).await;
        wait_until(|| prefs.poll()).await;
        assert!(!prefs.advanced_pending(Toggle::EmptySessions));
        assert!(prefs.advanced_failed());
        prefs.retry_advanced();
        let read = poll_next_request(&mut prefs, &listener).await;
        assert!(
            read.first
                .starts_with("GET /api/storage/config/ui?authoritative=1 ")
        );
        read.reply(200, json!({"settings":{"autoCleanupBlankSessions":false}}))
            .await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(prefs.advanced_toggle(Toggle::EmptySessions), Some(false));
        assert!(!prefs.advanced_failed() && !prefs.advanced_pending(Toggle::EmptySessions));
        assert!(!prefs.config.refreshing(), "already saved: no PATCH needed");
    });
}

#[test]
fn message_content_shows_a_failed_save_with_retry() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture_atomic().await;
        prefs.set_transcript(None, "everything");
        let write = poll_next_request(&mut prefs, &listener).await;
        write.reply(503, json!({})).await;
        let read = poll_next_request(&mut prefs, &listener).await;
        read.reply(200, json!({"settings":{}})).await;
        wait_until(|| {
            prefs.poll();
            prefs.transcript_error() == Some("settings.preferenceSaveFailed")
        })
        .await;

        let mut root = crate::init();
        root.phase = crate::Phase::Ready;
        *root.settings.shared.borrow_mut() = prefs;
        let shared = root.settings.shared.clone();
        let mut rt = rune::Runtime::new(
            root,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (960.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.02);
        let click = |rt: &mut rune::Runtime<crate::State>, key: &str| {
            let (x, y) = rt.find(key).expect(key);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
        };
        click(&mut rt, transcript_filters::TRIGGER);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Could not save the preference."), "{tree}");
        click(&mut rt, "filters-retry");
        shared.borrow_mut().poll();
        let reread = request(&listener).await;
        assert!(reread.first.starts_with("GET /api/storage/config/ui"));
    });
}

#[test]
fn message_content_recovers_from_a_transient_outage_on_reconnect_and_reopen() {
    platform::block_on(async {
        let (listener, prefs) = fixture().await;
        let mut root = crate::init();
        *root.settings.shared.borrow_mut() = prefs;
        transcript_filters::open(&mut root);
        assert!(root.settings.shared.borrow().transcript_ready());
        crate::settings::connection_event(&root, &Event::ConnectionLost, true);
        assert!(root.settings.shared.borrow().is_transport_lost());
        assert!(!root.settings.shared.borrow().transcript_ready());

        async fn respond(root: &crate::State, listener: &TcpListener, status: u16) {
            let mut prefs = std::mem::take(&mut *root.settings.shared.borrow_mut());
            let mut config = false;
            let mut state = false;
            for _ in 0..2 {
                let request = poll_next_request(&mut prefs, listener).await;
                let body = match request.first.as_str() {
                    "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" if !config => {
                        config = true;
                        json!({"settings":{"locale":"en"}})
                    }
                    "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" if !state => {
                        state = true;
                        json!({"appearancePreferences":{"mode":"system"}})
                    }
                    other => panic!("unexpected request: {other}"),
                };
                request.reply(status, body).await;
            }
            wait_until(|| {
                prefs.poll();
                !prefs.config.refreshing() && !prefs.state.refreshing()
            })
            .await;
            *root.settings.shared.borrow_mut() = prefs;
        }

        crate::settings::connection_event(&root, &Event::AgentHint(true), true);
        assert!(root.settings.shared.borrow().is_transport_lost());
        respond(&root, &listener, 200).await;
        assert!(root.settings.shared.borrow().transcript_ready());

        // A second interruption may leave an unavailable config read even after the host
        // reports recovery. Reopening retries on demand and a failed read keeps writes guarded.
        crate::settings::connection_event(&root, &Event::ConnectionLost, true);
        crate::settings::connection_event(&root, &Event::AgentHint(true), true);
        respond(&root, &listener, 502).await;
        assert_eq!(
            root.settings.shared.borrow().transcript_error(),
            Some("remoteRestore.unreachable")
        );
        assert!(!root.settings.shared.borrow().transcript_ready());

        transcript_filters::close(&mut root);
        transcript_filters::open(&mut root);
        assert!(root.settings.shared.borrow().is_transport_lost());
        respond(&root, &listener, 200).await;
        let prefs = root.settings.shared.borrow();
        assert!(!prefs.is_transport_lost());
        assert!(prefs.transcript_ready());
        assert_eq!(prefs.transcript_error(), None);
    });
}

#[test]
fn retry_cannot_replay_an_expansion_superseded_by_the_usage_command() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture_atomic().await;
        let before =
            json!({"settings":{"showUsageMetrics":true,"usageMetricsExpansion":"collapsed"}});
        prefs.fixture_config_doc(before.clone());
        prefs.set_transcript(Some(Row::Usage), "expanded");
        let patch = poll_next_request(&mut prefs, &listener).await;
        assert!(patch.first.starts_with("PATCH "));
        patch.reply(502, json!({})).await;
        let read = poll_next_request(&mut prefs, &listener).await;
        assert!(read.first.starts_with("GET "));
        read.reply(200, before).await;
        wait_until(|| {
            prefs.poll();
            prefs.transcript_error() == Some("settings.preferenceSaveFailed")
        })
        .await;

        prefs.set_transcript(Some(Row::UsageVisible), "hidden");
        let patch = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(patch.body, json!({"settings":{"showUsageMetrics":false}}));
        patch
            .reply(
                200,
                json!({"settings":{
                    "showUsageMetrics":false, "usageMetricsExpansion":"collapsed"
                }}),
            )
            .await;
        wait_until(|| {
            prefs.poll();
            prefs.transcript_mode(Row::Usage, false) == "hidden"
        })
        .await;
        prefs.retry_transcript();
        assert!(prefs.transcript_error().is_none());
        prefs.poll();
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
}

#[test]
fn retry_can_show_thinking_without_replacing_a_newer_default_expansion() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture_atomic().await;
        let before = json!({"settings":{
            "showThinkingBlocks":false, "thinkingBlocksExpansion":"collapsed",
            "toolCallExpansionDefaults":{"preset":"custom","thinking":"collapsed"}
        }});
        prefs.fixture_config_doc(before.clone());
        prefs.set_transcript(Some(Row::Thinking), "collapsed");
        poll_next_request(&mut prefs, &listener)
            .await
            .reply(502, json!({}))
            .await;
        poll_next_request(&mut prefs, &listener)
            .await
            .reply(200, before.clone())
            .await;
        wait_until(|| {
            prefs.poll();
            prefs.transcript_error() == Some("settings.preferenceSaveFailed")
        })
        .await;

        prefs.set_transcript(Some(Row::ThinkingDefault), "expanded");
        let patch = poll_next_request(&mut prefs, &listener).await;
        assert!(patch.body["settings"].get("showThinkingBlocks").is_none());
        let mut saved = before;
        saved["settings"]["thinkingBlocksExpansion"] = json!("expanded");
        saved["settings"]["toolCallExpansionDefaults"]["thinking"] = json!("expanded");
        patch.reply(200, saved.clone()).await;
        wait_until(|| {
            prefs.poll();
            prefs.transcript_mode(Row::ThinkingDefault, false) == "expanded"
        })
        .await;

        prefs.retry_transcript();
        poll_next_request(&mut prefs, &listener)
            .await
            .reply(200, saved.clone())
            .await;
        let retry = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(retry.body, json!({"settings":{"showThinkingBlocks":true}}));
        saved["settings"]["showThinkingBlocks"] = json!(true);
        retry.reply(200, saved).await;
        wait_until(|| {
            prefs.poll();
            prefs.transcript_mode(Row::Thinking, false) == "expanded"
                && prefs.transcript_error().is_none()
        })
        .await;
    });
}

#[test]
fn preset_retry_keeps_confirmed_usage_expansion_when_the_visibility_command_hid_it() {
    platform::block_on(async {
        for retry_show in [false, true] {
            let (listener, mut prefs) = fixture_atomic().await;
            let before =
                json!({"settings":{"showUsageMetrics":true,"usageMetricsExpansion":"collapsed"}});
            prefs.fixture_config_doc(before.clone());
            prefs.set_transcript(None, "minimal");
            poll_next_request(&mut prefs, &listener)
                .await
                .reply(502, json!({}))
                .await;
            poll_next_request(&mut prefs, &listener)
                .await
                .reply(200, before)
                .await;
            wait_until(|| {
                prefs.poll();
                prefs.transcript_error() == Some("settings.preferenceSaveFailed")
            })
            .await;

            prefs.set_transcript(Some(Row::Usage), "expanded");
            let expanded = json!({"settings":{
                "showUsageMetrics":true, "usageMetricsExpansion":"expanded"
            }});
            poll_next_request(&mut prefs, &listener)
                .await
                .reply(200, expanded)
                .await;
            wait_until(|| {
                prefs.poll();
                prefs.transcript_mode(Row::Usage, false) == "expanded"
            })
            .await;

            prefs.set_transcript(Some(Row::UsageVisible), "hidden");
            let hidden = json!({"settings":{
                "showUsageMetrics":false, "usageMetricsExpansion":"expanded"
            }});
            poll_next_request(&mut prefs, &listener)
                .await
                .reply(200, hidden.clone())
                .await;
            wait_until(|| {
                prefs.poll();
                prefs.transcript_mode(Row::Usage, false) == "hidden"
            })
            .await;

            if retry_show {
                prefs.set_transcript(Some(Row::Usage), "expanded");
                let patch = poll_next_request(&mut prefs, &listener).await;
                assert_eq!(patch.body["settings"]["showUsageMetrics"], true);
                patch.reply(502, json!({})).await;
                poll_next_request(&mut prefs, &listener)
                    .await
                    .reply(200, hidden.clone())
                    .await;
                wait_until(|| {
                    prefs.poll();
                    !prefs.config.refreshing()
                })
                .await;
            }
            prefs.retry_transcript();
            let retry = poll_next_request(&mut prefs, &listener).await;
            assert!(retry.first.starts_with("GET "));
            retry.reply(200, hidden).await;
            let preset = poll_next_request(&mut prefs, &listener).await;
            assert!(preset.first.starts_with("PATCH "));
            let preset_snapshot = preset.body.clone();
            preset.reply(200, preset_snapshot.clone()).await;
            let rows = poll_next_request(&mut prefs, &listener).await;
            assert_eq!(
                rows.body,
                json!({"settings":{
                    "showUsageMetrics":retry_show, "usageMetricsExpansion":"expanded"
                }})
            );
            if !retry_show {
                rows.reply(502, json!({})).await;
                poll_next_request(&mut prefs, &listener)
                    .await
                    .reply(200, preset_snapshot.clone())
                    .await;
                wait_until(|| {
                    prefs.poll();
                    prefs.transcript_error() == Some("settings.preferenceSaveFailed")
                })
                .await;
                prefs.set_transcript(Some(Row::Usage), "collapsed");
                let newest = poll_next_request(&mut prefs, &listener).await;
                assert_eq!(
                    newest.body["settings"]["usageMetricsExpansion"],
                    "collapsed"
                );
                let mut settled = preset_snapshot;
                settled["settings"]["showUsageMetrics"] = json!(true);
                newest.reply(200, settled).await;
                wait_until(|| {
                    prefs.poll();
                    prefs.transcript_mode(Row::Usage, false) == "collapsed"
                })
                .await;
                prefs.retry_transcript();
                prefs.poll();
                assert!(
                    timeout(Duration::from_millis(100), listener.accept())
                        .await
                        .is_err()
                );
                continue;
            }
            let mut settled = preset_snapshot;
            settled["settings"]["showUsageMetrics"] = json!(retry_show);
            settled["settings"]["usageMetricsExpansion"] = json!("expanded");
            rows.reply(200, settled).await;
            wait_until(|| {
                prefs.poll();
                !prefs.config.refreshing() && prefs.transcript_error().is_none()
            })
            .await;
        }
    });
}
