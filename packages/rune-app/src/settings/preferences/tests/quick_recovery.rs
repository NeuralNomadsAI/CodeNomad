use super::*;
use crate::{settings::transcript_filters, transport::Event};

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
