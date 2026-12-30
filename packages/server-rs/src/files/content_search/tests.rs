use super::{
    DEFAULT_LIMIT, MAX_LIMIT, MAX_QUERY_BYTES, SEARCH_SLOTS,
    matcher::{LineIter, MAX_EXCERPT_BYTES, Matcher, ScanScratch, Submatch},
    parse_query,
    scan::{Limits, search_root},
};
use crate::{App, Shared, Workspace, auth, files, opencode, settings};
use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

struct CleanupDir(PathBuf);
impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_dir_link(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&out.stderr));
    }
}

fn make_app(data_dir: &Path, root_dir: &Path) -> Shared {
    let auth = auth::Auth::new(auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings =
        settings::Settings::new(settings::document::Location::resolve(data_dir.join("config.yaml").to_str().unwrap()));
    Arc::new(App::new(
        auth,
        0,
        data_dir.to_path_buf(),
        root_dir.to_path_buf(),
        false,
        settings,
        Value::Null,
        opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ))
}

fn add_workspace(app: &App, path: &Path) -> Uuid {
    let id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: path.to_path_buf(),
        name: Some("project".into()),
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": path }),
        temporary: None,
    });
    id
}

async fn spawn_router(app: Shared) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, files::routes().with_state(app)).await;
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn query_parser_preserves_spaces_and_enforces_single_line_and_bounds() {
    let parsed = parse_query(Some("q=%20%20")).unwrap();
    assert_eq!(parsed.q, "  ");
    assert!(!parsed.case_sensitive);
    assert_eq!(parsed.limit, DEFAULT_LIMIT);

    let parsed = parse_query(Some("q=foo+bar&case_sensitive=true&limit=200")).unwrap();
    assert_eq!(parsed.q, "foo bar");
    assert!(parsed.case_sensitive);
    assert_eq!(parsed.limit, MAX_LIMIT);

    for bad in [
        None,
        Some(""),
        Some("q="),
        Some("q=a%0Ab"),
        Some("q=a%0Db"),
        Some("q=a%00b"),
        Some("q=%ZZ"),
        Some("q=ok&q=dup"),
        Some("q=ok&limit=0"),
        Some("q=ok&limit=201"),
        Some("q=ok&limit=-1"),
        Some("q=ok&limit=abc"),
        Some("q=ok&case_sensitive=1"),
    ] {
        assert!(parse_query(bad).is_err(), "expected error for {bad:?}");
    }

    let too_long = format!("q={}", "a".repeat(MAX_QUERY_BYTES + 1));
    assert!(parse_query(Some(&too_long)).is_err());
}

#[test]
fn line_iter_strips_bom_and_treats_crlf_lf_and_cr_as_single_breaks() {
    let lines: Vec<&str> = LineIter::new("\u{FEFF}first\r\nsecond\rthird\nfourth").collect();
    assert_eq!(lines, vec!["first", "second", "third", "fourth"]);
    let empty_bom: Vec<&str> = LineIter::new("\u{FEFF}").collect();
    assert!(empty_bom.is_empty());
}

#[test]
fn unicode_case_insensitive_matcher_keeps_valid_original_utf8_boundaries() {
    let mut scratch = ScanScratch::default();

    let matcher = Matcher::new("café", false);
    let (text, submatches) = matcher.match_line("Un CAFÉ et un café", &mut scratch).unwrap();
    assert_eq!(text, "Un CAFÉ et un café");
    assert_eq!(submatches.len(), 2);
    assert_eq!(&text[submatches[0].start..submatches[0].end], "CAFÉ");
    assert_eq!(&text[submatches[1].start..submatches[1].end], "café");

    // `'İ'` (2 bytes) expands to `"i\u{0307}"` (3 bytes) when lowercased.
    let dotted = Matcher::new("İ", false);
    let (text, submatches) = dotted.match_line("xİy", &mut scratch).unwrap();
    assert_eq!(submatches, vec![Submatch { start: 1, end: 3 }]);
    assert_eq!(&text[submatches[0].start..submatches[0].end], "İ");

    // Partial match inside `'İ'` must not emit invalid byte boundaries; match the ASCII `'i'` instead.
    let ascii_i = Matcher::new("i", false);
    let (text, submatches) = ascii_i.match_line("İi", &mut scratch).unwrap();
    assert_eq!(submatches, vec![Submatch { start: 2, end: 3 }]);
    assert_eq!(&text[submatches[0].start..submatches[0].end], "i");
}

#[test]
fn long_line_excerpt_stays_utf8_bounded_and_includes_full_match() {
    let mut scratch = ScanScratch::default();
    let prefix = "é".repeat(220); // 440 bytes
    let suffix = "日".repeat(160); // 480 bytes
    let line = format!("{prefix}NEEDLE{suffix}");
    let matcher = Matcher::new("needle", false);
    let (excerpt, submatches) = matcher.match_line(&line, &mut scratch).unwrap();
    assert!(excerpt.len() <= MAX_EXCERPT_BYTES);
    assert_eq!(submatches.len(), 1);
    assert_eq!(&excerpt[submatches[0].start..submatches[0].end], "NEEDLE");

    // A literal longer than MAX_EXCERPT_BYTES still produces an excerpt containing the full match.
    let long_needle = "x".repeat(MAX_EXCERPT_BYTES + 40);
    let long_line = format!("head-{long_needle}-tail");
    let long_matcher = Matcher::new(&long_needle, true);
    let (excerpt, submatches) = long_matcher.match_line(&long_line, &mut scratch).unwrap();
    assert_eq!(submatches.len(), 1);
    assert_eq!(&excerpt[submatches[0].start..submatches[0].end], long_needle);
}

#[test]
fn scanner_confines_symlinks_skips_vcs_binaries_and_oversized_and_detects_truncation() {
    let top = crate::shared::test_dir("content-search-scan");
    let _cleanup = CleanupDir(top.clone());
    let root = top.join("project");
    let outside = top.join("outside");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    std::fs::write(outside.join("secret.txt"), "needle outside\n").unwrap();
    std::fs::write(root.join(".git").join("config"), "needle git\n").unwrap();
    std::fs::write(root.join("src").join("a.txt"), "\u{FEFF}alpha needle\r\nbeta NEEDLE\r").unwrap();
    std::fs::write(root.join("src").join("bin.dat"), b"needle\0binary").unwrap();
    std::fs::write(root.join("src").join("invalid.bin"), [0xff, 0xfe, b'n', b'e', b'e', b'd', b'l', b'e']).unwrap();
    std::fs::write(root.join("src").join("big.txt"), format!("needle {}\n", "z".repeat(128))).unwrap();

    make_dir_link(&root.join("escape"), &outside);
    make_dir_link(&root.join("gitalias"), &root.join(".git"));
    make_dir_link(&root.join("loopback"), &root);
    make_dir_link(&root.join("src_alias"), &root.join("src"));

    let cancel = AtomicBool::new(false);
    let limits = Limits { max_file_bytes: 64, ..Limits::DEFAULT };
    let res = search_root(&root, "needle", false, 10, false, &cancel, limits);
    assert!(!res.truncated);
    assert_eq!(res.items.len(), 2, "{:?}", res.items);
    assert_eq!(res.items[0].path, "src/a.txt");
    assert_eq!(res.items[0].line, 1);
    assert_eq!(res.items[0].text, "alpha needle");
    assert_eq!(res.items[1].path, "src/a.txt");
    assert_eq!(res.items[1].line, 2);
    assert_eq!(res.items[1].text, "beta NEEDLE");

    // Exact match count == limit must stay `truncated == false`, while limit == 1 sets `truncated == true`.
    let exact = search_root(&root, "needle", false, 2, false, &cancel, limits);
    assert!(!exact.truncated);
    assert_eq!(exact.items.len(), 2);

    let capped = search_root(&root, "needle", false, 1, false, &cancel, limits);
    assert!(capped.truncated);
    assert_eq!(capped.items.len(), 1);

    // Pre-cancelled scan returns empty without hanging.
    cancel.store(true, Ordering::Relaxed);
    let cancelled = search_root(&root, "needle", false, 10, false, &cancel, limits);
    assert!(cancelled.items.is_empty());
}

#[test]
fn scanner_honors_file_count_byte_dir_and_response_budgets() {
    let top = crate::shared::test_dir("content-search-budgets");
    let _cleanup = CleanupDir(top.clone());
    let root = top.join("project");
    std::fs::create_dir_all(root.join("d1")).unwrap();
    std::fs::create_dir_all(root.join("d2")).unwrap();
    std::fs::write(root.join("a.txt"), "needle one\n").unwrap();
    std::fs::write(root.join("b.txt"), "needle two\n").unwrap();
    std::fs::write(root.join("d1").join("c.txt"), "needle three\n").unwrap();

    let cancel = AtomicBool::new(false);
    let file_cap =
        search_root(&root, "needle", false, 10, false, &cancel, Limits { max_scanned_files: 1, ..Limits::DEFAULT });
    assert!(file_cap.truncated);
    assert_eq!(file_cap.items.len(), 1);

    let byte_cap =
        search_root(&root, "needle", false, 10, false, &cancel, Limits { max_scanned_bytes: 12, ..Limits::DEFAULT });
    assert!(byte_cap.truncated);
    assert_eq!(byte_cap.items.len(), 1);

    let dir_cap =
        search_root(&root, "needle", false, 10, false, &cancel, Limits { max_visited_dirs: 1, ..Limits::DEFAULT });
    assert!(dir_cap.truncated);

    let resp_cap =
        search_root(&root, "needle", false, 10, false, &cancel, Limits { max_response_bytes: 120, ..Limits::DEFAULT });
    assert!(resp_cap.truncated);
    assert!(resp_cap.items.len() < 3);
}

#[tokio::test]
async fn http_route_respects_gitignore_workspace_ownership_and_busy_limit() {
    let top = crate::shared::test_dir("content-search-http");
    let _cleanup = CleanupDir(top.clone());
    let data_dir = top.join("data");
    let ws_dir = top.join("project");
    let foreign_dir = top.join("foreign");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(ws_dir.join(".git")).unwrap();
    std::fs::create_dir_all(ws_dir.join("ignored_dir")).unwrap();
    std::fs::create_dir_all(&foreign_dir).unwrap();
    std::fs::write(ws_dir.join(".gitignore"), "ignored_dir/\n").unwrap();
    std::fs::write(ws_dir.join("ignored_dir").join("hidden.txt"), "target token\n").unwrap();
    std::fs::write(ws_dir.join("visible.txt"), "target token\n").unwrap();

    let app = make_app(&data_dir, &top);
    let id = add_workspace(&app, &ws_dir);
    let config_path = app.settings.location.config.clone();
    std::fs::write(&config_path, "ui:\n  settings:\n    respectGitignore: true\n").unwrap();

    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
    let url = format!("{base}/api/workspaces/{id}/files/content-search");

    let ok = client.get(&url).query(&[("q", "target token"), ("limit", "10")]).send().await.unwrap();
    assert_eq!(ok.status(), Status::OK);
    let body: Value = ok.json().await.unwrap();
    assert_eq!(body["truncated"], false);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["path"], "visible.txt");
    assert_eq!(body["items"][0]["line"], 1);
    assert_eq!(body["items"][0]["submatches"], json!([{ "start": 0, "end": 12 }]));

    // Foreign directory is refused with 400 ownership error.
    let foreign =
        client.get(&url).query(&[("directory", foreign_dir.to_str().unwrap()), ("q", "target")]).send().await.unwrap();
    assert_eq!(foreign.status(), Status::BAD_REQUEST);
    let foreign_body: Value = foreign.json().await.unwrap();
    assert_eq!(foreign_body["error"], "Directory is not owned by this workspace");

    // Missing workspace returns 404 Workspace not found.
    let missing = client
        .get(format!("{base}/api/workspaces/{}/files/content-search", Uuid::new_v4()))
        .query(&[("q", "target")])
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), Status::NOT_FOUND);

    // Exhausting concurrency permits returns 503 with Retry-After.
    let mut held = Vec::new();
    while let Ok(p) = Arc::clone(&SEARCH_SLOTS).try_acquire_owned() {
        held.push(p);
    }
    let busy = client.get(&url).query(&[("q", "target")]).send().await.unwrap();
    assert_eq!(busy.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(busy.headers().get("retry-after").and_then(|v| v.to_str().ok()), Some("1"));
    drop(held);

    server.abort();
}

#[test]
fn matcher_prefilter_anchor_fallback_and_unicode_parity() {
    let mut scratch = ScanScratch::default();

    let exact = Matcher::new("Needle", true);
    assert!(exact.may_match_text("prefix Needle suffix", true));
    assert!(!exact.may_match_text("prefix needle suffix", true));
    assert!(exact.may_match_text("é Needle", false));
    assert!(!exact.may_match_text("é needle", false));

    let sym = Matcher::new("foo_bar", false);
    assert!(sym.may_match_text("xx FOO_BAR yy", true));
    assert!(!sym.may_match_text("xx foo bar yy", true));
    let (line, subs) = sym.match_line_ascii("a FOO_BAR b foo_bar c", true, &mut scratch).unwrap();
    assert_eq!(line, "a FOO_BAR b foo_bar c");
    assert_eq!(subs, vec![Submatch { start: 2, end: 9 }, Submatch { start: 12, end: 19 }]);

    // Exceed both line-level (> 32) and file-level (> 64) anchor false positives before matching.
    let needle = Matcher::new("needle", false);
    let false_hits = "needlx ".repeat(40);
    let long_line = format!("needle {false_hits}NEEDLE mid nEeDlE");
    assert!(needle.may_match_text(&"needlx ".repeat(70), true));
    let (excerpt, subs) = needle.match_line_ascii(&long_line, true, &mut scratch).unwrap();
    assert_eq!(subs.len(), 3);
    assert_eq!(&excerpt[subs[0].start..subs[0].end], "needle");
    assert_eq!(&excerpt[subs[1].start..subs[1].end], "NEEDLE");
    assert_eq!(&excerpt[subs[2].start..subs[2].end], "nEeDlE");

    // Non-ASCII text keeps conservative prefilter so Kelvin sign folds to 'k'.
    let k_matcher = Matcher::new("k", false);
    let kelvin = "x\u{212A}y";
    let lines = LineIter::new(kelvin);
    assert!(!lines.text().is_ascii());
    assert!(k_matcher.may_match_text(lines.text(), false));
    let (text, subs) = k_matcher.match_line_ascii(kelvin, false, &mut scratch).unwrap();
    assert_eq!(subs, vec![Submatch { start: 1, end: 4 }]);
    assert_eq!(&text[subs[0].start..subs[0].end], "\u{212A}");

    // Only a single leading BOM is stripped; a second BOM stays on line 1.
    let mut double_bom = LineIter::new("\u{FEFF}\u{FEFF}needle");
    assert!(needle.may_match_text(double_bom.text(), double_bom.text().is_ascii()));
    assert_eq!(double_bom.next(), Some("\u{FEFF}needle"));
    assert_eq!(double_bom.next(), None);
}

#[test]
fn scanner_respects_ignore_hints_and_exact_response_byte_budget() {
    let top = crate::shared::test_dir("content-search-hints-budget");
    let _cleanup = CleanupDir(top.clone());
    let root = top.join("project");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("plain")).unwrap();
    std::fs::create_dir_all(root.join("sub").join(".git").join("info")).unwrap();
    std::fs::write(root.join(".gitignore"), "drop.txt\n").unwrap();
    std::fs::write(root.join(".ignore"), "!drop.txt\nignoreme.txt\n").unwrap();
    std::fs::write(root.join("drop.txt"), "needle one\n").unwrap();
    std::fs::write(root.join("ignoreme.txt"), "needle ignored\n").unwrap();
    std::fs::write(root.join("plain").join("keep.txt"), "needle two\n").unwrap();
    std::fs::write(root.join("sub").join(".git").join("info").join("exclude"), "nested-excluded.txt\n").unwrap();
    std::fs::write(root.join("sub").join("nested-excluded.txt"), "needle hidden\n").unwrap();
    std::fs::write(root.join("sub").join("shown.txt"), "needle three\n").unwrap();

    let cancel = AtomicBool::new(false);
    let full = search_root(&root, "needle", false, 10, true, &cancel, Limits::DEFAULT);
    assert!(!full.truncated);
    let paths: Vec<&str> = full.items.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths, vec!["drop.txt", "plain/keep.txt", "sub/shown.txt"]);

    // Exact serialized budget (32-byte envelope + first item + 1 separator byte) keeps 1 item and truncates at item 2,
    // while 1 byte less truncates before item 1.
    let first_encoded = serde_json::to_vec(&full.items[0]).unwrap().len() + 1;
    let exact_cap = search_root(
        &root,
        "needle",
        false,
        10,
        true,
        &cancel,
        Limits { max_response_bytes: 32 + first_encoded, ..Limits::DEFAULT },
    );
    assert!(exact_cap.truncated);
    assert_eq!(exact_cap.items.len(), 1);
    assert_eq!(exact_cap.items[0].path, "drop.txt");

    let one_short = search_root(
        &root,
        "needle",
        false,
        10,
        true,
        &cancel,
        Limits { max_response_bytes: 32 + first_encoded - 1, ..Limits::DEFAULT },
    );
    assert!(one_short.truncated);
    assert!(one_short.items.is_empty());
}
