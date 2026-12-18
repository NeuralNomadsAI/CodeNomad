use super::*;

#[test]
fn settings_shutdown_flushes_the_last_queued_palette_and_observes_a_lost_receipt() {
    let (listener, backend) = platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        (listener, backend)
    });
    let mut prefs = Preferences {
        backend: Some(backend),
        ..Preferences::default()
    };
    prefs.fixture();
    let palette = |id| built_in().iter().find(|p| p.id == id).unwrap();
    prefs.set_palette(palette("slate"));
    assert!(prefs.poll());
    prefs.set_palette(palette("basalt"));
    let (done, receipt) = bounded(1);
    platform::spawn(async move {
        let first = request(&listener).await;
        assert_eq!(
            first.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "slate"
        );
        // The old five-second drain would abandon Basalt here.
        tokio::time::sleep(Duration::from_millis(5400)).await;
        first
            .reply(
                200,
                json!({"appearancePreferences":{"dark":{"scheme":{"id":"slate","appearance":"dark"}}}}),
            )
            .await;
        let second = request(&listener).await;
        assert_eq!(
            second.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "basalt"
        );
        drop(second);
        let reconciliation = request(&listener).await;
        assert_eq!(
            reconciliation.first,
            "GET /api/storage/state/ui?authoritative=1 HTTP/1.1"
        );
        reconciliation
            .reply(
                200,
                json!({"appearancePreferences":{"dark":{
            "scheme":{"id":"basalt","appearance":"dark"}}},"unrelated":true}),
            )
            .await;
        done.send(()).await.unwrap();
    });
    assert!(prefs.flush());
    assert!(receipt.try_recv().is_ok());
    assert_eq!(prefs.palette(true).map(|p| p.id), Some("basalt"));
    assert!(prefs.error().is_none());
}

#[test]
fn settings_closing_drains_the_other_owner_even_when_one_cannot_read_back() {
    for (broken, healthy) in [(Owner::Config, Owner::State), (Owner::State, Owner::Config)] {
        let (listener, mut prefs) = platform::block_on(fixture());
        prefs.doc_mut(broken).stage(choice(broken), desired(broken));
        prefs.poll();
        let first = platform::block_on(request(&listener));
        assert!(
            first
                .first
                .starts_with(&format!("PATCH /api/storage/{}/ui ", owner_path(broken)))
        );
        let fallback = if broken == Owner::Config {
            "ja"
        } else {
            "light"
        };
        prefs.doc_mut(broken).stage(choice(broken), fallback);
        prefs
            .doc_mut(healthy)
            .stage(choice(healthy), desired(healthy));
        let (done, receipt) = bounded(1);
        platform::spawn(async move {
            first.reply(503, json!({})).await;
            let mut healthy_write = None;
            for _ in 0..2 {
                let next = request(&listener).await;
                if next
                    .first
                    .starts_with(&format!("GET /api/storage/{}/ui?", owner_path(broken)))
                {
                    next.reply(503, json!({})).await;
                } else {
                    assert!(
                        next.first.starts_with(&format!(
                            "PATCH /api/storage/{}/ui ",
                            owner_path(healthy)
                        ))
                    );
                    healthy_write = Some(next);
                }
            }
            let write = healthy_write.unwrap();
            assert_eq!(write.body, desired_doc(healthy));
            platform::sleep(Duration::from_millis(60)).await;
            write.reply(200, desired_doc(healthy)).await;
            done.send(()).await.unwrap();
        });
        assert!(!prefs.flush());
        assert!(receipt.try_recv().is_ok());
        assert_eq!(prefs.doc(broken).requested(choice(broken)), Some(fallback));
        assert_eq!(prefs.doc(healthy).snapshot, Some(desired_doc(healthy)));
        assert_eq!(prefs.doc(healthy).requested(choice(healthy)), None);
    }
}

fn owner_path(owner: Owner) -> &'static str {
    match owner {
        Owner::Config => "config",
        Owner::State => "state",
        Owner::Server => "config",
    }
}

fn choice(owner: Owner) -> Choice {
    match owner {
        Owner::Config => Choice::Locale,
        Owner::State => Choice::Mode,
        Owner::Server => Choice::LogLevel,
    }
}

fn desired(owner: Owner) -> &'static str {
    match owner {
        Owner::Config => "he",
        Owner::State => "dark",
        Owner::Server => "WARN",
    }
}

fn desired_doc(owner: Owner) -> Value {
    match owner {
        Owner::Config => json!({"settings":{"locale":desired(owner)}}),
        Owner::State => json!({"appearancePreferences":{"mode":desired(owner)}}),
        Owner::Server => json!({"logLevel":desired(owner)}),
    }
}

#[cfg(not(mobile))]
#[test]
fn settings_window_close_waits_and_warns_only_if_the_choice_is_unconfirmed() {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    for saved in [false, true] {
        let (listener, mut prefs) = platform::block_on(fixture());
        prefs.set_locale("he");
        let shared = Rc::new(RefCell::new(prefs));
        let mut window =
            crate::settings::view::Window::new(shared.clone(), Rc::new(Cell::new(false)));
        let (done, receipt) = bounded(1);
        platform::spawn(async move {
            let write = request(&listener).await;
            assert_eq!(write.body, json!({"settings":{"locale":"he"}}));
            platform::sleep(Duration::from_millis(60)).await;
            if saved {
                write.reply(200, json!({"settings":{"locale":"he"}})).await;
            } else {
                drop(write);
                let read = request(&listener).await;
                assert!(read.first.starts_with("GET "));
                read.reply(200, json!({"settings":{"locale":"en"}})).await;
            }
            done.send(()).await.unwrap();
        });
        let mut warned = None;
        window.close(|locale| warned = Some(locale));
        assert!(
            receipt.try_recv().is_ok(),
            "closing must wait for settlement"
        );
        assert_eq!(warned, (!saved).then_some("en"));
        assert_eq!(
            shared.borrow().locale(),
            Some(if saved { "he" } else { "en" })
        );
        assert_eq!(shared.borrow().locale_display(), Some("he"));
    }
}
