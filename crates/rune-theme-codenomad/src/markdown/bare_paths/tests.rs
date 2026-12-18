use pulldown_cmark::{Event, Parser, Tag};

use super::{
    BARE_PATH_MAX_CANDIDATES, FileLineTarget, bare_path_candidates, collect_markdown_candidates,
    inline_code_candidate, rewrite::markdown_options, rewrite_markdown, split_line_anchor,
};

fn all_hrefs(text: &str) -> Vec<String> {
    bare_path_candidates(text)
        .into_iter()
        .flat_map(|c| c.integral.into_iter().chain(c.pieces))
        .map(|p| p.href)
        .collect()
}

#[test]
fn extracts_prose_paths_non_ascii_and_anchors() {
    assert_eq!(all_hrefs("The fix lives in src/app.ts now"), ["src/app.ts"]);
    assert_eq!(all_hrefs("See README.md for details"), ["README.md"]);
    assert_eq!(all_hrefs("edit /abs/path.ts please"), ["/abs/path.ts"]);
    assert_eq!(all_hrefs("看看src/app.ts吧，就是那個檔案"), ["src/app.ts"]);

    let cjk = bare_path_candidates(
        "已写入 docs/superpowers/specs/2026-11-26-算法工作台MVP-design.md 定稿",
    );
    assert_eq!(cjk.len(), 1);
    assert_eq!(
        cjk[0].integral.as_ref().map(|p| p.href.as_str()),
        Some("docs/superpowers/specs/2026-11-26-算法工作台MVP-design.md")
    );
    assert_eq!(
        cjk[0]
            .pieces
            .iter()
            .map(|p| p.href.as_str())
            .collect::<Vec<_>>(),
        ["docs/superpowers/specs/2026-11-26-", "MVP-design.md"]
    );

    let wrapped = bare_path_candidates("看看src/app.ts吧，就是那個檔案");
    assert!(wrapped[0].integral.is_none());
    assert_eq!(
        wrapped[0]
            .pieces
            .iter()
            .map(|p| p.href.as_str())
            .collect::<Vec<_>>(),
        ["src/app.ts"]
    );

    let glued = bare_path_candidates("对比 src/app.ts和docs/x.md 一下");
    assert_eq!(
        glued[0].integral.as_ref().map(|p| p.href.as_str()),
        Some("src/app.ts和docs/x.md")
    );
    assert_eq!(
        glued[0]
            .pieces
            .iter()
            .map(|p| p.href.as_str())
            .collect::<Vec<_>>(),
        ["src/app.ts", "docs/x.md"]
    );

    assert_eq!(
        bare_path_candidates("已写入 算法工作台MVP-design.md 了")[0]
            .integral
            .as_ref()
            .map(|p| p.href.as_str()),
        Some("算法工作台MVP-design.md")
    );
    assert_eq!(
        bare_path_candidates(r"open C:\repo\中文\app.ts there")[0]
            .integral
            .as_ref()
            .map(|p| p.href.as_str()),
        Some(r"C:\repo\中文\app.ts")
    );
    assert_eq!(
        bare_path_candidates("see docs/результаты.md now")[0]
            .integral
            .as_ref()
            .map(|p| p.href.as_str()),
        Some("docs/результаты.md")
    );
    assert_eq!(
        bare_path_candidates("规格写在 docs/算法.md，两处待确认。")[0]
            .integral
            .as_ref()
            .map(|p| p.href.as_str()),
        Some("docs/算法.md")
    );
    assert_eq!(
        bare_path_candidates("脚本/启动")[0]
            .integral
            .as_ref()
            .map(|p| p.href.as_str()),
        Some("脚本/启动")
    );
    assert_eq!(
        bare_path_candidates("放进 项目/v2/启动 里")[0]
            .integral
            .as_ref()
            .map(|p| p.href.as_str()),
        Some("项目/v2/启动")
    );
    assert_eq!(
        bare_path_candidates("看看README.md.吧")[0]
            .pieces
            .iter()
            .map(|p| p.href.as_str())
            .collect::<Vec<_>>(),
        ["README.md"]
    );
    assert_eq!(
        bare_path_candidates(r"打开C:\repo\src\app.ts")[0]
            .pieces
            .iter()
            .map(|p| p.href.as_str())
            .collect::<Vec<_>>(),
        [r"C:\repo\src\app.ts"]
    );
    let win_wrapped = bare_path_candidates(r"看看C:\repo\src\app.ts吧");
    assert!(win_wrapped[0].integral.is_none());
    assert_eq!(
        win_wrapped[0]
            .pieces
            .iter()
            .map(|p| p.href.as_str())
            .collect::<Vec<_>>(),
        [r"C:\repo\src\app.ts"]
    );
    assert_eq!(
        all_hrefs("see File:/fixture-root/README.md now"),
        ["/fixture-root/README.md"]
    );
    assert_eq!(all_hrefs("see 100%.md now"), ["100%.md"]);
}

#[test]
fn preserves_line_and_column_anchors_in_prose_and_inline_code() {
    let prose = bare_path_candidates(
        "Check src/app.ts#L123, src/app.ts#L10-L20, src/app.ts:123, and src/app.ts:10:5.",
    );
    let pieces: Vec<_> = prose.into_iter().flat_map(|c| c.pieces).collect();
    assert_eq!(
        pieces
            .iter()
            .map(|p| (p.href.as_str(), p.path.as_str(), p.anchor))
            .collect::<Vec<_>>(),
        vec![
            (
                "src/app.ts#L123",
                "src/app.ts",
                Some(FileLineTarget {
                    start_line: 123,
                    start_col: None,
                    end_line: None,
                }),
            ),
            (
                "src/app.ts#L10-L20",
                "src/app.ts",
                Some(FileLineTarget {
                    start_line: 10,
                    start_col: None,
                    end_line: Some(20),
                }),
            ),
            (
                "src/app.ts:123",
                "src/app.ts",
                Some(FileLineTarget {
                    start_line: 123,
                    start_col: None,
                    end_line: None,
                }),
            ),
            (
                "src/app.ts:10:5",
                "src/app.ts",
                Some(FileLineTarget {
                    start_line: 10,
                    start_col: Some(5),
                    end_line: None,
                }),
            ),
        ]
    );

    let cjk_anchor = bare_path_candidates("看看src/app.ts:10:5吧 和 docs/算法.md#L10-L20。");
    assert!(cjk_anchor[0].integral.is_none());
    assert_eq!(cjk_anchor[0].pieces[0].href, "src/app.ts:10:5");
    assert_eq!(cjk_anchor[0].pieces[0].path, "src/app.ts");
    assert_eq!(
        cjk_anchor[1].integral.as_ref().map(|p| p.href.as_str()),
        Some("docs/算法.md#L10-L20")
    );
    assert_eq!(
        cjk_anchor[1].integral.as_ref().map(|p| p.path.as_str()),
        Some("docs/算法.md")
    );

    let sentence_colon =
        bare_path_candidates("In src/app.ts:12: the bug, and src/app.ts:12:5: here.");
    let sentence_pieces: Vec<_> = sentence_colon.into_iter().flat_map(|c| c.pieces).collect();
    assert_eq!(
        sentence_pieces
            .iter()
            .map(|p| (p.href.as_str(), p.anchor))
            .collect::<Vec<_>>(),
        vec![
            (
                "src/app.ts:12",
                Some(FileLineTarget {
                    start_line: 12,
                    start_col: None,
                    end_line: None,
                }),
            ),
            (
                "src/app.ts:12:5",
                Some(FileLineTarget {
                    start_line: 12,
                    start_col: Some(5),
                    end_line: None,
                }),
            ),
        ]
    );
    for invalid_colon in ["src/app.ts:12:0", "src/app.ts:12:abc", "src/app.ts:12::foo"] {
        let found = bare_path_candidates(invalid_colon);
        let piece = &found[0].pieces[0];
        assert_eq!(piece.href, "src/app.ts", "{invalid_colon}");
        assert_eq!(piece.anchor, None, "{invalid_colon}");
    }

    for (raw, path, anchor) in [
        (
            "src/app.ts#L123",
            "src/app.ts",
            Some(FileLineTarget {
                start_line: 123,
                start_col: None,
                end_line: None,
            }),
        ),
        (
            "docs/算法工作台MVP-design.md#L10-L20",
            "docs/算法工作台MVP-design.md",
            Some(FileLineTarget {
                start_line: 10,
                start_col: None,
                end_line: Some(20),
            }),
        ),
        (
            "src/app.ts:123",
            "src/app.ts",
            Some(FileLineTarget {
                start_line: 123,
                start_col: None,
                end_line: None,
            }),
        ),
        (
            r"C:\repo\src\app.ts:10:5",
            r"C:\repo\src\app.ts",
            Some(FileLineTarget {
                start_line: 10,
                start_col: Some(5),
                end_line: None,
            }),
        ),
        (
            "README.md:42",
            "README.md",
            Some(FileLineTarget {
                start_line: 42,
                start_col: None,
                end_line: None,
            }),
        ),
    ] {
        let piece = inline_code_candidate(raw).expect(raw);
        assert_eq!(piece.href, raw);
        assert_eq!(piece.path, path);
        assert_eq!(piece.anchor, anchor);
    }
}

#[test]
fn rejects_urls_emails_numeric_ratios_fragments_percent_escapes_and_caps_readings() {
    for rejected in [
        "visit https://example.com/x",
        "see https://example.com/资料README.md now",
        "see //example.com/资料README.md now",
        "see http://127.0.0.1:8123/src/app.ts now",
        "see file:///work/README.md now",
        "mail me at a@b.c please",
        "mail 用户@例子.com now",
        "see mailto:a@b.c",
        "jump to #fragment",
        "jump to #README.md",
        "see docs/issue#42.md",
        "see docs/%E7%AE%97.md",
        "just hello",
        "visit s://example.com/x",
        "27/11/2026 passed 52/52 checks and 7/10 or 989/1000",
    ] {
        assert!(
            all_hrefs(rejected).is_empty(),
            "expected no candidates in {rejected:?}, got {:?}",
            all_hrefs(rejected)
        );
    }

    assert_eq!(
        all_hrefs("see docs/2026-11-26-plan.md and 2026/notes.md"),
        ["docs/2026-11-26-plan.md", "2026/notes.md"]
    );

    let glued = (0..BARE_PATH_MAX_CANDIDATES * 3)
        .map(|i| format!("d{i}/x.md"))
        .collect::<Vec<_>>()
        .join("和");
    let capped = bare_path_candidates(&glued);
    assert_eq!(capped.len(), 1);
    let readings = usize::from(capped[0].integral.is_some()) + capped[0].pieces.len();
    assert_eq!(readings, BARE_PATH_MAX_CANDIDATES);

    for invalid in [
        " src/app.ts ",
        "src/app.ts!",
        "src/app.ts?",
        "src/a\tpp.ts",
        "src/app.ts\n",
        "//host/app.ts",
        ".//src/app.ts",
        "https://example.test/guide#README.md",
        "npm run build",
        "useState",
        "docs/issue#42.md",
        "issue#42",
        "docs/%E7%AE%97.md",
        "./docs/issue#42.md",
        "27/11/2026",
        "989/1000",
        "foo:123",
        "12:34",
        "src/app.ts:0",
        "src/app.ts#L0",
    ] {
        assert!(
            inline_code_candidate(invalid).is_none(),
            "expected inline reject for {invalid:?}"
        );
    }
    assert_eq!(
        inline_code_candidate("src/app.ts.").map(|p| p.href),
        Some("src/app.ts.".into())
    );
    assert_eq!(
        inline_code_candidate("前端-v2/run-测试").map(|p| p.href),
        Some("前端-v2/run-测试".into())
    );
}

#[test]
fn bang_before_verified_path_keeps_text_and_link() {
    let source = r"!README.md !`README.md` \!README.md \\!README.md";
    let rewritten = rewrite_markdown(source, &|href, _| {
        (href == "README.md").then(|| href.to_owned())
    });
    let mut visible = String::new();
    let mut links = Vec::new();
    for event in Parser::new_ext(&rewritten, markdown_options()) {
        match event {
            Event::Start(Tag::Image { .. }) => panic!("unexpected image: {rewritten}"),
            Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.into_string()),
            Event::Text(text) | Event::Code(text) => visible.push_str(&text),
            _ => {}
        }
    }
    assert_eq!(visible, r"!README.md !README.md !README.md \!README.md");
    assert_eq!(links, ["README.md"; 4]);
}

#[test]
fn rewrites_prose_and_inline_code_while_skipping_fences_links_and_images() {
    let md = concat!(
        "Check src/my_file.rs:10:5 and `docs/算法.md#L10-L20`.\n\n",
        "```rust\nsrc/my_file.rs\n```\n\n",
        "[keep](src/my_file.rs) ![src/my_file.rs](img.png) ![src/my_file.rs]()\n"
    );
    let out = rewrite_markdown(md, &|href, _| {
        let (base, _) = split_line_anchor(href);
        matches!(base, "src/my_file.rs" | "docs/算法.md").then(|| href.to_owned())
    });
    assert_eq!(
        out,
        concat!(
            "Check [src/my\\_file.rs:10:5](<src/my_file.rs:10:5>) and [`docs/算法.md#L10-L20`](<docs/算法.md#L10-L20>).\n\n",
            "```rust\nsrc/my_file.rs\n```\n\n",
            "[keep](src/my_file.rs) ![src/my_file.rs](img.png) ![src/my_file.rs]()\n"
        )
    );
    // Verify parsed plain text of the rewritten paragraph is identical to original visible text.
    let mut links = Vec::new();
    let mut rendered = String::new();
    for event in Parser::new_ext(&out, markdown_options()) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.into_string()),
            Event::Text(t) | Event::Code(t) => rendered.push_str(&t),
            _ => {}
        }
    }
    assert_eq!(
        links,
        [
            "src/my_file.rs:10:5",
            "docs/算法.md#L10-L20",
            "src/my_file.rs"
        ]
    );
    assert!(rendered.contains("Check src/my_file.rs:10:5 and docs/算法.md#L10-L20."));
}

#[test]
fn streaming_collection_skips_incomplete_trailing_token_and_handles_multibyte_utf8() {
    assert!(collect_markdown_candidates("See src/app", true).is_empty());
    assert!(collect_markdown_candidates("See src/app.", true).is_empty());
    assert!(collect_markdown_candidates("See docs/算", true).is_empty());
    assert!(collect_markdown_candidates("See 🦀/test.rs", true).is_empty());
    assert_eq!(
        collect_markdown_candidates("See src/app.ts and next", true)
            .into_iter()
            .map(|c| c.href)
            .collect::<Vec<_>>(),
        ["src/app.ts"]
    );
    assert_eq!(
        collect_markdown_candidates("See src/app.ts", false)
            .into_iter()
            .map(|c| c.href)
            .collect::<Vec<_>>(),
        ["src/app.ts"]
    );
    // Arbitrary multi-byte UTF-8 around punctuation must never panic.
    for sample in [
        "🦀:10:5/é\u{0301}/नेपाली/עִבְרִית/العربية/算法.md#L1-L2",
        "🔥🔥🔥",
        "a/🦀/b.rs:1:2",
        "docs/e\u{0301}.md",
    ] {
        let _ = bare_path_candidates(sample);
        let _ = inline_code_candidate(sample);
        let _ = collect_markdown_candidates(sample, false);
        let _ = collect_markdown_candidates(sample, true);
    }
}
