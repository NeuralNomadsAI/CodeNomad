#[cfg(not(target_arch = "wasm32"))]
mod agents_refresh;
mod badge_pruning;
mod external_permissions;
mod global_forms_scan;
#[cfg(not(target_arch = "wasm32"))]
mod http_lane_bypass;
#[cfg(not(target_arch = "wasm32"))]
mod http_lane_stalls;
mod lanes_and_recovery;
mod notifications;
mod pending_replies;
mod permission_reconcile_recovery;
mod session_models;

#[cfg(not(target_arch = "wasm32"))]
async fn serve_v1_permission_approval(
    http: &crate::files::test_http::Http,
    id: &str,
    decision: &str,
    row: &serde_json::Value,
    after_list: serde_json::Value,
) {
    let check_perm = http.accept().await;
    assert!(
        check_perm
            .header
            .starts_with("GET /workspaces/owned/instance/api/session/session/permission "),
        "{}",
        check_perm.header
    );
    check_perm
        .reply(200, serde_json::json!({"data": [row]}))
        .await;

    let detail_perm = http.accept().await;
    let detail_prefix =
        format!("GET /workspaces/owned/instance/api/session/session/permission/{id} ");
    assert!(
        detail_perm.header.starts_with(&detail_prefix),
        "{}",
        detail_perm.header
    );
    detail_perm
        .reply(200, serde_json::json!({"data": row}))
        .await;

    let reply_perm = http.accept().await;
    let reply_prefix =
        format!("POST /workspaces/owned/instance/api/session/session/permission/{id}/reply ");
    assert!(
        reply_perm.header.starts_with(&reply_prefix),
        "{}",
        reply_perm.header
    );
    assert!(
        reply_perm.header.lines().any(|line| {
            line.split_once(':').is_some_and(|(k, v)| {
                k.eq_ignore_ascii_case("x-codenomad-permission-review") && v.trim() == "v1"
            })
        }),
        "{}",
        reply_perm.header
    );
    assert_eq!(
        reply_perm.body,
        serde_json::json!({"decision": decision, "message": ""})
    );
    reply_perm.reply(200, serde_json::json!({"ok": true})).await;

    let refresh_perm = http.accept().await;
    assert!(
        refresh_perm
            .header
            .starts_with("GET /workspaces/owned/instance/api/session/session/permission "),
        "{}",
        refresh_perm.header
    );
    refresh_perm.reply(200, after_list).await;
}
