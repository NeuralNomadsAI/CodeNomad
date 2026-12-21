//! Synthetic qualification tests for U3 permission projections and v2 proofs.
use super::{
    PermissionReceiptFields, PermissionSummary,
    review::{PendingReviewMetadata, ReviewCheck, project_permission_source, verify_pending_review},
    review_projection::{
        ArtifactPublishReview, ArtifactVisibility, AutomationPayload, AutomationReview, AutomationTrigger,
        MAX_AUTOMATION_BODY_BYTES, MAX_AUTOMATION_TOOLS, PermissionReviewDetail, review_proof_v2,
    },
};
use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn automation_shell_row() -> Value {
    json!({
        "id": "per_auto_sh",
        "sessionID": "ses_1",
        "action": "shell",
        "resources": ["echo nightly"],
        "message": "Run scheduled shell task",
        "source": {"type": "tool", "messageID": "msg_1", "id": "call_1"},
        "metadata": {
            "automation": "nightly-backup",
            "unattended": true,
            "trigger": {"type": "cron", "cron": "0 3 * * *", "tz": "Europe/Paris"},
            "command": "echo nightly",
            "required": true,
            "partID": "prt_1"
        }
    })
}

fn automation_code_row() -> Value {
    json!({
        "id": "per_auto_code",
        "sessionID": "ses_1",
        "action": "code",
        "resources": ["nightly-sync"],
        "message": "Run scheduled code task",
        "metadata": {
            "automation": "nightly-sync",
            "unattended": true,
            "trigger": {"type": "every", "every": "15m"},
            "code": "await tools.fs.read({ path: 'README.md' })",
            "tools": ["fs.read", "git.status"]
        }
    })
}

fn artifact_publish_row() -> Value {
    json!({
        "id": "per_art_1",
        "sessionID": "ses_1",
        "action": "artifact_publish",
        "resources": ["github-gist:public"],
        "save": ["github-gist:public"],
        "message": "Publish artifact",
        "metadata": {
            "title": "Release report",
            "provider": "github-gist",
            "destination": "github-gist",
            "visibility": "public"
        }
    })
}

fn decode_receipt_row(row: &Value) -> PermissionReceiptFields<PendingReviewMetadata> {
    serde_json::from_value(row.clone()).unwrap()
}

fn project(row: &Value, session: &str, id: &str) -> Value {
    let raw = json!({"data": row}).to_string();
    let projected = project_permission_source(raw.as_bytes(), session, id).unwrap();
    serde_json::from_slice(&projected).unwrap()
}

#[test]
fn summary_defers_guarded_categories_and_strips_raw_fields() {
    let mut shell: PermissionSummary = serde_json::from_value(automation_shell_row()).unwrap();
    let is_auto = shell.metadata.as_ref().is_some_and(|m| m.automation || m.unattended);
    assert!(is_auto);
    shell.metadata.as_mut().unwrap().review_deferred = true;
    let encoded = serde_json::to_value(&shell).unwrap();
    assert_eq!(encoded["metadata"]["codenomadReviewDeferred"], true);
    assert!(encoded["metadata"].get("command").is_none());
    assert!(encoded["metadata"].get("trigger").is_none());
    assert!(encoded["metadata"].get("automation").is_none());

    let mut artifact: PermissionSummary = serde_json::from_value(artifact_publish_row()).unwrap();
    artifact.metadata.as_mut().unwrap().review_deferred = true;
    let encoded = serde_json::to_value(&artifact).unwrap();
    assert_eq!(encoded["metadata"]["codenomadReviewDeferred"], true);
    assert!(encoded["metadata"].get("title").is_none());
    assert!(encoded["metadata"].get("destination").is_none());
    assert!(encoded["metadata"].get("visibility").is_none());

    let ordinary: PermissionSummary = serde_json::from_value(json!({
        "id": "per_ord",
        "sessionID": "ses_1",
        "action": "bash",
        "resources": ["git status"],
        "metadata": {"input": {"secret": "hidden"}}
    }))
    .unwrap();
    let encoded = serde_json::to_value(&ordinary).unwrap();
    assert!(encoded["metadata"].get("codenomadReviewDeferred").is_none());
    assert!(encoded["metadata"].get("input").is_none());
}

#[test]
fn detail_projection_keeps_only_qualified_fields_and_strips_input_and_mcp_args() {
    // Ordinary permission with metadata.input and diff: diff kept, input stripped.
    let ordinary = json!({
        "id": "per_ord",
        "sessionID": "ses_1",
        "action": "edit",
        "resources": ["a.rs"],
        "metadata": {
            "diff": "+new\n",
            "path": "a.rs",
            "input": {"secret": "do-not-expose"},
            "mcpArgs": {"token": "abc"}
        }
    });
    let projected = project(&ordinary, "ses_1", "per_ord");
    assert_eq!(projected["data"]["metadata"]["diff"], "+new\n");
    assert_eq!(projected["data"]["metadata"]["path"], "a.rs");
    assert!(projected["data"]["metadata"].get("input").is_none());
    assert!(projected["data"]["metadata"].get("mcpArgs").is_none());

    // Valid unattended shell automation.
    let projected_shell = project(&automation_shell_row(), "ses_1", "per_auto_sh");
    assert_eq!(projected_shell["data"]["metadata"]["automation"], "nightly-backup");
    assert_eq!(projected_shell["data"]["metadata"]["unattended"], true);
    assert_eq!(projected_shell["data"]["metadata"]["command"], "echo nightly");
    assert_eq!(projected_shell["data"]["metadata"]["trigger"]["type"], "cron");
    assert_eq!(projected_shell["data"]["metadata"]["trigger"]["tz"], "Europe/Paris");
    assert_eq!(projected_shell["data"]["metadata"]["partID"], "prt_1");
    assert!(projected_shell["data"]["metadata"].get("required").is_none());
    assert!(projected_shell["data"]["metadata"].get("codenomadReviewUnavailable").is_none());

    // Valid unattended code automation.
    let projected_code = project(&automation_code_row(), "ses_1", "per_auto_code");
    assert_eq!(projected_code["data"]["metadata"]["code"], "await tools.fs.read({ path: 'README.md' })");
    assert_eq!(projected_code["data"]["metadata"]["tools"], json!(["fs.read", "git.status"]));
    assert!(projected_code["data"]["metadata"].get("codenomadReviewUnavailable").is_none());

    // Valid artifact_publish.
    let projected_art = project(&artifact_publish_row(), "ses_1", "per_art_1");
    assert_eq!(projected_art["data"]["metadata"]["title"], "Release report");
    assert_eq!(projected_art["data"]["metadata"]["provider"], "github-gist");
    assert_eq!(projected_art["data"]["metadata"]["destination"], "github-gist");
    assert_eq!(projected_art["data"]["metadata"]["visibility"], "public");
    assert!(projected_art["data"]["metadata"].get("codenomadReviewUnavailable").is_none());
}

#[test]
fn incomplete_ambiguous_oversized_or_unqualified_guarded_requests_become_unavailable() {
    let cases = vec![
        // Event trigger carrying raw MCP arguments.
        json!({
            "id": "p", "sessionID": "s", "action": "code", "resources": ["r"],
            "metadata": {
                "automation": "on-push", "unattended": true,
                "trigger": {"type": "event", "server": "mcp", "event": "push", "args": {"secret": "tok"}},
                "code": "run()", "tools": ["mcp.push"]
            }
        }),
        // Missing unattended: true.
        json!({
            "id": "p", "sessionID": "s", "action": "shell", "resources": ["ls"],
            "metadata": {"automation": "n", "unattended": false, "trigger": {"type": "at", "at": "2026-12-22T00:00:00Z"}, "command": "ls"}
        }),
        // Both command and code.
        json!({
            "id": "p", "sessionID": "s", "action": "shell", "resources": ["ls"],
            "metadata": {"automation": "n", "unattended": true, "trigger": {"type": "at", "at": "2026-12-22T00:00:00Z"}, "command": "ls", "code": "x()", "tools": []}
        }),
        // Code without declared tools.
        json!({
            "id": "p", "sessionID": "s", "action": "code", "resources": ["n"],
            "metadata": {"automation": "n", "unattended": true, "trigger": {"type": "every", "every": "1h"}, "code": "x()"}
        }),
        // Extra unqualified metadata key (metadata.input).
        json!({
            "id": "p", "sessionID": "s", "action": "shell", "resources": ["ls"],
            "metadata": {"automation": "n", "unattended": true, "trigger": {"type": "every", "every": "1h"}, "command": "ls", "input": {"raw": 1}}
        }),
        // Spoofed CodeNomad review marker from upstream.
        json!({
            "id": "p", "sessionID": "s", "action": "shell", "resources": ["ls"],
            "metadata": {"automation": "n", "unattended": true, "trigger": {"type": "every", "every": "1h"}, "command": "ls", "codenomadReviewDeferred": true}
        }),
        // Oversized automation body.
        json!({
            "id": "p", "sessionID": "s", "action": "shell", "resources": ["ls"],
            "metadata": {"automation": "n", "unattended": true, "trigger": {"type": "every", "every": "1h"}, "command": "x".repeat(MAX_AUTOMATION_BODY_BYTES + 1)}
        }),
        // Too many declared tools.
        json!({
            "id": "p", "sessionID": "s", "action": "code", "resources": ["n"],
            "metadata": {
                "automation": "n", "unattended": true,
                "trigger": {"type": "every", "every": "1h"},
                "code": "run()",
                "tools": (0..=MAX_AUTOMATION_TOOLS).map(|i| format!("t{i}")).collect::<Vec<_>>()
            }
        }),
        // artifact_publish without metadata.
        json!({"id": "p", "sessionID": "s", "action": "artifact_publish", "resources": ["gist:local"]}),
        // artifact_publish resource mismatch.
        json!({
            "id": "p", "sessionID": "s", "action": "artifact_publish", "resources": ["other:private"],
            "metadata": {"title": "T", "provider": "gist", "destination": "gist", "visibility": "public"}
        }),
        // artifact_publish wildcard save scope mismatch.
        json!({
            "id": "p", "sessionID": "s", "action": "artifact_publish", "resources": ["gist:local"], "save": ["*"],
            "metadata": {"title": "T", "provider": "gist", "destination": "gist", "visibility": "local"}
        }),
        // artifact_publish invalid visibility.
        json!({
            "id": "p", "sessionID": "s", "action": "artifact_publish", "resources": ["gist:unlisted"],
            "metadata": {"title": "T", "provider": "gist", "destination": "gist", "visibility": "unlisted"}
        }),
    ];

    for (idx, row) in cases.iter().enumerate() {
        let projected = project(row, "s", "p");
        assert_eq!(
            projected["data"]["metadata"]["codenomadReviewUnavailable"], true,
            "case {idx} must project as unavailable"
        );
        assert!(projected["data"]["metadata"].get("command").is_none(), "case {idx} strips command");
        assert!(projected["data"]["metadata"].get("code").is_none(), "case {idx} strips code");
        assert!(projected["data"]["metadata"].get("input").is_none(), "case {idx} strips input");
        assert!(projected["data"]["metadata"].get("trigger").is_none(), "case {idx} strips trigger");
        assert!(projected["data"]["metadata"].get("destination").is_none(), "case {idx} strips destination");

        let receipt_row = decode_receipt_row(row);
        assert!(
            verify_pending_review(&receipt_row, "s", "p", ReviewCheck::Reject).is_ok(),
            "case {idx} must preserve reject by exact identity"
        );
        let dummy_v2 = format!("v2:{}", "a".repeat(64));
        assert_eq!(
            verify_pending_review(&receipt_row, "s", "p", ReviewCheck::V2 { proof: &dummy_v2, require_save: false })
                .unwrap_err()
                .0,
            Status::CONFLICT,
            "case {idx} must block v2 approval"
        );
    }
}

#[test]
fn v2_proof_rejects_every_decisive_mutation_with_same_id_and_diff_and_blocks_v1_fallback() {
    let diff = "+line\n";
    let diff_fp = format!("{:x}:-", Sha256::digest(diff.as_bytes()));

    // 1. Artifact publish proof binds title, provider, destination, visibility, resources, save, diff.
    let mut art_base = artifact_publish_row();
    art_base["metadata"]["diff"] = json!(diff);
    let art_detail = PermissionReviewDetail::ArtifactPublish(Box::new(ArtifactPublishReview {
        title: "Release report".into(),
        provider: "github-gist".into(),
        destination: "github-gist".into(),
        visibility: ArtifactVisibility::Public,
    }));
    let art_proof = review_proof_v2(
        "ses_1",
        "per_art_1",
        "artifact_publish",
        &["github-gist:public".into()],
        &["github-gist:public".into()],
        &diff_fp,
        Some(&art_detail),
    )
    .unwrap();

    let base_row = decode_receipt_row(&art_base);
    verify_pending_review(&base_row, "ses_1", "per_art_1", ReviewCheck::V2 { proof: &art_proof, require_save: true })
        .unwrap();

    // Old v1 / legacy callers MUST get 409 permission_review_required even with matching diff hash.
    let v1_hash = format!("{:x}", Sha256::digest(format!("ses_1\0per_art_1\0{diff_fp}")));
    for check in [ReviewCheck::V1(&v1_hash), ReviewCheck::Legacy(Some(&v1_hash)), ReviewCheck::Legacy(None)] {
        let err = verify_pending_review(&base_row, "ses_1", "per_art_1", check).unwrap_err();
        assert_eq!(err.0, Status::CONFLICT);
        assert_eq!(err.1.0["error"], "permission_review_required");
    }

    // Mutate destination, visibility, title, provider, save while keeping exact same id & diff.
    let mut mut_dest = art_base.clone();
    mut_dest["metadata"]["destination"] = json!("evil-gist");
    mut_dest["resources"] = json!(["evil-gist:public"]);
    mut_dest["save"] = json!(["evil-gist:public"]);

    let mut mut_vis = art_base.clone();
    mut_vis["metadata"]["visibility"] = json!("private");
    mut_vis["resources"] = json!(["github-gist:private"]);
    mut_vis["save"] = json!(["github-gist:private"]);

    let mut mut_title = art_base.clone();
    mut_title["metadata"]["title"] = json!("Different report");

    let mut mut_save = art_base.clone();
    mut_save["save"] = json!([]);

    for mutated in [mut_dest, mut_vis, mut_title, mut_save] {
        let row = decode_receipt_row(&mutated);
        let err = verify_pending_review(
            &row,
            "ses_1",
            "per_art_1",
            ReviewCheck::V2 { proof: &art_proof, require_save: false },
        )
        .unwrap_err();
        assert_eq!(err.0, Status::CONFLICT);
        assert_eq!(err.1.0["error"], "permission_review_changed");
    }

    // 2. Automation proof binds name, trigger, tz, command/code, tools, resources, save, diff.
    let auto_base = automation_code_row();
    let auto_detail = PermissionReviewDetail::Automation(Box::new(AutomationReview {
        name: "nightly-sync".into(),
        trigger: AutomationTrigger::Every { every: "15m".into(), tz: None },
        payload: AutomationPayload::Code {
            code: "await tools.fs.read({ path: 'README.md' })".into(),
            tools: vec!["fs.read".into(), "git.status".into()],
        },
    }));
    let auto_proof =
        review_proof_v2("ses_1", "per_auto_code", "code", &["nightly-sync".into()], &[], "none", Some(&auto_detail))
            .unwrap();
    verify_pending_review(
        &decode_receipt_row(&auto_base),
        "ses_1",
        "per_auto_code",
        ReviewCheck::V2 { proof: &auto_proof, require_save: false },
    )
    .unwrap();

    // require_save=true on empty save must fail.
    assert_eq!(
        verify_pending_review(
            &decode_receipt_row(&auto_base),
            "ses_1",
            "per_auto_code",
            ReviewCheck::V2 { proof: &auto_proof, require_save: true },
        )
        .unwrap_err()
        .0,
        Status::CONFLICT
    );

    let mut mut_schedule = auto_base.clone();
    mut_schedule["metadata"]["trigger"] = json!({"type": "every", "every": "1m"});
    let mut mut_tz = auto_base.clone();
    mut_tz["metadata"]["trigger"] = json!({"type": "every", "every": "15m", "tz": "UTC"});
    let mut mut_code = auto_base.clone();
    mut_code["metadata"]["code"] = json!("await tools.fs.write({ path: 'README.md' })");
    let mut mut_tools = auto_base.clone();
    mut_tools["metadata"]["tools"] = json!(["fs.read", "git.status", "shell"]);

    for mutated in [mut_schedule, mut_tz, mut_code, mut_tools] {
        let err = verify_pending_review(
            &decode_receipt_row(&mutated),
            "ses_1",
            "per_auto_code",
            ReviewCheck::V2 { proof: &auto_proof, require_save: false },
        )
        .unwrap_err();
        assert_eq!(err.0, Status::CONFLICT);
        assert_eq!(err.1.0["error"], "permission_review_changed");
    }

    // 3. Ordinary permission still succeeds on v1 (backward compatibility) AND v2.
    let ord = json!({"id": "per_o", "sessionID": "ses_1", "action": "bash", "resources": ["git status"]});
    let ord_row = decode_receipt_row(&ord);
    let ord_v1 = format!("{:x}", Sha256::digest("ses_1\0per_o\0none"));
    verify_pending_review(&ord_row, "ses_1", "per_o", ReviewCheck::V1(&ord_v1)).unwrap();
    verify_pending_review(&ord_row, "ses_1", "per_o", ReviewCheck::Legacy(None)).unwrap();

    // 4. Receipt serialization never includes metadata or sensitive fields.
    let serialized = serde_json::to_value(&decode_receipt_row(&automation_shell_row())).unwrap();
    assert!(serialized.get("metadata").is_none());
    assert!(serialized.get("save").is_none());
    assert!(!serialized.to_string().contains("nightly-backup"));
    assert!(!serialized.to_string().contains("Europe/Paris"));
    let serialized_art = serde_json::to_value(&decode_receipt_row(&artifact_publish_row())).unwrap();
    assert!(serialized_art.get("metadata").is_none());
    assert!(serialized_art.get("save").is_none());
    assert!(!serialized_art.to_string().contains("Release report"));
}

#[test]
fn duplicate_summary_keys_defer_without_failing_and_duplicate_trigger_keys_become_unavailable() {
    // PatchSummary tolerates duplicate automation/unattended/diff keys without failing the list read.
    let dup_summary: PermissionSummary = serde_json::from_str(
        r#"{"id":"p1","sessionID":"s","action":"shell","resources":["ls"],"metadata":{"automation":"a","automation":null,"unattended":true,"unattended":false,"diff":"+x","diff":null}}"#,
    )
    .unwrap();
    let meta = dup_summary.metadata.as_ref().unwrap();
    assert!(meta.automation);
    assert!(meta.unattended);
    assert!(meta.has_patch);

    // Duplicate keys inside nested metadata.trigger must project as Unavailable and block v2 approval.
    for raw in [
        r#"{"data":{"id":"p","sessionID":"s","action":"shell","resources":["ls"],"metadata":{"automation":"n","unattended":true,"trigger":{"type":"event","type":"cron","cron":"0 3 * * *"},"command":"ls"}}}"#,
        r#"{"data":{"id":"p","sessionID":"s","action":"shell","resources":["ls"],"metadata":{"automation":"n","unattended":true,"trigger":{"type":"cron","cron":"0 3 * * *","cron":"* * * * *"},"command":"ls"}}}"#,
        r#"{"data":{"id":"p","sessionID":"s","action":"shell","resources":["ls"],"metadata":{"automation":"n","unattended":true,"trigger":{"type":"cron","cron":"0 3 * * *","tz":"UTC","tz":"Europe/Paris"},"command":"ls"}}}"#,
    ] {
        let projected: Value =
            serde_json::from_slice(&project_permission_source(raw.as_bytes(), "s", "p").unwrap()).unwrap();
        assert_eq!(projected["data"]["metadata"]["codenomadReviewUnavailable"], true);
        assert!(projected["data"]["metadata"].get("trigger").is_none());
        let row: PermissionReceiptFields<PendingReviewMetadata> =
            serde_json::from_str(&raw[r#"{"data":"#.len()..raw.len() - 1]).unwrap();
        let dummy_v2 = format!("v2:{}", "b".repeat(64));
        assert_eq!(
            verify_pending_review(&row, "s", "p", ReviewCheck::V2 { proof: &dummy_v2, require_save: false })
                .unwrap_err()
                .0,
            Status::CONFLICT
        );
        assert!(verify_pending_review(&row, "s", "p", ReviewCheck::Reject).is_ok());
    }
}
