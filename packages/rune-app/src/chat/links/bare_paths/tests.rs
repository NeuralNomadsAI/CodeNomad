use super::*;
use crate::files::test_http::{Http, wait};
use base64::{Engine, engine::general_purpose::STANDARD};
use rune::{Env, Runtime};
use serde_json::json;

fn query_param(header: &str, name: &str) -> Option<String> {
    let first = header.lines().next()?;
    let target = first.split_whitespace().nth(1)?;
    let (_, query) = target.split_once('?')?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == name {
            return Some(
                percent_encoding::percent_decode_str(&v.replace('+', " "))
                    .decode_utf8_lossy()
                    .into_owned(),
            );
        }
    }
    None
}

fn entry_json(parent: &str, name: &str, kind: &str) -> serde_json::Value {
    let path = if parent == "." {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    };
    json!({ "name": name, "path": path, "type": kind })
}

fn assistant_row(id: &str, text: &str, completed: bool) -> crate::history::Row {
    let mut payload = json!({
        "id": id,
        "type": "assistant",
        "text": "",
        "content": [{"type": "text", "text": text}],
    });
    if completed {
        payload["time"] = json!({ "completed": 1 });
    }
    crate::history::decode_message(&payload).unwrap().into()
}

#[test]
fn audit_chat_memoized_prose_rechecks_bare_paths_after_listing_expiry() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "ttl").with_shell(false));
        crate::git::connected_placed(&mut s, &bound, "root");
        let mut rt = Runtime::new(
            s,
            |s, _| crate::chat::document::prose(s, "m", "body".into(), "See src/app.ts", false),
            (640.0, 360.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let mut tx = rune::Tx::default();
        poll(&mut rt.state, 0.0, &mut tx);
        http.accept().await.reply(200, json!([])).await;
        let listing = |s: &State| {
            let cache = s.transcript_display.bare_paths.borrow();
            cache.dirs.values().any(|d| d.flight.is_some())
        };
        wait(async {
            while listing(&rt.state) {
                poll(&mut rt.state, 0.1, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;

        // The file is created while the same prose remains mounted.
        let now = TTL_SECS + 1.0;
        rt.update(|s, tx| {
            assert!(!poll(s, now, tx));
            assert!(!listing(s), "expiry alone must not start a listing");
            s.revision += 1;
            tx.instant();
        });
        rt.frame(0.02);
        poll(&mut rt.state, now, &mut tx);
        assert!(
            listing(&rt.state),
            "expired negative listing was never revalidated on redraw"
        );
        http.accept()
            .await
            .reply(200, json!([entry_json("src", "app.ts", "file")]))
            .await;
        wait(async {
            while !poll(&mut rt.state, now, &mut tx) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        rt.update(|_, tx| tx.instant());
        rt.frame(0.02);
        assert!(
            rt.elements()
                .iter()
                .any(|n| n.role == "link" && n.key.as_deref() == Some("src/app.ts"))
        );
    });
}

#[test]
fn bare_paths_in_prose_and_inline_code_link_only_existing_files_and_jump_to_target_lines() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/linked/work".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "bare-paths").with_shell(false));
        crate::git::connected_placed(&mut s, &bound, "linked");

        let md = concat!(
            "Check src/app.ts:3:4 and `src/app.ts#L2-L4` and ",
            "已写入 docs/2026-11-26-算法工作台MVP-design.md#L1-L2 定稿 ",
            "and 看看src/app.ts吧 and 对比 src/app.ts和docs/x.md 一下 ",
            "and `docs/算法.md:2` and missing src/missing.ts and `docs/不存在.md` ",
            "and ../outside.md and 27/11/2026 and 989/1000 ",
            "and https://example.com/资料README.md and docs/sub.\n\n",
            "```rust\nsrc/app.ts\n```\n"
        );
        s.messages.push(assistant_row("m-bare", md, true));

        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (1100.0, 900.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);

        // Poll triggers coalesced listings for `.`, `src`, `docs`, and the integral probe
        // `src/app.ts和docs` (never `..`, numeric dates, or URLs).
        rt.update(|s, tx| {
            let _ = poll(s, 0.1, tx);
        });

        let mut requested_parents = Vec::new();
        for _ in 0..4 {
            let req = http.accept().await;
            let parent = query_param(&req.header, "path").expect("path param");
            let dir = query_param(&req.header, "directory").expect("dir param");
            assert_eq!(dir, "/linked/work");
            requested_parents.push(parent.clone());
            match parent.as_str() {
                "." => {
                    req.reply(200, json!([])).await;
                }
                "src" => {
                    req.reply(200, json!([entry_json("src", "app.ts", "file")]))
                        .await;
                }
                "docs" => {
                    req.reply(
                        200,
                        json!([
                            entry_json("docs", "2026-11-26-算法工作台MVP-design.md", "file"),
                            entry_json("docs", "x.md", "file"),
                            entry_json("docs", "算法.md", "file"),
                            entry_json("docs", "sub", "directory"),
                        ]),
                    )
                    .await;
                }
                "src/app.ts和docs" => {
                    req.reply(400, json!({"error": "Selected path is unavailable"}))
                        .await;
                }
                other => panic!("unexpected parent listing: {other:?}"),
            }
        }
        http.quiet().await;
        requested_parents.sort();
        assert_eq!(requested_parents, [".", "docs", "src", "src/app.ts和docs"]);

        // Drain completed listings (wait until all 4 flights settle) and re-render.
        wait(async {
            loop {
                rt.update(|s, tx| {
                    let _ = poll(s, 0.2, tx);
                });
                let settled = {
                    let cache = rt.state.transcript_display.bare_paths.borrow();
                    cache.dirs.len() == 4 && cache.dirs.values().all(|d| d.flight.is_none())
                };
                if settled {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        rt.frame(0.02);

        let link_keys: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|n| n.role == "link")
            .filter_map(|n| n.key)
            .collect();

        for expected in [
            "src/app.ts:3:4",
            "src/app.ts#L2-L4",
            "docs/2026-11-26-算法工作台MVP-design.md#L1-L2",
            "src/app.ts",
            "docs/x.md",
            "docs/算法.md:2",
        ] {
            assert!(
                link_keys.iter().any(|k| k == expected),
                "missing expected bare-path link {expected:?}; got {link_keys:?}"
            );
        }
        for excluded in [
            "src/missing.ts",
            "docs/不存在.md",
            "../outside.md",
            "27/11/2026",
            "989/1000",
            "docs/sub", // remote/non-local tab must not link directories
            "README.md",
        ] {
            assert!(
                !link_keys.iter().any(|k| k == excluded),
                "unexpected link {excluded:?}; got {link_keys:?}"
            );
        }

        // Click `src/app.ts:3:4` and verify the File Reader opens `src/app.ts` and positions caret at line 3, col 4.
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|n| n.role == "link" && n.key.as_deref() == Some("src/app.ts:3:4"))
            .expect("missing src/app.ts:3:4 link")
            .rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.02);

        let target = rt.state.files.as_ref().unwrap().reader.target().unwrap();
        assert_eq!(
            (&*target.directory, &*target.path),
            ("/linked/work", "src/app.ts")
        );

        // Feed file preview content and verify caret lands at line 3, column 4 (0-based line 2, col 3).
        let file_text = "line1\nline2\nabcdefgh\nline4\n";
        rt.update(|s, tx| {
            crate::files::poll(s, 0.3, tx);
        });
        let req = http.accept().await;
        assert!(req.header.contains("path=src%2Fapp.ts"), "{}", req.header);
        req.preview("src/app.ts", &STANDARD.encode(file_text), None)
            .await;
        wait(async {
            loop {
                rt.update_if(|s, tx| crate::files::poll(s, 0.4, tx));
                if rt.state.files.as_ref().unwrap().reader.preview().is_some() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        let edit = rt.state.files.as_ref().unwrap().document.edit();
        let expected_offset = "line1\nline2\nabc".len();
        assert_eq!(
            (edit.anchor, edit.focus),
            (expected_offset, expected_offset)
        );

        // Close the reader before clicking the second transcript link behind it.
        rt.state.files.as_mut().unwrap().reader.close();
        rt.frame(0.04);

        // Now click inline-code range link `src/app.ts#L2-L4` and verify line-range selection.
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|n| n.role == "link" && n.key.as_deref() == Some("src/app.ts#L2-L4"))
            .expect("missing src/app.ts#L2-L4 link")
            .rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.02);
        rt.update(|s, tx| {
            crate::files::poll(s, 0.5, tx);
        });
        let req = http.accept().await;
        req.preview("src/app.ts", &STANDARD.encode(file_text), None)
            .await;
        wait(async {
            loop {
                rt.update_if(|s, tx| crate::files::poll(s, 0.6, tx));
                if rt.state.files.as_ref().unwrap().reader.preview().is_some() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        let edit = rt.state.files.as_ref().unwrap().document.edit();
        assert_eq!(edit.anchor, "line1\n".len());
        assert_eq!(edit.focus, "line1\nline2\nabcdefgh\nline4".len());
    });
}

#[test]
fn streaming_debounce_and_negative_caching_prevent_400_listing_storms() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Streaming;
        s.files = Some(http.ui(Default::default(), "stream").with_shell(false));
        crate::git::connected_placed(&mut s, &bound, "root");

        // 1. Incomplete trailing token while streaming fires ZERO requests even after debounce.
        let _ = prepare(&s, "m1", "Looking at src/co", true);
        let mut tx = rune::Tx::default();
        assert!(!poll(&mut s, 0.0, &mut tx));
        assert!(!poll(&mut s, 1.0, &mut tx));
        http.quiet().await;

        // 2. Rapid streaming chunks (faster than 250 ms) debounce without firing speculative storms.
        let _ = prepare(&s, "m1", "Check and/or and 27/11/2026 ", true);
        assert!(!poll(&mut s, 1.00, &mut tx));
        let _ = prepare(&s, "m1", "Check and/or and 27/11/2026 plus ", true);
        assert!(!poll(&mut s, 1.10, &mut tx));
        let _ = prepare(&s, "m1", "Check and/or and 27/11/2026 plus more ", true);
        assert!(!poll(&mut s, 1.20, &mut tx));
        http.quiet().await;

        // 3. Once quiet past 250 ms (`1.20 + 0.25 = 1.45`), exactly ONE listing for `and` fires (never `27/11`).
        assert!(!poll(&mut s, 1.50, &mut tx));
        let req = http.accept().await;
        assert_eq!(query_param(&req.header, "path").as_deref(), Some("and"));
        // Server returns 400; cache fails closed without triggering a revision bump or retry storm.
        req.reply(400, json!({"error": "Selected path is unavailable"}))
            .await;
        wait(async {
            loop {
                let _ = poll(&mut s, 1.60, &mut tx);
                let settled = s
                    .transcript_display
                    .bare_paths
                    .borrow()
                    .dirs
                    .values()
                    .all(|d| d.flight.is_none() && d.fetched_at.is_some());
                if settled {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.quiet().await;

        // Repeat renders within the 30 s TTL hit negative cache and fire ZERO requests.
        let rev_before = s.revision;
        for step in 0..5 {
            let plan = prepare(&s, "m1", "Check and/or and 27/11/2026 plus more ", false);
            assert!(!plan.has_links());
            assert!(!poll(&mut s, 2.0 + step as f64, &mut tx));
        }
        assert_eq!(s.revision, rev_before);
        http.quiet().await;

        // 4. After TTL expires (30 s), revalidation runs once and links if the file now exists.
        assert!(!poll(&mut s, 32.0, &mut tx));
        let _ = prepare(&s, "m1", "Check and/or ", false);
        assert!(!poll(&mut s, 32.0, &mut tx));
        let req = http.accept().await;
        assert_eq!(query_param(&req.header, "path").as_deref(), Some("and"));
        req.reply(200, json!([entry_json("and", "or", "file")]))
            .await;
        wait(async {
            loop {
                if poll(&mut s, 32.1, &mut tx) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        let plan = prepare(&s, "m1", "Check and/or ", false);
        assert_eq!(plan.resolve("and/or", false).as_deref(), Some("and/or"));
    });
}

#[test]
fn lru_eviction_and_flight_deadline_stay_bounded_and_fail_closed() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "lru").with_shell(false));
        crate::git::connected_placed(&mut s, &bound, "root");
        let mut tx = rune::Tx::default();

        // Populate 520 cached directories directly via the cache map to verify 512 LRU eviction
        // keeps hot entries alive while evicting the oldest idle entries.
        {
            let mut cache = s.transcript_display.bare_paths.borrow_mut();
            for i in 0..MAX_CACHE_ENTRIES + 8 {
                let tick = cache.next_tick();
                let key = DirKey {
                    base: bound.base.clone(),
                    workspace: bound.workspace.clone(),
                    directory: "/repo".into(),
                    parent: format!("d{i}"),
                };
                cache.dirs.insert(
                    key,
                    CachedDir {
                        entries: HashMap::new(),
                        fetched_at: Some(1.0),
                        flight: None,
                        last_used: tick,
                    },
                );
            }
            // Touch `d0` so it becomes the hottest entry before eviction.
            let hot_tick = cache.next_tick();
            let hot_key = DirKey {
                base: bound.base.clone(),
                workspace: bound.workspace.clone(),
                directory: "/repo".into(),
                parent: "d0".into(),
            };
            cache.dirs.get_mut(&hot_key).unwrap().last_used = hot_tick;
            cache.evict_oldest_idle();
            assert_eq!(cache.cached_dir_count(), MAX_CACHE_ENTRIES);
            assert!(
                cache.dirs.contains_key(&hot_key),
                "hot entry must survive LRU eviction"
            );
        }

        // Verify a stalled listing times out at LISTING_DEADLINE_SECS and fails closed.
        let _ = prepare(&s, "m-stall", "See stalled/app.ts", false);
        assert!(!poll(&mut s, 5.0, &mut tx));
        let _held = http.accept().await;
        // Advance past the 15 s deadline without replying.
        assert!(!poll(&mut s, 5.0 + LISTING_DEADLINE_SECS + 0.1, &mut tx));
        let cache = s.transcript_display.bare_paths.borrow();
        let stalled_key = DirKey {
            base: bound.base.clone(),
            workspace: bound.workspace.clone(),
            directory: "/repo".into(),
            parent: "stalled".into(),
        };
        let entry = cache.dirs.get(&stalled_key).expect("stalled entry cached");
        assert!(entry.flight.is_none());
        assert!(entry.fetched_at.is_some());
        assert!(entry.entries.is_empty());
    });
}

#[test]
fn working_set_cap_prevents_eviction_thrashing_across_over_512_distinct_directories() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "cap").with_shell(false));
        crate::git::connected_placed(&mut s, &bound, "root");
        let mut tx = rune::Tx::default();

        // 1. A single block with >512 distinct directories is capped at MAX_PARENTS_PER_BLOCK.
        let giant_block: String = (0..600).map(|i| format!("- g{i:03}/f.ts\n")).collect();
        let _ = prepare(&s, "giant", &giant_block, false);
        assert!(!poll(&mut s, 1.0, &mut tx));
        let mut giant_reqs = 0usize;
        while giant_reqs < MAX_PARENTS_PER_BLOCK {
            let req = http.accept().await;
            let parent = query_param(&req.header, "path").expect("parent query");
            req.reply(200, json!([entry_json(&parent, "f.ts", "file")]))
                .await;
            giant_reqs += 1;
            let _ = poll(&mut s, 1.1, &mut tx);
        }
        wait(async {
            loop {
                let _ = poll(&mut s, 1.2, &mut tx);
                let idle = s
                    .transcript_display
                    .bare_paths
                    .borrow()
                    .dirs
                    .values()
                    .all(|d| d.flight.is_none() && d.fetched_at.is_some());
                if idle {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.quiet().await;
        assert_eq!(
            s.transcript_display.bare_paths.borrow().cached_dir_count(),
            MAX_PARENTS_PER_BLOCK
        );

        // Repeat render + poll on the same giant block must trigger zero extra HTTP requests.
        let rev_after_giant = s.revision;
        let plan = prepare(&s, "giant", &giant_block, false);
        assert_eq!(
            plan.resolve("g000/f.ts", false).as_deref(),
            Some("g000/f.ts")
        );
        assert_eq!(
            plan.resolve("g063/f.ts", false).as_deref(),
            Some("g063/f.ts")
        );
        assert_eq!(plan.resolve("g064/f.ts", false), None);
        assert!(!poll(&mut s, 1.3, &mut tx));
        assert_eq!(s.revision, rev_after_giant);
        http.quiet().await;

        // 2. Across 10 visible blocks (640 distinct directories > MAX_CACHE_ENTRIES = 512),
        //    total active parent lookups per render pass stay capped at MAX_PARENTS_PER_PASS (256),
        //    so the viewport never evicts and refetches its own active working set.
        s.transcript_display.bare_paths.borrow_mut().clear();
        let blocks: Vec<(String, String)> = (0..10)
            .map(|b| {
                let text: String = (0..MAX_PARENTS_PER_BLOCK)
                    .map(|i| format!("- b{b}_d{i:02}/f.ts\n"))
                    .collect();
                (format!("blk-{b}"), text)
            })
            .collect();

        for (key, text) in &blocks {
            let _ = prepare(&s, key, text, false);
        }
        assert!(!poll(&mut s, 2.0, &mut tx));

        let mut pass_reqs = 0usize;
        while pass_reqs < MAX_PARENTS_PER_PASS {
            let req = http.accept().await;
            let parent = query_param(&req.header, "path").expect("parent query");
            req.reply(200, json!([entry_json(&parent, "f.ts", "file")]))
                .await;
            pass_reqs += 1;
            let _ = poll(&mut s, 2.1, &mut tx);
        }
        wait(async {
            loop {
                let _ = poll(&mut s, 2.2, &mut tx);
                let idle = s
                    .transcript_display
                    .bare_paths
                    .borrow()
                    .dirs
                    .values()
                    .all(|d| d.flight.is_none() && d.fetched_at.is_some());
                if idle {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.quiet().await;
        assert_eq!(
            s.transcript_display.bare_paths.borrow().cached_dir_count(),
            MAX_PARENTS_PER_PASS
        );
        assert!(MAX_PARENTS_PER_PASS < MAX_CACHE_ENTRIES);

        // Multiple subsequent full-viewport passes must stay 100% quiet with zero revision churn.
        let stable_rev = s.revision;
        for step in 0..4 {
            let mut linked_blocks = 0usize;
            for (key, text) in &blocks {
                let plan = prepare(&s, key, text, false);
                if plan.has_links() {
                    linked_blocks += 1;
                }
            }
            assert_eq!(linked_blocks, MAX_PARENTS_PER_PASS / MAX_PARENTS_PER_BLOCK);
            assert!(!poll(&mut s, 3.0 + step as f64, &mut tx));
        }
        assert_eq!(s.revision, stable_rev);
        assert_eq!(
            s.transcript_display.bare_paths.borrow().cached_dir_count(),
            MAX_PARENTS_PER_PASS
        );
        http.quiet().await;
    });
}

#[test]
fn fresh_or_rebound_cache_debounces_streaming_demands_before_first_poll() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Streaming;
        s.files = Some(http.ui(Default::default(), "cold").with_shell(false));
        crate::git::connected_placed(&mut s, &bound, "root");
        let mut tx = rune::Tx::default();

        // Queue a streaming demand on a brand-new Cache before any poll() has initialized `now`.
        let _ = prepare(&s, "m-cold", "Check src/app.ts ", true);
        // First poll arrives with an already-advanced monotonic clock (600.0 s): must NOT dispatch.
        assert!(!poll(&mut s, 600.0, &mut tx));
        http.quiet().await;
        assert!(!poll(&mut s, 600.24, &mut tx));
        http.quiet().await;

        // Dispatch occurs only once the full 250 ms debounce window elapses (`600.25`).
        assert!(!poll(&mut s, 600.25, &mut tx));
        let req = http.accept().await;
        assert_eq!(query_param(&req.header, "path").as_deref(), Some("src"));
        req.reply(200, json!([entry_json("src", "app.ts", "file")]))
            .await;
        wait(async {
            loop {
                if poll(&mut s, 600.3, &mut tx) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;

        // Clearing (workspace switch / rebind) resets the clock so the next streaming pass also debounces.
        s.transcript_display.bare_paths.borrow_mut().clear();
        let _ = prepare(&s, "m-rebound", "Check src/app.ts ", true);
        assert!(!poll(&mut s, 900.0, &mut tx));
        http.quiet().await;
        assert!(!poll(&mut s, 900.25, &mut tx));
        let req = http.accept().await;
        assert_eq!(query_param(&req.header, "path").as_deref(), Some("src"));
        req.reply(200, json!([entry_json("src", "app.ts", "file")]))
            .await;
    });
}

#[test]
fn prepare_reuses_cached_markdown_candidates_across_frames_and_bounds_cache() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "cand").with_shell(false));
        crate::git::connected_placed(&mut s, &bound, "root");

        let md = "Review src/app.ts and `src/lib.rs` carefully.";
        for _ in 0..10 {
            let _ = prepare(&s, "m-settled", md, false);
        }
        assert_eq!(
            s.transcript_display.bare_paths.borrow().candidates.scans,
            1,
            "repeated frames on identical settled markdown must reuse cached candidates"
        );

        // Changing streaming flag is a distinct cache key.
        let _ = prepare(&s, "m-settled", md, true);
        assert_eq!(s.transcript_display.bare_paths.borrow().candidates.scans, 2);

        // Exceeding CANDIDATES_CACHE_LIMIT stays bounded.
        for i in 0..CANDIDATES_CACHE_LIMIT + 32 {
            let text = format!("Check dir{i}/file.rs ");
            let _ = prepare(&s, "m-many", &text, false);
        }
        assert_eq!(
            s.transcript_display
                .bare_paths
                .borrow()
                .candidates
                .entries
                .len(),
            CANDIDATES_CACHE_LIMIT
        );
    });
}
