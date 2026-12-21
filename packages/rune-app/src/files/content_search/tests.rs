use super::*;
use crate::files::{document::store::Store, test_http as http};
use codenomad_client::transport::WorkspaceEvent;
use serde_json::json;
use std::time::{Duration, Instant};

async fn settle_search(ui: &mut crate::files::Ui) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.content_search.busy() {
        ui.poll(20.0);
        if !ui.content_search.busy() {
            break;
        }
        assert!(Instant::now() < deadline, "content search settle deadline");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[test]
fn query_validation_preserves_spaces_rejects_multiline_and_over_512_utf8_bytes() {
    assert_eq!(validate_query("   "), None);
    assert_eq!(validate_query("CAFÉ 🚀"), None);
    assert_eq!(
        validate_query(&"a".repeat(MAX_CONTENT_SEARCH_QUERY_BYTES)),
        None
    );
    assert_eq!(
        validate_query(&"a".repeat(MAX_CONTENT_SEARCH_QUERY_BYTES + 1)),
        Some(ContentSearchError::QueryTooLong)
    );
    // 256 copies of 'é' = 512 UTF-8 bytes (valid); 257 copies = 514 bytes (rejected).
    assert_eq!(validate_query(&"é".repeat(256)), None);
    assert_eq!(
        validate_query(&"é".repeat(257)),
        Some(ContentSearchError::QueryTooLong)
    );
    assert_eq!(
        validate_query("first\nsecond"),
        Some(ContentSearchError::MultilineQuery)
    );
    assert_eq!(
        validate_query("first\rsecond"),
        Some(ContentSearchError::MultilineQuery)
    );
    assert_eq!(
        validate_query("first\0second"),
        Some(ContentSearchError::MultilineQuery)
    );
}

#[test]
fn explicit_submit_sends_unicode_query_case_flag_limit_100_and_counts_lines_only() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "content-search-basic");

        // Editing query alone never starts a request.
        ui.content_search.query = TextEdit::new("  café  ");
        ui.content_search.toggle_case_sensitive();
        assert!(!ui.content_search.busy());
        http.quiet().await;

        assert!(ui.submit_content_search());
        assert!(ui.content_search.busy());

        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("GET /api/workspaces/owned/files/content-search?"),
            "{}",
            request.header
        );
        assert!(
            request.header.contains("directory=%2Fprivate"),
            "{}",
            request.header
        );
        assert!(
            request.header.contains("case_sensitive=true"),
            "{}",
            request.header
        );
        assert!(request.header.contains("limit=100"), "{}", request.header);
        assert!(
            request.header.contains("q=++caf%C3%A9++")
                || request.header.contains("q=%20%20caf%C3%A9%20%20"),
            "significant spaces and UTF-8 must be preserved: {}",
            request.header
        );

        // One line with 3 submatches counts as 1 line, not 3 occurrences.
        // Excerpt may be shorter than the source line even when truncated is false.
        request
            .reply(
                200,
                json!({
                    "items": [{
                        "path": "src/lib.rs",
                        "line": 14,
                        "text": "  café    café    café  ",
                        "submatches": [
                            {"start": 0, "end": 9},
                            {"start": 8, "end": 17}
                        ]
                    }],
                    "truncated": false
                }),
            )
            .await;
        // Overlapping submatches above are rejected by codenomad-client as UnexpectedResponse.
        settle_search(&mut ui).await;
        assert_eq!(
            ui.content_search.error(),
            Some(ContentSearchError::UnexpectedResponse)
        );
        assert!(ui.content_search.result().is_none());

        // Now send a valid single line with 3 disjoint submatches.
        assert!(ui.submit_content_search());
        let request = http.accept().await;
        request
            .reply(
                200,
                json!({
                    "items": [{
                        "path": "src/lib.rs",
                        "line": 14,
                        "text": "  café  |  café  |  café  ",
                        "submatches": [
                            {"start": 0, "end": 9},
                            {"start": 10, "end": 19},
                            {"start": 20, "end": 29}
                        ]
                    }],
                    "truncated": false
                }),
            )
            .await;
        settle_search(&mut ui).await;
        let result = ui.content_search.result().expect("settled result");
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].submatches.len(), 3);
        assert!(!result.truncated);
    });
}

#[test]
fn cancel_aborts_inflight_request_and_ignores_late_responses() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "content-search-cancel");
        ui.content_search.query = TextEdit::new("needle");
        assert!(ui.submit_content_search());
        assert!(ui.content_search.busy());

        let first = http.accept().await;
        ui.cancel_content_search();
        assert!(!ui.content_search.busy());
        assert_eq!(ui.content_search.query.text, "needle");
        first.disconnected().await;

        // Superseding an in-flight search discards a late response for the first request.
        assert!(ui.submit_content_search());
        let old = http.accept().await;
        ui.content_search.query = TextEdit::new("second");
        assert!(ui.submit_content_search());
        let current = http.accept().await;
        let _ = old
            .try_reply(
                200,
                json!({
                    "items": [{
                        "path": "old.rs",
                        "line": 1,
                        "text": "needle",
                        "submatches": [{"start": 0, "end": 6}]
                    }],
                    "truncated": false
                }),
            )
            .await;
        current
            .reply(
                200,
                json!({
                    "items": [{
                        "path": "new.rs",
                        "line": 2,
                        "text": "second",
                        "submatches": [{"start": 0, "end": 6}]
                    }],
                    "truncated": true
                }),
            )
            .await;
        settle_search(&mut ui).await;
        let settled = ui.content_search.settled().expect("current search");
        assert_eq!(settled.query, "second");
        assert_eq!(settled.result.items.len(), 1);
        assert_eq!(settled.result.items[0].path, "new.rs");
        assert!(settled.result.truncated);
    });
}

#[test]
fn directory_and_backend_changes_isolate_results_and_fence_late_responses() {
    crate::platform::block_on(async {
        let http_a = http::Http::new().await;
        let http_b = http::Http::new().await;
        let mut ui = http_a.ui(Store::default(), "content-search-isolation");
        ui.content_search.query = TextEdit::new("token");

        // Switch worktree while request is in flight: cancels old request and clears results.
        assert!(ui.submit_content_search());
        let old_dir_req = http_a.accept().await;
        ui.browse("/other-worktree".into());
        assert!(!ui.content_search.busy());
        assert!(ui.content_search.result().is_none());
        assert_eq!(ui.content_search.query.text, "token");
        old_dir_req.disconnected().await;

        // Settle a result in /other-worktree, then switch backend: results must clear.
        assert!(ui.submit_content_search());
        let req = http_a.accept().await;
        assert!(
            req.header.contains("directory=%2Fother-worktree"),
            "{}",
            req.header
        );
        req.reply(
            200,
            json!({
                "items": [{
                    "path": "worktree.rs",
                    "line": 9,
                    "text": "token here",
                    "submatches": [{"start": 0, "end": 5}]
                }],
                "truncated": false
            }),
        )
        .await;
        settle_search(&mut ui).await;
        assert!(ui.content_search.result().is_some());

        ui.switch_session(&http_b.backend);
        assert!(ui.content_search.result().is_none());
        assert!(!ui.content_search.shows_results_pane());

        // Stopping the workspace clears search state cleanly.
        ui.event(WorkspaceEvent::Stopped {
            workspace_id: http_b.backend.workspace.clone(),
            deleted: false,
            temporary_retained: false,
        });
        assert!(!ui.content_search.can_submit(true, ui.stopped));
    });
}

#[test]
fn absent_capability_reports_typed_unavailable_without_fallback() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "content-search-unavailable");
        ui.content_search.query = TextEdit::new("needle");

        for (status, body, expected) in [
            (
                404,
                json!({"error": "Not Found"}),
                ContentSearchError::Unavailable,
            ),
            (
                501,
                json!({"error": "Not Implemented"}),
                ContentSearchError::Unavailable,
            ),
            (
                503,
                json!({"error": "Content search is busy"}),
                ContentSearchError::Unavailable,
            ),
            (
                404,
                json!({"error": "Workspace not found"}),
                ContentSearchError::WorkspaceUnavailable,
            ),
            (
                403,
                json!({"error": "Forbidden"}),
                ContentSearchError::AccessDenied,
            ),
            (
                401,
                json!({"error": "Unauthorized"}),
                ContentSearchError::Unauthorized,
            ),
            (500, json!({"error": "boom"}), ContentSearchError::Failed),
        ] {
            assert!(ui.submit_content_search());
            let request = http.accept().await;
            request.reply(status, body).await;
            settle_search(&mut ui).await;
            assert_eq!(ui.content_search.error(), Some(expected));
            assert!(ui.content_search.result().is_none());
            // Crucially: zero fallback HTTP calls (no files/search, no preview, no listing).
            http.quiet().await;
        }
    });
}

#[test]
fn all_typed_content_search_errors_localize_across_all_ten_locales_without_raw_leaks() {
    let variants = [
        ContentSearchError::QueryTooLong,
        ContentSearchError::MultilineQuery,
        ContentSearchError::Unavailable,
        ContentSearchError::WorkspaceUnavailable,
        ContentSearchError::AccessDenied,
        ContentSearchError::Unauthorized,
        ContentSearchError::InvalidQuery,
        ContentSearchError::Transport,
        ContentSearchError::UnexpectedResponse,
        ContentSearchError::Failed,
    ];
    let en_messages: Vec<(&str, String)> = crate::strings::with_locale("en", || {
        variants
            .iter()
            .map(|variant| {
                (
                    variant.message_key(),
                    crate::strings::t(variant.message_key()).to_owned(),
                )
            })
            .collect()
    });
    for locale in [
        "en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans",
    ] {
        crate::strings::with_locale(locale, || {
            for (key, en_value) in &en_messages {
                let localized = crate::strings::t(key);
                assert!(!localized.is_empty(), "empty string for {key} in {locale}");
                assert!(
                    !localized.to_ascii_lowercase().contains("http"),
                    "raw transport leak for {key} in {locale}: {localized}"
                );
                if locale != "en" {
                    assert_ne!(
                        localized, en_value,
                        "untranslated key {key} in locale {locale}"
                    );
                }
            }
        });
    }
}
