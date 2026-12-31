use std::fs;

use axum::http::StatusCode as Status;
use serde_json::{Value, json};

use super::{Harness, PanelLocations};

#[tokio::test]
async fn config_files_use_the_connected_daemons_global_directory() {
    let h = Harness::new(false).await;
    fs::write(&h.lower_file, b"{\"username\":\"xdg\xff\"}").unwrap();
    let list: Value = h
        .client
        .get(format!("{}/api/config-files", h.base))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list[0]["path"], json!(h.lower_file));
    assert_eq!(list[0]["exists"], json!(true));
    assert_eq!(list[1]["exists"], json!(false));
    let url = format!("{}/api/config-files/opencode-global-config/content", h.base);
    let read: Value = h.client.get(&url).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(read["contents"], r#"{"username":"xdg�"}"#);
    assert_eq!(read["path"], json!(h.lower_file));
    assert_eq!(
        read["contentHash"],
        format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"{\"username\":\"xdg\xff\"}"))
    );
    let updated = r#"{"username":"saved"}"#;
    let response =
        h.client.put(&url).json(&json!({"contents":updated,"expectedVersion":read["version"]})).send().await.unwrap();
    assert_eq!(response.status(), Status::NO_CONTENT);
    assert_eq!(fs::read_to_string(&h.lower_file).unwrap(), updated);
    let response = h.client.put(url).json(&json!({"contents":"{}"})).send().await.unwrap();
    assert_eq!(response.status(), Status::NO_CONTENT);
    assert_eq!(fs::read_to_string(&h.lower_file).unwrap(), "{}");
}

#[tokio::test]
async fn config_files_list_reports_jsonc_existence() {
    let h = Harness::new(false).await;
    let jsonc = h.lower_file.parent().unwrap().join("opencode.jsonc");
    fs::write(&jsonc, "{}\n").unwrap();
    let list: Value = h
        .client
        .get(format!("{}/api/config-files", h.base))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list[0]["exists"], json!(false));
    assert_eq!(list[1]["exists"], json!(true));
    assert_eq!(list[1]["path"], json!(jsonc));
}

#[tokio::test]
async fn raw_config_save_rechecks_the_daemon_directory_before_writing() {
    let h = Harness::new(false).await;
    let original = r#"{"kept":true}"#;
    fs::write(&h.lower_file, original).unwrap();
    let url = format!("{}/api/config-files/opencode-global-config/content", h.base);
    let read: Value = h.client.get(&url).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let replacement = h._dir.0.join("new-global");
    fs::create_dir(&replacement).unwrap();
    {
        let mut mock = h.mock.lock().unwrap();
        let target = mock.config_reads + 2;
        let next = replacement.clone();
        mock.on_config = Some((
            target,
            Box::new(move |mock| {
                mock.global_dir = next.clone();
            }),
        ));
    }
    let response =
        h.client.put(url).json(&json!({"contents":"{}","expectedVersion":read["version"]})).send().await.unwrap();
    assert_eq!(response.status(), Status::CONFLICT);
    assert_eq!(fs::read_to_string(&h.lower_file).unwrap(), original);
    assert!(!replacement.join("opencode.json").exists());
}

#[tokio::test]
async fn panel_images_status_uses_owned_session_worktree_and_fences_moves() {
    async fn git(path: &std::path::Path, args: &[&str]) {
        let out = crate::git::command(path, args).output().await.unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new(false).await;
    let linked = h._dir.0.join("linked");
    let foreign = h._dir.0.join("foreign");
    fs::create_dir(&foreign).unwrap();
    git(&h.project_dir, &["init", "--quiet"]).await;
    git(
        &h.project_dir,
        &["-c", "user.name=Fixture", "-c", "user.email=fixture@invalid", "commit", "--allow-empty", "-m", "root"],
    )
    .await;
    git(&h.project_dir, &["worktree", "add", "--detach", linked.to_str().unwrap()]).await;
    git(&foreign, &["init", "--quiet"]).await;
    fs::write(&h.global_file, "{}").unwrap();
    fs::write(&h.project_file, r#"{"experimental":{"image_generate":false}}"#).unwrap();
    fs::write(linked.join("opencode.jsonc"), r#"{"experimental":{"image_generate":"openai/gpt-image-2"}}"#).unwrap();
    let root_location = json!({"directory": h.project_dir});
    let linked_location = json!({"directory": linked});
    h.mock.lock().unwrap().panel = Some(PanelLocations {
        root: h.project_dir.clone(),
        linked: linked.clone(),
        session: root_location.clone(),
        agent_reads: 0,
        move_on_agent: None,
    });

    let digest = "a".repeat(64);
    crate::storage::write(
        &h.app.data.join("panel-scripts.json"),
        &json!({"version":1,"records":[{
            "manifest":{
                "id":"fixture.images","name":"Images","version":"1.0.0","apiVersion":1,
                "author":"Fixture","license":"MIT","repository":"https://github.com/fixture/images",
                "permissions":["session.context","session.images.read","integration.viewport"]
            },
            "files":{"init.js":"module.exports = {};"},"digest":digest,"enabled":true
        }]}),
    )
    .unwrap();
    let call = |session: Option<&str>| {
        let mut body = json!({"instanceId":h.workspace_id,"digest":digest,"method":"images.status"});
        if let Some(id) = session {
            body["sessionID"] = json!(id);
        }
        h.client.post(format!("{}/api/panel-scripts/fixture.images/call", h.base)).json(&body).send()
    };
    for session in [None, Some("ses_images")] {
        let status: Value = call(session).await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(status["generation"], "disabled");
        assert_eq!(status["imageModels"], false);
        assert_eq!(status["designAgent"], "absent");
    }

    h.mock.lock().unwrap().panel.as_mut().unwrap().session = linked_location.clone();
    let status: Value = call(Some("ses_images")).await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(status["generation"], "available");
    assert_eq!(status["imageModels"], true);
    assert_eq!(status["designAgent"], "present");
    assert_eq!(status["contentVersion"], 4);
    let viewport = json!({
        "instanceId":h.workspace_id, "digest":digest, "sessionID":"ses_images",
        "input":{"integration":"fixture"}
    });
    let url = format!("{}/api/panel-scripts/fixture.images", h.base);
    let mut state = viewport.clone();
    state["method"] = json!("viewport.state");
    let state: Value = h
        .client
        .post(format!("{url}/call"))
        .json(&state)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["status"], "ready");
    let frame = h.client.post(format!("{url}/viewport-frame")).json(&viewport).send().await.unwrap();
    assert_eq!(frame.status(), Status::OK);
    assert_eq!(frame.bytes().await.unwrap().as_ref(), [1_u8, 2, 3]);

    let before = {
        let mut mock = h.mock.lock().unwrap();
        let panel = mock.panel.as_mut().unwrap();
        panel.session = json!({"directory":foreign});
        (panel.agent_reads, mock.config_reads, mock.model_reads)
    };
    assert_eq!(call(Some("ses_images")).await.unwrap().status(), Status::FORBIDDEN);
    {
        let mut mock = h.mock.lock().unwrap();
        assert_eq!((mock.panel.as_ref().unwrap().agent_reads, mock.config_reads, mock.model_reads), before);
        let panel = mock.panel.as_mut().unwrap();
        panel.session = linked_location;
        panel.move_on_agent = Some(root_location);
    }
    assert_eq!(call(Some("ses_images")).await.unwrap().status(), Status::CONFLICT);

    let before_agents = {
        let mut mock = h.mock.lock().unwrap();
        let config_read = mock.config_reads + 1;
        mock.on_config = Some((
            config_read,
            Box::new(move |_| {
                fs::rename(&linked, linked.with_file_name("removed")).unwrap();
            }),
        ));
        let panel = mock.panel.as_mut().unwrap();
        panel.session = json!({"directory":panel.linked});
        panel.agent_reads
    };
    let response = call(Some("ses_images")).await.unwrap();
    assert!(matches!(response.status(), Status::FORBIDDEN | Status::SERVICE_UNAVAILABLE));
    assert_eq!(h.mock.lock().unwrap().panel.as_ref().unwrap().agent_reads, before_agents);
}
