use std::{fs, net::SocketAddr, time::Duration};

use axum::http::{StatusCode as Status, header};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Harness, encode_q, parse_jsonc_file};
use crate::worktrees::fence;

async fn send_raw_http(addr: SocketAddr, raw: &str, half_close: bool) -> String {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(raw.as_bytes()).await.unwrap();
    if half_close {
        let _ = stream.shutdown().await;
    }
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn websearch_settings_preserves_jsonc_enforces_scopes_fences_and_fastify_parity() {
    let h = Harness::new(false).await;
    fs::write(
        &h.global_file,
        "{\n  // keep me\n  \"websearch\": {\"provider\":\"alpha\", \"future\":42},\n  \"plugins\":[], \"shell\":\"foreign-shell\"\n}\n",
    )
    .unwrap();
    fs::write(&h.project_file, "{\"websearch\":false, \"mcp\":{\"servers\":{\"foreign\":{\"codemode\":false}}}}")
        .unwrap();

    let project = h.project_str();
    let get_url = format!("{}?directory={}", h.url("/websearch-settings"), encode_q(&project));

    // Effective and per-scope selections are available without the plugin inventory.
    h.mock.lock().unwrap().plugin_unavailable = true;
    let resp = h.client.get(&get_url).send().await.unwrap();
    assert_eq!(resp.status(), Status::OK);
    assert_eq!(h.mock.lock().unwrap().plugin_reads, 0);
    let snap: Value = resp.json().await.unwrap();
    assert_eq!(snap["effective"], json!(false));
    assert_eq!(snap["scopes"].as_array().unwrap().len(), 2);
    assert_eq!(snap["scopes"][0]["scope"], "global");
    assert_eq!(snap["scopes"][0]["selection"], "alpha");
    assert_eq!(snap["scopes"][1]["scope"], "project");
    assert_eq!(snap["scopes"][1]["selection"], false);

    // 2. Updating global provider keeps comments, sibling `future: 42`, foreign `shell`, and leaves project untouched.
    let put_global = h
        .client
        .put(h.url("/websearch-settings"))
        .json(&json!({ "location": { "directory": project }, "scope": "global", "provider": "beta" }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_global.status(), Status::NO_CONTENT);
    let updated_global = fs::read_to_string(&h.global_file).unwrap();
    assert!(updated_global.contains("// keep me"));
    let parsed_global = parse_jsonc_file(&h.global_file).unwrap();
    assert_eq!(parsed_global["websearch"], json!({ "provider": "beta", "future": 42 }));
    assert_eq!(parsed_global["shell"], "foreign-shell");
    assert_eq!(parse_jsonc_file(&h.project_file).unwrap()["websearch"], false);

    // 3. Resetting project to `null` removes the key so global ("beta") becomes effective while keeping foreign keys.
    let reset_project = h
        .client
        .put(h.url("/websearch-settings"))
        .json(&json!({ "location": { "directory": project }, "scope": "project", "provider": null }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset_project.status(), Status::NO_CONTENT);
    let after_reset: Value = h.client.get(&get_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(after_reset["effective"], "beta");
    assert_eq!(parse_jsonc_file(&h.project_file).unwrap()["mcp"]["servers"]["foreign"]["codemode"], false);

    // 4. Concurrent writes on the same scope serialize cleanly without conflict.
    let (r1, r2) = tokio::join!(
        h.client
            .put(h.url("/websearch-settings"))
            .json(&json!({ "location": { "directory": project }, "scope": "project", "provider": "random" }))
            .send(),
        h.client
            .put(h.url("/websearch-settings"))
            .json(&json!({ "location": { "directory": project }, "scope": "project", "provider": false }))
            .send(),
    );
    assert_eq!(r1.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(r2.unwrap().status(), Status::NO_CONTENT);

    // 5. BOM + CRLF + tab indentation preserved across edits.
    fs::write(&h.project_file, "\u{feff}{\r\n\t\"websearch\":false,\r\n\t\"shell\":\"keep\"\r\n}\r\n").unwrap();
    let bom_resp = h
        .client
        .put(h.url("/websearch-settings"))
        .json(&json!({ "location": { "directory": project }, "scope": "project", "provider": "random" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bom_resp.status(), Status::NO_CONTENT);
    let bom_text = fs::read_to_string(&h.project_file).unwrap();
    assert!(bom_text.starts_with('\u{feff}'));
    assert!(bom_text.contains("\r\n\t"));
    assert_eq!(parse_jsonc_file(&h.project_file).unwrap()["shell"], "keep");

    // 6. Duplicate keys fail closed with 422 on PUT and generic 503 on GET.
    fs::write(&h.project_file, "{\"websearch\":false,\"websearch\":{\"provider\":\"alpha\"}}").unwrap();
    let dup_put = h
        .client
        .put(h.url("/websearch-settings"))
        .json(&json!({ "location": { "directory": project }, "scope": "project", "provider": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_put.status(), Status::UNPROCESSABLE_ENTITY);
    let dup_get = h.client.get(&get_url).send().await.unwrap();
    assert_eq!(dup_get.status(), Status::SERVICE_UNAVAILABLE);
    fs::write(&h.project_file, "{}").unwrap();

    // 7. Unknown workspace -> 404; foreign directory -> 403; active worktree deletion fence -> 409.
    let missing = h
        .client
        .get(format!("{}/api/workspaces/unknown/websearch-settings?directory={}", h.base, encode_q(&project)))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), Status::NOT_FOUND);

    let foreign_dir = h._dir.0.join("foreign");
    fs::create_dir_all(&foreign_dir).unwrap();
    let foreign_resp = h
        .client
        .put(h.url("/websearch-settings"))
        .json(
            &json!({ "location": { "directory": foreign_dir.to_string_lossy() }, "scope": "global", "provider": null }),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(foreign_resp.status(), Status::FORBIDDEN);

    let ws_fence = fence::identity(&h.project_dir);
    let _blocked = fence::block(&[ws_fence]).await.unwrap();
    let fenced = h
        .client
        .put(h.url("/websearch-settings"))
        .json(&json!({ "location": { "directory": project }, "scope": "project", "provider": null }))
        .send()
        .await
        .unwrap();
    assert_eq!(fenced.status(), Status::CONFLICT);
    assert_eq!(fenced.json::<Value>().await.unwrap(), json!({ "error": "Worktree deletion is in progress" }));
    drop(_blocked);

    // 8. Validation rejections (400) & Fastify HTTP parity (400 empty/invalid JSON, 415, 413 Connection: close, 404 POST).
    for bad in [
        json!({ "provider": false }),
        json!({ "location": { "directory": project, "workspaceID": "legacy" }, "scope": "project", "provider": false }),
        json!({ "location": { "directory": project }, "scope": "global", "provider": "alpha", "path": "/arbitrary" }),
    ] {
        let r = h.client.put(h.url("/websearch-settings")).json(&bad).send().await.unwrap();
        assert_eq!(r.status(), Status::BAD_REQUEST);
        assert!(r.headers().get(header::CONNECTION).is_none(), "route validation 400 must not force Connection: close");
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Invalid web search settings request" }));
    }

    let empty_json = h
        .client
        .put(h.url("/websearch-settings"))
        .header(header::CONTENT_TYPE, "application/json")
        .body("")
        .send()
        .await
        .unwrap();
    assert_eq!(empty_json.status(), Status::BAD_REQUEST);
    assert_eq!(
        empty_json.headers().get(header::CONNECTION).and_then(|v| v.to_str().ok()),
        Some("close"),
        "Fastify JSON parser 400 must set Connection: close"
    );
    assert_eq!(empty_json.json::<Value>().await.unwrap()["code"], "FST_ERR_CTP_EMPTY_JSON_BODY");

    // Subfolder inside a non-Git workspace root is owned when Git is installed (TS native-worktrees.ts:66).
    let sub_dir = h.project_dir.join("sub");
    fs::create_dir_all(&sub_dir).unwrap();
    let sub_str = sub_dir.to_string_lossy().into_owned();
    let sub_get = h
        .client
        .get(format!("{}?directory={}", h.url("/websearch-settings"), encode_q(&sub_str)))
        .send()
        .await
        .unwrap();
    assert_eq!(sub_get.status(), Status::OK);
    let sub_put = h
        .client
        .put(h.url("/websearch-settings"))
        .json(&json!({ "location": { "directory": sub_str }, "scope": "project", "provider": "exa" }))
        .send()
        .await
        .unwrap();
    assert_eq!(sub_put.status(), Status::NO_CONTENT);
    assert_eq!(
        parse_jsonc_file(&sub_dir.join(".opencode").join("opencode.jsonc")).unwrap()["websearch"],
        json!({ "provider": "exa" })
    );

    let bad_ct = h
        .client
        .put(h.url("/websearch-settings"))
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_ct.status(), Status::UNSUPPORTED_MEDIA_TYPE);
    assert!(bad_ct.headers().get(header::CONNECTION).is_none(), "415 must not force Connection: close");

    // Without Content-Type, Content-Length: 00 is not literally "0" and must return 415 like Fastify 5.
    let zero_zero_no_ct = send_raw_http(
        h.server_addr,
        &format!(
            "PUT {} HTTP/1.1\r\nHost: {}\r\nContent-Length: 00\r\nConnection: close\r\n\r\n",
            h.path("/websearch-settings"),
            h.server_addr
        ),
        false,
    )
    .await;
    assert!(zero_zero_no_ct.starts_with("HTTP/1.1 415 "), "got: {zero_zero_no_ct}");
    assert!(zero_zero_no_ct.contains("FST_ERR_CTP_INVALID_MEDIA_TYPE"), "got: {zero_zero_no_ct}");

    // Unsupported Content-Type with Content-Length > 1 MiB must return 415 immediately (not 413).
    let bad_ct_large = send_raw_http(
        h.server_addr,
        &format!(
            "PUT {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            h.path("/websearch-settings"),
            h.server_addr,
            1024 * 1024 + 16
        ),
        false,
    )
    .await;
    assert!(bad_ct_large.starts_with("HTTP/1.1 415 "), "got: {bad_ct_large}");

    // Chunked PUT without Content-Type must return 415 immediately without waiting for the terminal chunk.
    let chunked_no_ct = send_raw_http(
        h.server_addr,
        &format!(
            "PUT {} HTTP/1.1\r\nHost: {}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            h.path("/websearch-settings"),
            h.server_addr
        ),
        false,
    )
    .await;
    assert!(chunked_no_ct.starts_with("HTTP/1.1 415 "), "got: {chunked_no_ct}");

    // Truncated body stream (premature EOF) returns empty transport 400 with Connection: close.
    let truncated = send_raw_http(
        h.server_addr,
        &format!(
            "PUT {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: 64\r\n\r\n{{\"a\":",
            h.path("/websearch-settings"),
            h.server_addr
        ),
        true,
    )
    .await;
    assert!(truncated.starts_with("HTTP/1.1 400 "), "got: {truncated}");
    assert!(truncated.to_ascii_lowercase().contains("\r\nconnection: close\r\n"), "got: {truncated}");
    let (_, truncated_body) = truncated.split_once("\r\n\r\n").unwrap();
    assert!(truncated_body.is_empty(), "truncated EOF 400 body must be empty, got: {truncated}");

    let oversized = send_raw_http(
        h.server_addr,
        &format!(
            "PUT {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            h.path("/websearch-settings"),
            h.server_addr,
            1024 * 1024 + 16
        ),
        false,
    )
    .await;
    assert!(oversized.starts_with("HTTP/1.1 413 "), "got: {oversized}");
    assert!(oversized.to_ascii_lowercase().contains("\r\nconnection: close\r\n"), "got: {oversized}");
    assert!(oversized.contains("FST_ERR_CTP_BODY_TOO_LARGE"), "got: {oversized}");

    let post_404 = h.client.post(h.url("/websearch-settings")).send().await.unwrap();
    assert_eq!(post_404.status(), Status::NOT_FOUND);
    assert_eq!(post_404.json::<Value>().await.unwrap(), json!({ "message": "Not Found" }));

    // 9. Cached NonGit root replaced by a link/junction to another folder under app.scope must be refused.
    let redirected_target = h._dir.0.join("redirected_target");
    fs::create_dir_all(&redirected_target).unwrap();
    fs::remove_dir_all(&h.project_dir).unwrap();
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&h.project_dir)
            .arg(&redirected_target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {:?}", out);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&redirected_target, &h.project_dir).unwrap();
    }
    let missing_sub = redirected_target.join("missing_sub");
    let redirected_put = h
        .client
        .put(h.url("/websearch-settings"))
        .json(&json!({
            "location": { "directory": missing_sub.to_string_lossy() },
            "scope": "project",
            "provider": "exa"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(redirected_put.status(), Status::FORBIDDEN);
    assert!(!missing_sub.exists(), "redirected NonGit root must never admit external writes");
}
