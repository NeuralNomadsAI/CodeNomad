use super::*;

#[test]
fn settings_uses_separate_owners_and_reads_back_an_uncertain_write_once() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        let mut prefs = Preferences::default();
        let (wake, wakes) = bounded(8);
        prefs.main_wake = Some(std::sync::Arc::new(move || {
            let _ = wake.try_send(());
        }));
        prefs.bind(Some(backend));
        assert!(prefs.poll());
        for _ in 0..2 {
            let request = request(&listener).await;
            let data = match request.first.as_str() {
                "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" => {
                    json!({"settings":{"locale":"en"}})
                }
                "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" => {
                    json!({"appearancePreferences":{"mode":"system","light":{"scheme":{"id":"linen"}},"dark":{"scheme":{"id":"slate"}}}})
                }
                other => panic!("unexpected initial request {other}"),
            };
            request.reply(200, data).await;
        }
        for _ in 0..2 {
            timeout(Duration::from_secs(30), wakes.recv())
                .await
                .unwrap()
                .unwrap();
        }
        assert!(prefs.poll());
        assert_eq!(prefs.locale(), Some("en"));
        assert_eq!(prefs.palette(false).map(|p| p.id), Some("linen"));
        assert_eq!(prefs.palette(true).map(|p| p.id), Some("slate"));
        prefs.set_mode("dark");
        assert!(prefs.poll());
        let write = request(&listener).await;
        assert_eq!(write.first, "PATCH /api/storage/state/ui HTTP/1.1");
        assert_eq!(write.body, json!({"appearancePreferences":{"mode":"dark"}}));
        write.reply(503, json!({})).await;
        let read = request(&listener).await;
        assert_eq!(
            read.first,
            "GET /api/storage/state/ui?authoritative=1 HTTP/1.1"
        );
        read.reply(503, json!({})).await;
        timeout(Duration::from_secs(30), wakes.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        assert_eq!(prefs.error(), Some("settings.preferenceSaveFailed"));
        assert_eq!(prefs.mode(), "system");
        assert_eq!(prefs.palette(true).map(|p| p.id), Some("slate"));
        assert!(!prefs.palette_ready());
        prefs.set_locale("he");
        assert!(prefs.poll());
        let write = request(&listener).await;
        assert_eq!(write.first, "PATCH /api/storage/config/ui HTTP/1.1");
        assert_eq!(write.body, json!({"settings":{"locale":"he"}}));
        write.reply(200, json!({"settings":{"locale":"he"}})).await;
        timeout(Duration::from_secs(30), wakes.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        assert_eq!(prefs.locale(), Some("he"));
        assert!(!prefs.poll());
    });
}

#[test]
fn settings_failed_readback_keeps_the_unsent_palette_parked_until_fresh_authority() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        let mut prefs = Preferences {
            backend: Some(backend),
            ..Preferences::default()
        };
        prefs.fixture();
        let palette = |id| built_in().iter().find(|p| p.id == id).unwrap();
        let (signal, completed) = bounded(4);
        prefs.main_wake = Some(std::sync::Arc::new(move || {
            let _ = signal.try_send(());
        }));
        prefs.set_palette(palette("slate"));
        prefs.poll();
        let patch = request(&listener).await;
        assert_eq!(
            patch.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "slate"
        );
        prefs.set_palette(palette("basalt"));
        drop(patch);
        let read = request(&listener).await;
        assert!(read.first.starts_with("GET "));
        read.reply(503, json!({})).await;
        timeout(Duration::from_secs(30), completed.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        assert!(prefs.state.read_failed());
        assert!(
            !prefs.state.write_failed(),
            "the failed write belongs to the superseded palette"
        );
        assert!(
            timeout(Duration::from_millis(60), listener.accept())
                .await
                .is_err(),
            "do not replay the uncertain or dispatch the queued PATCH"
        );
        assert_eq!(prefs.palette_display(true).map(|p| p.id), Some("basalt"));
        prefs.invalidate(Owner::State);
        prefs.poll();
        let read = request(&listener).await;
        assert!(read.first.starts_with("GET "));
        read.reply(
            200,
            json!({"appearancePreferences":{"mode":"system","dark":{"scheme":{"id":"slate"}}}}),
        )
        .await;
        timeout(Duration::from_secs(30), completed.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        let queued = request(&listener).await;
        assert!(queued.first.starts_with("PATCH "));
        assert_eq!(
            queued.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "basalt"
        );
        queued
            .reply(
                200,
                json!({"appearancePreferences":{"dark":{"scheme":{"id":"basalt","appearance":"dark"}}}}),
            )
            .await;
        timeout(Duration::from_secs(30), completed.recv())
            .await
            .unwrap()
            .unwrap();
        prefs.poll();
        assert_eq!(prefs.palette(true).map(|p| p.id), Some("basalt"));
        assert_eq!(prefs.state.requested(Choice::Palette(true)), None);
    });
}

#[test]
fn settings_a_read_started_before_a_gesture_cannot_consume_its_queued_write() {
    let (listener, mut prefs) = platform::block_on(fixture());
    prefs.invalidate(Owner::Config);
    assert!(prefs.poll());
    platform::block_on(async {
        let stale = request(&listener).await;
        assert!(stale.first.starts_with("GET "));
        prefs.invalidate(Owner::Config);
        prefs.set_locale("fr");
        stale.reply(200, json!({"settings":{"locale":"fr"}})).await;

        wait_until(|| prefs.poll()).await;
        let write = request(&listener).await;
        assert!(
            write.first.starts_with("PATCH "),
            "unexpected request: {}",
            write.first
        );
        assert_eq!(write.body, json!({"settings":{"locale":"fr"}}));
        write.reply(200, json!({"settings":{"locale":"fr"}})).await;

        wait_until(|| prefs.poll()).await;
        let fresh = request(&listener).await;
        assert!(fresh.first.starts_with("GET "));
        fresh.reply(200, json!({"settings":{"locale":"fr"}})).await;
        wait_until(|| prefs.poll()).await;
    });
    assert!(prefs.flush());
    assert_eq!(prefs.locale(), Some("fr"));
}

#[test]
fn settings_a_write_started_before_reselecting_its_value_cannot_consume_the_new_choice() {
    let (listener, mut prefs) = platform::block_on(fixture());
    prefs.set_locale("fr");
    assert!(prefs.poll());
    platform::block_on(async {
        let older = request(&listener).await;
        assert!(older.first.starts_with("PATCH "));
        assert_eq!(older.body, json!({"settings":{"locale":"fr"}}));
        prefs.set_locale("de");
        prefs.set_locale("fr");
        older.reply(200, json!({"settings":{"locale":"fr"}})).await;

        wait_until(|| prefs.poll()).await;
        let newer = request(&listener).await;
        assert!(newer.first.starts_with("PATCH "));
        assert_eq!(newer.body, json!({"settings":{"locale":"fr"}}));
        newer.reply(200, json!({"settings":{"locale":"fr"}})).await;
    });
    assert!(prefs.flush());
}

#[test]
fn settings_first_palette_slot_accepts_the_servers_explicit_nulls() {
    for lost_receipt in [false, true] {
        let (listener, mut prefs) = platform::block_on(fixture());
        prefs.state.snapshot = Some(json!({"appearancePreferences":{"mode":"dark"}}));
        prefs.set_palette(built_in().iter().find(|p| p.id == "basalt").unwrap());
        platform::spawn(async move {
            let write = request(&listener).await;
            assert!(write.first.starts_with("PATCH "));
            let mut saved = write.body.clone();
            assert_eq!(
                saved["appearancePreferences"]["dark"],
                json!({
                    "scheme":{"id":"basalt","appearance":"dark","colors":null},"presetId":null
                })
            );
            saved["appearancePreferences"]["mode"] = json!("dark");
            if lost_receipt {
                drop(write);
                let read = request(&listener).await;
                assert!(read.first.starts_with("GET "));
                read.reply(200, saved).await;
            } else {
                write.reply(200, saved).await;
            }
        });
        assert!(prefs.flush());
        assert_eq!(prefs.palette(true).map(|p| p.id), Some("basalt"));
        assert_eq!(prefs.state.requested(Choice::Palette(true)), None);
    }
}

#[test]
fn settings_passive_reads_never_retry_unconfirmed_writes_but_the_retry_action_does() {
    for confirmed_on_retry in [false, true] {
        let (listener, mut prefs) = platform::block_on(fixture());
        let before = json!({"settings":{"locale":"en"}});
        let after = json!({"settings":{"locale":"he"}});
        platform::block_on(async {
            prefs.set_locale("he");
            assert!(prefs.poll());
            let write = request(&listener).await;
            assert_eq!(write.body, after);
            write.reply(503, json!({})).await;
            request(&listener).await.reply(503, json!({})).await;
            wait_until(|| {
                prefs.poll();
                prefs.config.write_failed()
            })
            .await;

            prefs.invalidate(Owner::Config);
            assert!(prefs.poll());
            let read = request(&listener).await;
            assert!(read.first.starts_with("GET "));
            read.reply(200, before.clone()).await;
            wait_until(|| {
                prefs.poll();
                prefs.locale_ready()
            })
            .await;
            assert_eq!(prefs.error(), Some("settings.preferenceSaveFailed"));
            assert_eq!(prefs.locale_display(), Some("he"));
            assert_eq!(prefs.locale(), Some("en"));
            assert!(
                timeout(Duration::from_millis(60), listener.accept())
                    .await
                    .is_err()
            );
        });
        assert!(
            !prefs.flush(),
            "a successful read of the old value is not success"
        );
        platform::block_on(async {
            prefs.retry_general();
            assert!(prefs.poll());
            let read = request(&listener).await;
            assert!(read.first.starts_with("GET "));
            read.reply(
                200,
                if confirmed_on_retry {
                    after.clone()
                } else {
                    before
                },
            )
            .await;
            if !confirmed_on_retry {
                wait_until(|| prefs.poll()).await;
                let retry = request(&listener).await;
                assert!(retry.first.starts_with("PATCH "));
                assert_eq!(retry.body, after);
                retry.reply(200, after).await;
            }
            wait_until(|| {
                prefs.poll();
                prefs.error().is_none()
            })
            .await;
            assert!(
                timeout(Duration::from_millis(60), listener.accept())
                    .await
                    .is_err()
            );
        });
        assert!(prefs.flush());
        assert_eq!(prefs.locale(), Some("he"));
    }
}
