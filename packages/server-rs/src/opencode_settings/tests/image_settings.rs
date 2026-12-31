use std::fs;

use axum::http::StatusCode as Status;
use serde_json::{Value, json};

use super::{Harness, both_capabilities, encode_q, parse_jsonc_file};
use crate::subagent_depth::jsonc;

#[tokio::test]
async fn image_settings_edits_jsonc_handles_overrides_masking_retarget_and_catalog_fences() {
    let h = Harness::new_with_version(false, "2.6.7").await;
    fs::write(
        &h.global_file,
        "{\n  // preserved\n  \"experimental\": { \"subagent_depth\": 2 },\n  \"shell\": \"keep\"\n}\n",
    )
    .unwrap();
    fs::write(&h.project_file, "{}").unwrap();

    let project = h.project_str();
    let get_url = format!("{}?directory={}", h.url("/image-settings"), encode_q(&project));
    let put_url = h.url("/image-settings");

    // 1. Initial read with both capabilities and image models, without plugin inventory.
    h.mock.lock().unwrap().plugin_unavailable = true;
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(h.mock.lock().unwrap().plugin_reads, 0);
    assert_eq!(
        snap["generation"],
        json!({
            "global": true,
            "effective": true,
            "models": [
                { "ref": "openai/gpt-image-2", "name": "GPT Image 2" },
                { "ref": "google/imagen", "name": "imagen" }
            ]
        })
    );
    assert_eq!(snap["mediaStorage"], json!({ "global": false, "effective": false }));
    assert!(snap.get("blockedBy").is_none());

    // 2. Edit generation and mediaStorage in Global while preserving comments and sibling keys.
    assert_eq!(
        h.client
            .put(&put_url)
            .json(&json!({ "location": { "directory": project }, "generation": "openai/gpt-image-2" }))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    assert_eq!(
        h.client
            .put(&put_url)
            .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    let saved_global = fs::read_to_string(&h.global_file).unwrap();
    assert!(saved_global.contains("// preserved"));
    assert_eq!(
        parse_jsonc_file(&h.global_file).unwrap(),
        json!({
            "experimental": {
                "subagent_depth": 2,
                "image_generate": { "model": "openai/gpt-image-2" },
                "media_blob": true
            },
            "shell": "keep"
        })
    );

    // 3. Project `experimental` block hides global mediaStorage (but not per-field generation);
    //    saving mediaStorage writes both Global and Project, while generation never touches Project.
    fs::write(&h.project_file, "{\n  // project comment\n  \"experimental\": { \"subagent_depth\": 1 }\n}\n").unwrap();
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["generation"]["effective"], "openai/gpt-image-2");
    assert!(snap["generation"].get("override").is_none());
    assert_eq!(
        snap["mediaStorage"],
        json!({ "global": true, "effective": false, "project": { "path": h.project_file.to_string_lossy() } })
    );

    assert_eq!(
        h.client
            .put(&put_url)
            .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    let project_saved = fs::read_to_string(&h.project_file).unwrap();
    assert!(project_saved.contains("// project comment"));
    assert_eq!(
        parse_jsonc_file(&h.project_file).unwrap()["experimental"],
        json!({ "subagent_depth": 1, "media_blob": true })
    );

    assert_eq!(
        h.client
            .put(&put_url)
            .json(&json!({ "location": { "directory": project }, "generation": "openai/gpt-image-2" }))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    assert_eq!(fs::read_to_string(&h.project_file).unwrap(), project_saved);

    // 4. Project block removed between acquisition and project edit -> 409 conflict, never recreated.
    {
        let mut g = h.mock.lock().unwrap();
        g.config_reads = 0;
        let project_file_clone = h.project_file.clone();
        // 1st config read = context(), 2nd = Global edit, 3rd = Project edit.
        g.on_config = Some((
            3,
            Box::new(move |_| {
                fs::write(&project_file_clone, "{}").unwrap();
            }),
        ));
    }
    let removed_block = h
        .client
        .put(&put_url)
        .json(&json!({ "location": { "directory": project }, "mediaStorage": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(removed_block.status(), Status::CONFLICT);
    assert_eq!(fs::read_to_string(&h.project_file).unwrap(), "{}");

    // 5. Ancestor override reported on both generation and mediaStorage.
    fs::write(&h.ancestor_file, "{ \"experimental\": { \"image_generate\": false } }").unwrap();
    h.mock.lock().unwrap().include_ancestor = true;
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["generation"]["effective"], false);
    assert_eq!(snap["generation"]["override"], json!({ "path": h.ancestor_file.to_string_lossy() }));
    assert_eq!(
        snap["mediaStorage"],
        json!({ "global": false, "effective": false, "override": { "path": h.ancestor_file.to_string_lossy() } })
    );
    h.mock.lock().unwrap().include_ancestor = false;
    let _ = fs::remove_file(&h.ancestor_file);

    // 6. Failed model catalog leaves both choices readable with `models: null`.
    h.mock.lock().unwrap().model_status = Status::SERVICE_UNAVAILABLE;
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["generation"]["models"], Value::Null);
    assert_eq!(snap["generation"]["global"], "openai/gpt-image-2");
    h.mock.lock().unwrap().model_status = Status::OK;

    // 7. Lower-priority `experimental` object makes Global write fail with 409 `blockedBy`,
    //    even with a project block or stale native Global entry.
    fs::write(&h.global_file, "{ \"shell\": \"keep\" }").unwrap();
    fs::write(&h.lower_file, "{ \"experimental\": { \"subagent_depth\": 7, \"todo\": true } }").unwrap();
    h.mock.lock().unwrap().include_lower = true;
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["blockedBy"], json!({ "path": h.lower_file.to_string_lossy() }));

    fs::write(&h.project_file, "{ \"experimental\": { \"subagent_depth\": 1 } }").unwrap();
    h.mock.lock().unwrap().stale_global = Some(json!({ "experimental": { "subagent_depth": 3 } }));
    for payload in [
        json!({ "location": { "directory": project }, "generation": true }),
        json!({ "location": { "directory": project }, "mediaStorage": true }),
    ] {
        let r = h.client.put(&put_url).json(&payload).send().await.unwrap();
        assert_eq!(r.status(), Status::CONFLICT);
        assert!(r.json::<Value>().await.unwrap()["error"].as_str().unwrap().contains("hide inherited experimental"));
    }
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), "{ \"shell\": \"keep\" }");
    assert_eq!(fs::read_to_string(&h.project_file).unwrap(), "{ \"experimental\": { \"subagent_depth\": 1 } }");
    h.mock.lock().unwrap().stale_global = None;
    fs::write(&h.project_file, "{}").unwrap();

    // 8. Retarget race: opencode.json acquired, then another writer creates opencode.jsonc before edit -> 409.
    fs::remove_file(&h.global_file).unwrap();
    {
        let mut g = h.mock.lock().unwrap();
        g.config_reads = 0;
        let global_file_clone = h.global_file.clone();
        g.on_config = Some((
            2,
            Box::new(move |_| {
                fs::write(&global_file_clone, "{}").unwrap();
            }),
        ));
    }
    let retarget = h
        .client
        .put(&put_url)
        .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(retarget.status(), Status::CONFLICT);
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), "{}");
    h.mock.lock().unwrap().include_lower = false;
    let _ = fs::remove_file(&h.lower_file);

    // 9. Missing capabilities in OpenAPI contract: null groups, 0 model reads, PUT -> 503.
    h.mock.lock().unwrap().schema = json!({});
    let reads_before = h.mock.lock().unwrap().model_reads;
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["generation"], Value::Null);
    assert_eq!(snap["mediaStorage"], Value::Null);
    assert_eq!(h.mock.lock().unwrap().model_reads, reads_before);
    let no_cap = h
        .client
        .put(&put_url)
        .json(&json!({ "location": { "directory": project }, "generation": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_cap.status(), Status::SERVICE_UNAVAILABLE);
    h.mock.lock().unwrap().schema = both_capabilities();

    // 10. Strict mutation schema rejects combined fields, scope, bad model refs, control chars.
    for bad in [
        json!({ "location": { "directory": project }, "generation": true, "mediaStorage": true }),
        json!({ "location": { "directory": project }, "scope": "project", "mediaStorage": true }),
        json!({ "location": { "directory": project }, "generation": "bad" }),
        json!({ "location": { "directory": project }, "generation": "a/b\u{0000}" }),
        json!({ "location": { "directory": project } }),
    ] {
        let r = h.client.put(&put_url).json(&bad).send().await.unwrap();
        assert_eq!(r.status(), Status::BAD_REQUEST, "expected 400 for {bad}");
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Invalid image settings request" }));
    }

    // 11. Project target retargeted to a file with duplicate `experimental` keys must return 409 (not 422).
    fs::write(&h.global_file, "{ \"experimental\": { \"subagent_depth\": 2 } }").unwrap();
    let project_json = h.project_dir.join("opencode.json");
    fs::remove_file(&h.project_file).unwrap();
    fs::write(&project_json, "{ \"experimental\": { \"subagent_depth\": 1 } }").unwrap();
    {
        let mut g = h.mock.lock().unwrap();
        g.project_file = project_json.clone();
        g.config_reads = 0;
        let project_jsonc = h.project_file.clone();
        // 1st config read = context(), 2nd = Global edit, 3rd = Project edit.
        g.on_config = Some((
            3,
            Box::new(move |_| {
                fs::write(&project_jsonc, "{ \"experimental\": {}, \"experimental\": {} }").unwrap();
            }),
        ));
    }
    let project_retarget = h
        .client
        .put(&put_url)
        .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        project_retarget.status(),
        Status::CONFLICT,
        "retargeted project file must return 409 before reading keys"
    );
    let _ = fs::remove_file(&project_json);
    fs::write(&h.project_file, "{}").unwrap();
    h.mock.lock().unwrap().project_file = h.project_file.clone();

    // 12. Connection invalidation or replacement AFTER `fs::prepare` aborts `commit_checked`
    // before `std::fs::rename`, leaves the target file intact, and cleans up the temp file.
    let before_replace = fs::read_to_string(&h.global_file).unwrap();
    let workspace_snap = h.app.workspace(&h.workspace_id).unwrap();
    let live_endpoint = h.app.native.endpoint().unwrap();
    let loaded_doc = crate::subagent_depth::fs::load(&h.global_file.to_string_lossy()).unwrap();
    let prepared_inv =
        crate::subagent_depth::fs::prepare(&loaded_doc, &jsonc::utf16("{\"invalidated\":true}\n")).unwrap();
    h.app.native.invalidate_test_endpoint(&live_endpoint);
    let inv_err = prepared_inv.commit_checked(super::super::mapped, || {
        super::super::guard_current(&h.app, &live_endpoint, None, &workspace_snap, None)
    });
    assert_eq!(inv_err, Err(super::super::fail(Status::SERVICE_UNAVAILABLE, "OpenCode service connection changed")));
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), before_replace);

    h.app.native.replace_test_endpoint(h.native_addr);
    let second_endpoint = h.app.native.endpoint().unwrap();
    let loaded_doc2 = crate::subagent_depth::fs::load(&h.global_file.to_string_lossy()).unwrap();
    let prepared_rep =
        crate::subagent_depth::fs::prepare(&loaded_doc2, &jsonc::utf16("{\"replaced\":true}\n")).unwrap();
    h.app.native.replace_test_endpoint(h.native_addr);
    let rep_err = prepared_rep.commit_checked(super::super::mapped, || {
        super::super::guard_current(&h.app, &second_endpoint, None, &workspace_snap, None)
    });
    assert_eq!(rep_err, Err(super::super::fail(Status::SERVICE_UNAVAILABLE, "OpenCode service connection changed")));
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), before_replace);
    let leftover_tmps: Vec<_> = fs::read_dir(h.global_file.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftover_tmps.is_empty(), "aborted commit_checked must remove temp files: {leftover_tmps:?}");

    // 13. Endpoint replaced while model catalog fails still fences the entire read with 503.
    {
        let app_clone = h.app.clone();
        let addr = h.native_addr;
        let mut g = h.mock.lock().unwrap();
        g.model_status = Status::SERVICE_UNAVAILABLE;
        g.on_model = Some(Box::new(move || {
            app_clone.native.replace_test_endpoint(addr);
        }));
    }
    let fenced_read = h.client.get(&get_url).send().await.unwrap();
    assert_eq!(fenced_read.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(h.mock.lock().unwrap().plugin_reads, 0);
}

#[tokio::test]
async fn audit_prefs_images_rechecks_inheritance_before_global_write() {
    let h = Harness::new(false).await;
    fs::write(&h.global_file, "{}").unwrap();
    h.mock.lock().unwrap().on_config = Some((
        2,
        Box::new(|mock| {
            fs::write(&mock.lower_file, r#"{"experimental":{"subagent_depth":7}}"#).unwrap();
            mock.include_lower = true;
        }),
    ));
    let response = h
        .client
        .put(h.url("/image-settings"))
        .json(&json!({"location":{"directory":h.project_str()},"generation":false}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::CONFLICT);
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), "{}");
}

#[tokio::test]
async fn audit_prefs_storage_read_only_project_preserves_global_default() {
    let h = Harness::new(false).await;
    fs::write(&h.global_file, "{}").unwrap();
    fs::write(&h.project_file, r#"{"experimental":{"media_blob":false}}"#).unwrap();
    let original = fs::metadata(&h.project_file).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&h.project_file, read_only).unwrap();
    let response = h
        .client
        .put(h.url("/image-settings"))
        .json(&json!({"location":{"directory":h.project_str()},"mediaStorage":true}))
        .send()
        .await
        .unwrap();
    fs::set_permissions(&h.project_file, original).unwrap();
    assert!(!response.status().is_success());
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), "{}");
}

#[tokio::test]
async fn audit_prefs_storage_rejects_project_override_awaiting_reload() {
    let h = Harness::new(false).await;
    let project = r#"{"experimental":{"media_blob":false}}"#;
    fs::write(&h.global_file, "{}").unwrap();
    fs::write(&h.project_file, project).unwrap();
    h.mock.lock().unwrap().stale_project = Some(json!({}));

    let response = h
        .client
        .put(h.url("/image-settings"))
        .json(&json!({"location":{"directory":h.project_str()},"mediaStorage":true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::CONFLICT);
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), "{}");
    assert_eq!(fs::read_to_string(&h.project_file).unwrap(), project);
}

#[tokio::test]
async fn audit_prefs_storage_new_project_override_cannot_silently_defeat_save() {
    let h = Harness::new(false).await;
    fs::write(&h.global_file, "{}").unwrap();
    fs::write(&h.project_file, "{}").unwrap();
    h.mock.lock().unwrap().on_config = Some((
        2,
        Box::new(|mock| {
            fs::write(&mock.project_file, r#"{"experimental":{"media_blob":false}}"#).unwrap();
        }),
    ));
    let url = h.url("/image-settings");
    let response = h
        .client
        .put(&url)
        .json(&json!({"location":{"directory":h.project_str()},"mediaStorage":true}))
        .send()
        .await
        .unwrap();
    if response.status() == Status::CONFLICT {
        assert_eq!(fs::read_to_string(&h.global_file).unwrap(), "{}");
    } else {
        assert_eq!(response.status(), Status::NO_CONTENT);
        let snapshot: Value =
            h.client.get(url).query(&[("directory", h.project_str())]).send().await.unwrap().json().await.unwrap();
        assert_eq!(snapshot["mediaStorage"]["effective"], true);
    }
}

#[tokio::test]
async fn image_settings_resolves_media_blob_per_key_on_opencode_2_7_and_newer() {
    let h = Harness::new_with_version(false, "2.7.0").await;
    let project = h.project_str();
    let get_url = format!("{}?directory={}", h.url("/image-settings"), encode_q(&project));
    let put_url = h.url("/image-settings");

    // 1. Unrelated project `experimental` block does not mask global `media_blob` on 2.7.0+.
    fs::write(
        &h.global_file,
        "{\n  // preserved\n  \"experimental\": { \"subagent_depth\": 2, \"media_blob\": true },\n  \"shell\": \"keep\"\n}\n",
    )
    .unwrap();
    let project_initial = "{\n  // project comment\n  \"experimental\": { \"subagent_depth\": 1 }\n}\n";
    fs::write(&h.project_file, project_initial).unwrap();
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["mediaStorage"], json!({ "global": true, "effective": true }));

    assert_eq!(
        h.client
            .put(&put_url)
            .json(&json!({ "location": { "directory": project }, "mediaStorage": false }))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    assert_eq!(parse_jsonc_file(&h.global_file).unwrap()["experimental"]["media_blob"], false);
    assert_eq!(fs::read_to_string(&h.project_file).unwrap(), project_initial);

    {
        let mut g = h.mock.lock().unwrap();
        g.config_reads = 0;
        let project_file_clone = h.project_file.clone();
        g.on_config = Some((
            2,
            Box::new(move |_| {
                fs::write(&project_file_clone, r#"{"experimental":{"subagent_depth":3}}"#).unwrap();
            }),
        ));
    }
    assert_eq!(
        h.client
            .put(&put_url)
            .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    assert_eq!(parse_jsonc_file(&h.global_file).unwrap()["experimental"]["media_blob"], true);
    assert_eq!(fs::read_to_string(&h.project_file).unwrap(), r#"{"experimental":{"subagent_depth":3}}"#);

    // 2. Ancestor block overrides `mediaStorage` only when it sets `media_blob`.
    fs::write(&h.ancestor_file, r#"{"experimental":{"image_generate":false}}"#).unwrap();
    h.mock.lock().unwrap().include_ancestor = true;
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["generation"]["effective"], false);
    assert_eq!(snap["generation"]["override"], json!({ "path": h.ancestor_file.to_string_lossy() }));
    assert_eq!(snap["mediaStorage"], json!({ "global": true, "effective": true }));

    fs::write(&h.ancestor_file, r#"{"experimental":{"image_generate":false,"media_blob":false}}"#).unwrap();
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(
        snap["mediaStorage"],
        json!({ "global": true, "effective": false, "override": { "path": h.ancestor_file.to_string_lossy() } })
    );
    h.mock.lock().unwrap().include_ancestor = false;
    let _ = fs::remove_file(&h.ancestor_file);

    // 3. Explicit project `media_blob` is reported and edited; removing the key mid-save returns 409.
    fs::write(
        &h.project_file,
        "{\n  // project comment\n  \"experimental\": { \"subagent_depth\": 1, \"media_blob\": false }\n}\n",
    )
    .unwrap();
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(
        snap["mediaStorage"],
        json!({ "global": true, "effective": false, "project": { "path": h.project_file.to_string_lossy() } })
    );
    assert_eq!(
        h.client
            .put(&put_url)
            .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    let project_saved = fs::read_to_string(&h.project_file).unwrap();
    assert!(project_saved.contains("// project comment"));
    assert_eq!(
        parse_jsonc_file(&h.project_file).unwrap()["experimental"],
        json!({ "subagent_depth": 1, "media_blob": true })
    );

    {
        let mut g = h.mock.lock().unwrap();
        g.config_reads = 0;
        let project_file_clone = h.project_file.clone();
        // 1st config read = context(), 2nd = Global edit, 3rd = Project edit.
        g.on_config = Some((
            3,
            Box::new(move |_| {
                fs::write(&project_file_clone, r#"{"experimental":{"subagent_depth":1}}"#).unwrap();
            }),
        ));
    }
    let removed_key = h
        .client
        .put(&put_url)
        .json(&json!({ "location": { "directory": project }, "mediaStorage": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(removed_key.status(), Status::CONFLICT);
    assert_eq!(fs::read_to_string(&h.project_file).unwrap(), r#"{"experimental":{"subagent_depth":1}}"#);

    // 4. Lower-priority `experimental` block still sets `blockedBy` for non-flag keys like `subagent_depth`.
    fs::write(&h.global_file, r#"{"shell":"keep"}"#).unwrap();
    fs::write(&h.lower_file, r#"{"experimental":{"subagent_depth":7}}"#).unwrap();
    h.mock.lock().unwrap().include_lower = true;
    let snap: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(snap["blockedBy"], json!({ "path": h.lower_file.to_string_lossy() }));
    let blocked = h
        .client
        .put(&put_url)
        .json(&json!({ "location": { "directory": project }, "mediaStorage": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), Status::CONFLICT);
    assert!(blocked.json::<Value>().await.unwrap()["error"].as_str().unwrap().contains("hide inherited experimental"));
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), r#"{"shell":"keep"}"#);
}
