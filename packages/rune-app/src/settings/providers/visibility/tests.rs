use super::{
    super::{Catalog, Target},
    Visibility,
};
use crate::{
    files::test_http::{Http, wait},
    platform,
};
use codenomad_client::settings::Owner;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use codenomad_client::{Receiver, bounded};
use serde_json::{Value, json};

async fn loaded_visibility(http: &Http, target: &Target) -> Visibility {
    let mut vis = Visibility::default();
    vis.open("demo".into());
    vis.poll(Some(target), None);
    let read = http.accept().await;
    assert!(read.header.starts_with("GET "));
    assert!(
        read.header
            .contains("/api/storage/config/ui?authoritative=1 ")
    );
    read.reply(200, json!({"settings":{}})).await;
    settle_read(&mut vis, target).await;
    vis
}

async fn settle_read(vis: &mut Visibility, target: &Target) {
    wait(async {
        while !vis.loaded && !vis.load_failed {
            vis.poll(Some(target), None);
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(vis.loaded);
}

async fn settle_flight(vis: &mut Visibility, target: &Target) {
    wait(async {
        while !vis.poll(Some(target), None) {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
impl Catalog {
    pub(in crate::settings) async fn audit_prefs_load_visibility(
        &mut self,
        http: &Http,
        target: &Target,
    ) {
        self.visibility = loaded_visibility(http, target).await;
    }

    pub(in crate::settings) async fn audit_prefs_hide_after_event(
        &mut self,
        http: &Http,
        prefs: &mut crate::settings::Preferences,
    ) -> Value {
        self.observe_visibility(prefs);
        let target = prefs.provider_target.as_ref().unwrap();
        let vis = &mut self.visibility;
        vis.poll(Some(target), None);
        if vis.flight.is_some() {
            let read = http.accept().await;
            assert!(read.header.starts_with(
                "GET /api/backends/srv-studio/api/storage/config/ui?authoritative=1 "
            ));
            let doc = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
            read.reply(200, doc).await;
            settle_read(vis, target).await;
        }
        vis.toggle_model("demo", "B");
        vis.poll(Some(target), None);
        let patch = http.accept().await;
        assert!(
            patch
                .header
                .starts_with("PATCH /api/backends/srv-studio/api/storage/config/ui ")
        );
        patch.body
    }

    pub(in crate::settings) async fn audit_prefs_queue_visibility(
        &mut self,
        prefs: &mut crate::settings::Preferences,
    ) -> Receiver<Value> {
        use std::time::Duration;

        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", None);
        self.audit_prefs_load_visibility(&http, &target).await;
        self.visibility.toggle_model("demo", "A");
        self.visibility.poll(Some(&target), None);
        let first = http.accept().await;
        self.visibility.toggle_model("demo", "B");
        prefs.provider_target = Some(target);
        let (sent, received) = bounded(1);
        platform::spawn(async move {
            platform::sleep(Duration::from_millis(30)).await;
            let saved = first.body.clone();
            first.reply(200, saved.clone()).await;
            let Ok(mut next) = tokio::time::timeout(Duration::from_secs(3), http.accept()).await
            else {
                return;
            };
            if next.header.starts_with("GET ") {
                next.reply(200, saved).await;
                next = http.accept().await;
            }
            assert!(next.header.starts_with("PATCH /api/storage/config/ui "));
            let body = next.body.clone();
            let _ = sent.send(body.clone()).await;
            next.reply(200, body).await;
        });
        received
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
#[test]
fn audit_prefs_desktop_close_settles_second_visibility_edit_before_destroying_target() {
    use crate::settings::{Preferences, view::Window};
    use std::{cell::RefCell, rc::Rc};

    let http = platform::block_on(Http::new());
    let shared = Rc::new(RefCell::new(Preferences::default()));
    shared.borrow_mut().fixture();
    shared.borrow_mut().backend = Some(http.backend.clone());
    let mut window = Window::new(shared.clone(), Default::default());
    let received = platform::block_on(
        window
            .providers
            .audit_prefs_queue_visibility(&mut shared.borrow_mut()),
    );
    let mut warned = false;
    window.close(|_| warned = true);
    drop(window);
    let patch = received.try_recv().expect("closing lost the second edit");
    assert_eq!(
        patch["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
        json!(["A", "B"])
    );
    assert!(!warned);
    assert!(shared.borrow().provider_target.is_none());
    platform::block_on(http.quiet());
}

#[test]
fn audit_prefs_reopening_visibility_preserves_edits_from_another_window() {
    platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", None);
        let mut vis = loaded_visibility(&http, &target).await;
        vis.close();
        // A second window hides A before this window reopens the provider.
        vis.open("demo".into());
        vis.poll(Some(&target), None);
        if vis.flight.is_some() {
            let doc = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
            http.accept().await.reply(200, doc).await;
            settle_read(&mut vis, &target).await;
        }
        vis.toggle_model("demo", "B");
        vis.poll(Some(&target), None);
        let patch = http.accept().await;
        assert_eq!(
            patch.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["A", "B"])
        );
    });
}

#[test]
fn audit_prefs_leaving_providers_preserves_visibility_queued_behind_a_save() {
    platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", None);
        let mut vis = loaded_visibility(&http, &target).await;
        vis.toggle_model("demo", "A");
        vis.poll(Some(&target), None);
        let first = http.accept().await;
        vis.toggle_model("demo", "B");
        vis.suspend();
        let saved = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
        first.reply(200, saved.clone()).await;
        vis.open("demo".into());
        settle_flight(&mut vis, &target).await;
        let next = http.accept().await;
        assert!(next.header.starts_with("GET "));
        next.reply(200, saved).await;
        settle_read(&mut vis, &target).await;
        assert!(
            vis.is_hidden("demo", "B"),
            "second edit lost on section change"
        );
        let patch = http.accept().await;
        assert_eq!(
            patch.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["A", "B"])
        );
    });
}

#[test]
fn visibility_drains_queued_edits_outside_providers_without_reopening() {
    async fn settle_hidden(catalog: &mut Catalog, target: &Target) {
        wait(async {
            while !catalog.poll_hidden(Some(target), None) {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", None);
        let mut catalog = Catalog {
            visibility: loaded_visibility(&http, &target).await,
            ..Catalog::default()
        };
        catalog.visibility.toggle_model("demo", "A");
        catalog.visibility.poll(Some(&target), None);
        let first = http.accept().await;
        catalog.visibility.toggle_model("demo", "B");
        catalog.suspend();
        let saved = first.body.clone();
        first.reply(200, saved.clone()).await;
        settle_hidden(&mut catalog, &target).await;
        let read = http.accept().await;
        assert!(read.header.starts_with("GET "));
        read.reply(200, saved).await;
        settle_hidden(&mut catalog, &target).await;
        let next = http.accept().await;
        assert_eq!(
            next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["A", "B"])
        );
        let saved = next.body.clone();
        next.reply(200, saved).await;
        settle_hidden(&mut catalog, &target).await;
        assert!(!catalog.visibility.has_edits());
        assert!(!catalog.visibility.is_open());
        assert!(catalog.visibility.is_hidden("demo", "B"));
    });
}

#[test]
fn audit_prefs_visibility_invalidation_during_save_and_read_rebases_only_queued_edits() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut prefs = crate::settings::Preferences::default();
        prefs.backend = Some(http.backend.clone());
        prefs.provider_target = Some(Target::fixture(http.backend.clone(), "owned", None));
        let target = prefs.provider_target.as_ref().unwrap();
        let revision = target.revision();
        let mut catalog = Catalog {
            visibility: loaded_visibility(&http, target).await,
            ..Catalog::default()
        };
        catalog.visibility.toggle_model("demo", "A");
        catalog.visibility.poll(Some(target), None);
        let patch = http.accept().await;
        catalog.visibility.toggle_model("demo", "B");
        prefs.invalidate_from_sse(Owner::Config);
        catalog.observe_visibility(&mut prefs);
        let mut target = prefs.provider_target.take().unwrap();
        assert_eq!(target.revision(), revision);
        let mut vis = catalog.visibility;
        vis.poll(Some(&target), None);
        http.quiet().await;
        let saved = patch.body.clone();
        patch.reply(200, saved.clone()).await;
        settle_flight(&mut vis, &target).await;

        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/storage/config/ui?authoritative=1 ")
        );
        for _ in 0..2 {
            target.invalidate();
            vis.poll(Some(&target), None);
        }
        http.quiet().await;
        read.reply(200, saved).await;
        settle_flight(&mut vis, &target).await;
        assert!(!vis.loaded);
        let fresh = http.accept().await;
        assert!(
            fresh
                .header
                .starts_with("GET /api/storage/config/ui?authoritative=1 ")
        );
        // A second window showed A and hid C while B was queued.
        let doc = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["C"]}}}});
        fresh.reply(200, doc).await;
        settle_read(&mut vis, &target).await;
        let next = http.accept().await;
        assert_eq!(
            next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["B", "C"])
        );
    });
}

async fn readback_after_lost_receipt(
    http: &Http,
    target: &Target,
    edit_again: bool,
    saved: Value,
) -> Visibility {
    let mut vis = loaded_visibility(http, target).await;
    vis.toggle_model("demo", "A");
    vis.poll(Some(target), None);
    let patch = http.accept().await;
    assert_eq!(
        patch.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
        json!(["A"])
    );
    if edit_again {
        vis.toggle_model("demo", "B");
    }
    drop(patch);
    settle_flight(&mut vis, target).await;
    let read = http.accept().await;
    assert!(
        read.header
            .starts_with("GET /api/storage/config/ui?authoritative=1 ")
    );
    read.reply(200, saved).await;
    settle_read(&mut vis, target).await;
    vis
}

#[test]
fn audit_prefs_visibility_readback_confirms_save_after_lost_receipt() {
    platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", None);
        let saved = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
        let vis = readback_after_lost_receipt(&http, &target, false, saved).await;
        assert!(vis.is_hidden("demo", "A"));
        assert!(
            !vis.save_failed,
            "confirmed change is reported as a failed save"
        );
    });
}

#[test]
fn audit_prefs_visibility_readback_preserves_later_edit() {
    platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", None);
        let saved = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
        let vis = readback_after_lost_receipt(&http, &target, true, saved).await;
        assert!(vis.is_hidden("demo", "B"), "readback lost a newer edit");
        let next = http.accept().await;
        assert_eq!(
            next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["A", "B"])
        );
    });
}

#[test]
fn visibility_readback_does_not_replay_an_unconfirmed_hide_with_a_later_edit() {
    platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", None);
        let vis = readback_after_lost_receipt(&http, &target, true, json!({})).await;
        assert!(vis.save_failed);
        assert!(!vis.is_hidden("demo", "A"));
        let next = http.accept().await;
        assert_eq!(
            next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["B"])
        );
    });
}

#[test]
fn visibility_blocks_writes_before_load_and_rolls_back_on_save_failure() {
    let mut vis = Visibility::default();
    vis.open("openai".into());

    // Clicking before initial config load completes must NOT queue a destructive patch.
    vis.toggle_model("openai", "gpt-4o");
    assert!(vis.pending.is_empty());
    assert!(!vis.is_hidden("openai", "gpt-4o"));

    // Load error must NOT mark loaded or permit writes.
    vis.loaded = false;
    vis.load_failed = true;
    vis.toggle_model("openai", "gpt-4o");
    assert!(vis.pending.is_empty());

    // Successful load populates confirmed and optimistic state.
    let doc = json!({
        "settings": {
            "modelVisibility": {
                "openai": { "hiddenModelIds": ["gpt-3.5"] }
            }
        }
    });
    vis.apply_config(&doc);
    assert!(vis.loaded);
    assert!(!vis.load_failed);
    assert!(vis.is_hidden("openai", "gpt-3.5"));

    // Optimistic toggle followed by failed save must roll back to confirmed state.
    vis.toggle_model("openai", "gpt-4o");
    assert!(vis.is_hidden("openai", "gpt-4o"));
    vis.begin_save();
    vis.rollback_failed_save();
    assert!(vis.save_failed);
    assert!(vis.pending.is_empty());
    assert!(!vis.is_hidden("openai", "gpt-4o"));
    assert!(vis.is_hidden("openai", "gpt-3.5"));
}

#[test]
fn concurrent_toggle_during_inflight_save_is_preserved_across_confirmation() {
    let mut vis = Visibility::default();
    vis.open("openai".into());
    vis.apply_config(&json!({ "settings": { "modelVisibility": {} } }));

    // Toggle 1 starts an in-flight save for ["gpt-4o"].
    vis.toggle_model("openai", "gpt-4o");
    let first = vis.begin_save();

    // While PATCH #1 is in flight, user toggles gpt-5.
    vis.toggle_model("openai", "gpt-5");
    assert!(vis.is_hidden("openai", "gpt-4o"));
    assert!(vis.is_hidden("openai", "gpt-5"));

    // PATCH #1 confirms with only ["gpt-4o"]. Queued gpt-5 must survive in optimistic state.
    vis.apply_config(&first);
    assert!(
        vis.is_hidden("openai", "gpt-5"),
        "queued toggle for gpt-5 must not be clobbered by earlier patch confirmation"
    );

    // A third toggle must keep all three models.
    vis.toggle_model("openai", "o3");
    let second = vis.begin_save();
    assert_eq!(
        second["settings"]["modelVisibility"]["openai"]["hiddenModelIds"],
        json!(["gpt-4o", "gpt-5", "o3"])
    );

    // Cross-provider edit queued while PATCH #2 confirms must survive alongside confirmed state.
    vis.toggle_model("anthropic", "claude-4");
    vis.apply_config(&second);
    assert!(vis.is_hidden("openai", "gpt-4o"));
    assert!(vis.is_hidden("anthropic", "claude-4"));

    // Showing the last model while an earlier hide confirms must send an empty list.
    let third = vis.begin_save();
    vis.toggle_model("anthropic", "claude-4");
    vis.apply_config(&third);
    assert!(!vis.is_hidden("anthropic", "claude-4"));
    assert_eq!(
        vis.begin_save()["settings"]["modelVisibility"]["anthropic"]["hiddenModelIds"],
        json!([])
    );
}

#[test]
fn closing_visibility_flushes_pending_patch_and_drains_inflight_save() {
    platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", Some("session"));
        let mut vis = loaded_visibility(&http, &target).await;

        // User toggles a model and immediately clicks Back/Escape.
        vis.toggle_model("openai", "gpt-4o");
        vis.close();
        assert!(!vis.is_open());

        // Poll must still dispatch the queued PATCH even though the sub-view is closed.
        assert!(
            vis.poll(Some(&target), None),
            "poll should dispatch queued patch after close"
        );
        assert!(vis.saving);
        assert!(vis.pending.is_empty());

        let req = http.accept().await;
        assert!(
            req.header.starts_with("PATCH /api/storage/config/ui "),
            "unexpected request: {}",
            req.header
        );
        assert_eq!(
            req.body["settings"]["modelVisibility"]["openai"]["hiddenModelIds"],
            json!(["gpt-4o"])
        );
        req.reply(
            200,
            json!({
                "settings": { "modelVisibility": { "openai": { "hiddenModelIds": ["gpt-4o"] } } }
            }),
        )
        .await;

        // Poll drains the in-flight save reply while closed.
        settle_flight(&mut vis, &target).await;
        assert!(!vis.saving);
        assert!(vis.confirmed_hidden["openai"].contains("gpt-4o"));
        assert!(
            !vis.poll(Some(&target), None),
            "idle closed visibility should stop polling once flushed"
        );
    });
}
