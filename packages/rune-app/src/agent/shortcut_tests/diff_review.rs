use super::*;

#[test]
fn unreviewed_patch_blocks_buttons_and_every_approval_shortcut_but_allows_rejection() {
    let patch = "@@ -1 +1 @@\n-old\n+new\n".repeat(1_000);
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    for key in ["allow_once", "allow_always"] {
        click(&mut rt, key);
        assert!(replies.try_recv().is_err(), "{key}");
    }

    rt.update(|_, tx| tx.focus("reject", true));
    rt.frame(0.02);
    for (key, mods) in [
        (Key::Text("a".into()), Mods::default()),
        (Key::Text("y".into()), Mods::default()),
        (
            Key::Text("A".into()),
            Mods {
                shift: true,
                ..Mods::default()
            },
        ),
        (
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        ),
        (
            Key::Enter,
            Mods {
                cmd: true,
                ..Mods::default()
            },
        ),
    ] {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.02);
        assert!(replies.try_recv().is_err());
    }
    rt.key(KeyEvent {
        key: Key::Text("n".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, None, _), _))
            if id == "one" && decision == "reject"
    ));
}

#[test]
fn final_diff_page_enables_approval_only_for_the_reviewed_request() {
    let patch = "𐐷".repeat(10_001);
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| {
            ui.apply_permissions(Some(vec![
                with_diff("one", &patch),
                with_diff("two", &patch),
            ]))
        },
        view_en,
    );
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "pending-next");
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "pending-prev");
    click(&mut rt, "permission-diff-previous");
    rt.update(|ui, _| {
        ui.agent
            .as_mut()
            .unwrap()
            .apply_permissions(Some(vec![with_diff("one", &patch)]));
    });
    rt.frame(0.02);
    click(&mut rt, "allow_always");
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(review), _), _))
            if id == "one" && decision == "always" && review.diff == with_diff("one", &patch).diff
    ));
}

#[test]
fn only_successful_full_copy_unlocks_the_current_diff() {
    let patch = "-old\n+new\n".repeat(2_500);
    let replacement = format!("{patch}+changed\n");
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.fail_writes(Some("unavailable"));
    click(&mut rt, "permission-diff-copy");
    rt.frame(0.02);
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());

    clipboard.fail_writes(None);
    click(&mut rt, "permission-diff-copy");
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(patch.as_str())
    );
    assert!(
        rt.state
            .agent
            .as_ref()
            .is_some_and(|ui| ui.can_reply_permission(&ui.permissions[0], "once"))
    );

    rt.update(|s, _| {
        s.agent
            .as_mut()
            .unwrap()
            .apply_permissions(Some(vec![with_diff("one", &replacement)]));
    });
    rt.frame(0.02);
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "permission-diff-copy");
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(_), _), _))
            if id == "one" && decision == "once"
    ));
}

#[test]
fn deferred_permission_source_follows_selection_without_locking_denial() {
    let patch = "-old\n+new\n".repeat(1_100);
    let mut one = permission("one", true);
    one.diff = Some(PermissionDiff::Deferred);
    let mut two = permission("two", true);
    two.diff = Some(PermissionDiff::Deferred);
    let (mut rt, replies, _) =
        runtime_with_channels(|ui| ui.apply_permissions(Some(vec![one, two])), view_en);
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.request_permission_detail();
        assert!(ui.can_reply_permission(&ui.permissions[0], "reject"));
        assert!(!ui.can_reply_permission(&ui.permissions[0], "once"));
        ui.select_request("two".into());
    });
    let (generation, request_id) = match replies.try_recv() {
        Ok(PendingJob::PermissionDetail {
            id,
            generation,
            request_id,
            ..
        }) if id == "one" => (generation, request_id),
        _ => panic!("expected detail request for the first selected permission"),
    };
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permission_detail(
            "one".into(),
            generation,
            request_id,
            Some(with_diff("one", &patch)),
        );
        ui.request_permission_detail();
        assert_eq!(ui.permissions[1].diff, Some(PermissionDiff::Deferred));
    });
    let (generation, request_id) = match replies.try_recv() {
        Ok(PendingJob::PermissionDetail {
            id,
            generation,
            request_id,
            ..
        }) if id == "two" => (generation, request_id),
        _ => panic!("expected detail request for the second selected permission"),
    };
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().apply_permission_detail(
            "two".into(),
            generation,
            request_id,
            Some(with_diff("two", &patch)),
        );
    });
    rt.frame(0.02);
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "allow_once");
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(_), _), _))
            if id == "two" && decision == "once"
    ));
}

#[test]
fn patch_with_nul_can_be_reviewed_by_paging_without_a_truncated_copy() {
    let patch = format!("-old\0still here\n{}", "+new\n".repeat(2_000));
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    assert!(rt.find("permission-diff-copy").is_none());
    let review_required = crate::strings::with_locale("en", || {
        crate::strings::t("toolCall.permission.diff.reviewRequired")
    });
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains(review_required),
        "paged NUL patch must still show reviewRequired notice when copy is unavailable"
    );
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "allow_once");
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(_), _), _))
            if id == "one" && decision == "once"
    ));
}

#[test]
fn copy_completed_after_replacement_cannot_review_the_new_patch() {
    let patch = "-old\n+new\n".repeat(1_100);
    let replacement = format!("{patch}+changed\n");
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    click(&mut rt, "permission-diff-copy");
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        assert!(!ui.can_reply_permission(&ui.permissions[0], "once"));
        ui.apply_permissions(Some(vec![with_diff("one", &replacement)]));
    });
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(patch.as_str()),
        "the old copy completed successfully"
    );
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
}

#[test]
fn approval_does_not_require_review_without_a_patch_or_at_the_utf16_limit() {
    let at_limit = with_diff("one", &"𐐷".repeat(5_000));
    for permission in [permission("one", true), at_limit] {
        let (mut rt, replies, _) =
            runtime_with_channels(|ui| ui.apply_permissions(Some(vec![permission])), view_en);
        click(&mut rt, "allow_once");
        assert!(matches!(
            replies.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _))
                if id == "one" && decision == "once"
        ));
    }
}

#[test]
fn guarded_review_detail_blocks_dock_approval_until_ui_exposure_while_keeping_reject() {
    use crate::agent_api::{ArtifactPublishReview, ArtifactVisibility, PermissionReviewDetail};
    for detail in [
        PermissionReviewDetail::Deferred,
        PermissionReviewDetail::Unavailable,
        PermissionReviewDetail::ArtifactPublish(Box::new(ArtifactPublishReview {
            title: "Doc".into(),
            provider: "gist".into(),
            destination: "gist".into(),
            visibility: ArtifactVisibility::Local,
        })),
    ] {
        let mut perm = permission("guarded", true);
        perm.detail = Some(detail);
        perm.review_v2 = true;
        let (mut rt, replies, _) =
            runtime_with_channels(|ui| ui.apply_permissions(Some(vec![perm])), view_en);
        rt.update(|s, _| {
            let ui = s.agent.as_mut().unwrap();
            assert!(!ui.can_reply_permission(&ui.permissions[0], "once"));
            assert!(!ui.can_reply_permission(&ui.permissions[0], "always"));
            assert!(ui.can_reply_permission(&ui.permissions[0], "reject"));
        });
        click(&mut rt, "reject");
        assert!(matches!(
            replies.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, None, _), _))
                if id == "guarded" && decision == "reject"
        ));
    }
}
