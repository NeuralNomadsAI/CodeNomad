use super::super::{
    missions::{click, make_window, next_request, settle_meta, tick},
    *,
};
use super::{depth_snapshot_json, drain_location_catalog_and_depth};
use crate::settings::{providers::Target, view};
use std::rc::Rc;

async fn ready_depth() -> (
    TcpListener,
    Rc<std::cell::RefCell<Preferences>>,
    rune::Runtime<view::Window>,
) {
    let (listener, mut prefs) = fixture().await;
    let target = Target::fixture(prefs.backend.clone().unwrap(), "captured", None);
    prefs
        .missions
        .capture_opener(Some("/repo".into()), Some(&target));
    prefs.provider_target = Some(target);
    let (shared, mut rt) = make_window(prefs);
    rt.frame(0.0);
    settle_meta(&listener, &mut rt).await;
    click(&mut rt, "settings-missions");
    let tag = "a".repeat(64);
    drain_location_catalog_and_depth(&listener, &mut rt, "/repo", "%2Frepo", Some(3), &tag, false)
        .await;
    wait_until(|| {
        tick(&mut rt);
        depth_value(&rt.accessibility_json()) == Some("3")
    })
    .await;
    (listener, shared, rt)
}

fn depth_value(node: &rune::rune_json::Value) -> Option<&str> {
    if node["key"] == "mission-subagent-depth-trigger" {
        return node["value"].as_str();
    }
    node["children"].as_array()?.iter().find_map(depth_value)
}

#[test]
fn audit_prefs_depth_without_project_hides_previous_value() {
    platform::block_on(async {
        let (_listener, shared, mut rt) = ready_depth().await;
        shared.borrow_mut().missions.capture_opener(None, None);
        shared.borrow_mut().provider_target = None;
        tick(&mut rt);
        assert_ne!(depth_value(&rt.accessibility_json()), Some("3"));
    });
}

fn choose(prefs: &mut Preferences, value: &str) {
    prefs
        .missions
        .choose_depth(value.into(), true, true, Some("/repo"));
}

#[test]
fn audit_prefs_depth_two_choices_before_poll_save_latest() {
    platform::block_on(async {
        let (listener, shared, mut rt) = ready_depth().await;
        choose(&mut shared.borrow_mut(), "4");
        choose(&mut shared.borrow_mut(), "5");
        let mut depth = 3;
        for _ in 0..3 {
            let req = next_request(&listener, &mut rt).await;
            if req.first.starts_with("GET ") {
                req.reply(
                    200,
                    depth_snapshot_json("/repo", Some(depth), &"b".repeat(64)),
                )
                .await;
            } else {
                assert!(req.first.starts_with("PUT "));
                depth = req.body["depth"].as_u64().unwrap();
                req.reply_no_content().await;
                if depth == 5 {
                    return;
                }
                assert_eq!(depth, 4, "must not write the original value back");
            }
        }
        panic!("last choice was never saved");
    });
}

#[test]
fn audit_prefs_depth_discarded_choice_does_not_announce_success() {
    platform::block_on(async {
        let (listener, shared, mut rt) = ready_depth().await;
        choose(&mut shared.borrow_mut(), "4");
        let put = next_request(&listener, &mut rt).await;
        assert_eq!(put.body["depth"], 4);
        choose(&mut shared.borrow_mut(), "5");
        put.reply_no_content().await;
        let read = next_request(&listener, &mut rt).await;
        assert!(read.first.starts_with("GET "));
        read.reply(200, depth_snapshot_json("/repo", Some(2), &"c".repeat(64)))
            .await;
        wait_until(|| {
            tick(&mut rt);
            depth_value(&rt.accessibility_json()) == Some("2")
        })
        .await;
        assert!(!rt.accessibility_json().to_string().contains("Depth saved."));
    });
}

#[test]
fn audit_prefs_depth_retarget_keeps_unacknowledged_write() {
    platform::block_on(async {
        let (listener, shared, mut rt) = ready_depth().await;
        choose(&mut shared.borrow_mut(), "4");
        let put = next_request(&listener, &mut rt).await;
        assert_eq!(put.body["depth"], 4);
        {
            let mut prefs = shared.borrow_mut();
            prefs.provider_target = None;
            prefs.missions.suspend_reads();
            let other = Target::fixture(prefs.backend.clone().unwrap(), "other", None);
            prefs
                .missions
                .capture_opener(Some("/other".into()), Some(&other));
            prefs.provider_target = Some(other);
        }
        tick(&mut rt);
        assert!(
            shared.borrow().missions.has_unconfirmed(),
            "PUT still outstanding"
        );
        drop(put);
    });
}
