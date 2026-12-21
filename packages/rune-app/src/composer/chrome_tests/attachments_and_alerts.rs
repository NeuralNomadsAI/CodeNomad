use super::super::draft::Attachment;
use super::{chat_runtime, click, help, node, press_key};
use crate::strings::t;
use rune::{Key, edit::TextEdit};
use rune_theme_codenomad::catalogue;
use std::sync::Arc;

#[test]
fn attachment_bar_sits_above_editor_with_compact_icon_remove_and_visible_details() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    rt.update(|s, _| {
        s.draft = TextEdit::new("@src/main.rs @planner ");
        assert!(s.composer.draft.attach(Attachment::Project {
            name: "main.rs".into(),
            path: "src/main.rs".into(),
            uri: "file:///repo/src/main.rs".into(),
            directory: false,
        }));
        assert!(s.composer.draft.attach(Attachment::Device {
            name: "preview.png".into(),
            mime: "image/png".into(),
            bytes: Arc::from([1_u8, 2, 3, 4]),
            token: None,
        }));
        assert!(s.composer.draft.attach(Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        }));
        assert!(s.composer.draft.attach(Attachment::Agent("planner".into())));
    });
    rt.frame(0.0);

    let remove_label = t("sessionView.attachments.removeAriaLabel");
    assert_eq!(help(&rt, "remove-0").as_deref(), Some(remove_label));
    let tree = rt.accessibility_json();
    let remove_node = node(&tree, "remove-0").expect("remove-0 node");
    assert_eq!(remove_node["role"], "button");
    assert_eq!(remove_node["name"], remove_label);

    let locale = crate::strings::locale();
    let expected_project_detail = catalogue::format(
        locale,
        "promptInput.attachFiles.projectDetail",
        &[("path", "src/main.rs")],
    );
    let project_chip = node(&tree, "attachment-0").expect("project chip node");
    assert!(
        project_chip["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| child["name"] == expected_project_detail),
        "project chip must render shrinkable localized detail: {project_chip}"
    );
    let expected_device_detail = catalogue::format(
        locale,
        "promptInput.attachFiles.deviceDetail",
        &[("name", "preview.png"), ("bytes", "4")],
    );
    let device_chip = node(&tree, "attachment-1").expect("device chip node");
    assert!(
        device_chip["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| child["name"] == expected_device_detail),
        "device chip must render shrinkable localized detail: {device_chip}"
    );
    let skill_node = node(&tree, "attachment-2").expect("skill attachment node");
    assert_eq!(skill_node["description"], t("promptInput.skills.title"));

    // Keyboard Enter on the compact close control removes the attachment and returns focus to composer.
    rt.update(|_, tx| tx.focus("remove-0", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.composer.draft.attachments.len(), 3);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.path.contains("/composer/"))
    );
}

#[test]
fn composer_menu_exposes_icons_and_localized_attach_help() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    click(&mut rt, "composer-more:trigger");
    let tree = rt.accessibility_json();
    let attach = node(&tree, "composer-more:item:attach").expect("attach menu item");
    assert_eq!(attach["description"], t("promptInput.attachFiles.help"));
    for item_key in [
        "composer-more:item:queue",
        "composer-more:item:attach",
        "composer-more:item:clear",
    ] {
        assert!(
            rt.find(item_key).is_some(),
            "expected menu row {item_key} to be mounted"
        );
    }
    press_key(&mut rt, Key::Escape);

    rt.update(|s, _| s.composer.picker.set_attachments_supported(false));
    rt.frame(0.0);
    click(&mut rt, "composer-more:trigger");
    let unsupported_tree = rt.accessibility_json();
    let unsupported_attach =
        node(&unsupported_tree, "composer-more:item:attach").expect("attach menu item");
    assert_eq!(
        unsupported_attach["description"],
        t("rune.attachments_unavailable")
    );
}

#[test]
fn composer_alerts_render_as_structured_field_errors() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    rt.update(|s, _| {
        s.composer.send_error = true;
        s.composer.device.notice = Some("report.bin: exceeds 20 MiB per file.".into());
    });
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let send_err = node(&tree, "composer-send-error").expect("send error alert");
    assert_eq!(send_err["role"], "alert");
    assert_eq!(send_err["name"], t("promptInput.send.errorTitle"));

    let device_err = node(&tree, "composer-device-notice").expect("device notice alert");
    assert_eq!(device_err["role"], "alert");
    assert_eq!(device_err["name"], "report.bin: exceeds 20 MiB per file.");
}

#[test]
fn attachment_error_banner_can_be_dismissed_by_button_and_clears_on_edit() {
    let (mut rt, _rx) = chat_runtime((400.0, 800.0));
    rt.update(|s, _| {
        s.composer.device.notice = Some("clip.mp4: exceeds 20 MiB per file.".into());
    });
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let alert = node(&tree, "composer-device-notice").expect("device notice alert");
    assert_eq!(alert["role"], "alert");
    let dismiss = node(&tree, "composer-device-notice-dismiss").expect("dismiss button");
    assert_eq!(dismiss["role"], "button");
    assert_eq!(dismiss["name"], t("toolCall.question.actions.dismiss"));

    click(&mut rt, "composer-device-notice-dismiss");
    assert!(rt.state.composer.device.notice.is_none());
    assert!(rt.find("composer-device-notice").is_none());

    // Re-trigger notice and verify the next composer edit also clears it.
    rt.update(|s, _| {
        s.composer.device.notice = Some("clip.mp4: exceeds 20 MiB per file.".into());
    });
    rt.frame(0.0);
    assert!(rt.find("composer-device-notice").is_some());

    rt.update(|s, tx| {
        s.draft = rune::edit::TextEdit::new("next message");
        super::super::view::changed(s, tx);
    });
    rt.frame(0.0);
    assert!(rt.state.composer.device.notice.is_none());
    assert!(rt.find("composer-device-notice").is_none());
}
