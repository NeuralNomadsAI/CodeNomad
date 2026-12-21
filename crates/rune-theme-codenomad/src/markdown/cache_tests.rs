use super::{
    ImageSearch,
    highlight_cache::{
        MAX_SYNTAX_CACHE_BYTES, MAX_SYNTAX_CACHE_ENTRIES, MAX_SYNTAX_ENTRY_SOURCE_BYTES,
        cached_syntax_spans, clear_syntax_cache, syntax_cache_stats,
    },
    literal_breaks,
    normalize::{literal_breaks_with_images, literal_breaks_with_images_uncached},
    prose_with_images, search_code,
    stream_cache::{
        MAX_PREFIX_ENTRIES, MAX_PREFIX_ENTRY_BYTES, MAX_PREFIX_TOTAL_BYTES, clear_prefix_cache,
        prefix_cache_stats,
    },
};
use crate::palettes::{
    ColorField, ResolvedPalette, built_in, custom, increased_contrast, with_resolved,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Debug, PartialEq)]
struct ElementSnap {
    role: String,
    key: Option<String>,
    text: Option<String>,
}

#[derive(Debug, PartialEq)]
struct FrameSnap {
    raw_index: usize,
    global_index: usize,
    language: Option<String>,
    source: String,
    open: bool,
}

#[derive(Debug, PartialEq)]
struct DiffSnap {
    raw_index: usize,
    global_index: usize,
    source: String,
    open: bool,
}

fn render_prose_snapshot(
    source: &str,
    streaming: bool,
    query_terms: &[String],
) -> (Vec<ElementSnap>, Vec<FrameSnap>, Vec<DiffSnap>) {
    type CodeLog = Rc<RefCell<Vec<FrameSnap>>>;
    type DiffLog = Rc<RefCell<Vec<DiffSnap>>>;

    let codes: CodeLog = Rc::new(RefCell::new(Vec::new()));
    let diffs: DiffLog = Rc::new(RefCell::new(Vec::new()));
    let terms = query_terms.to_vec();

    type RenderState = (String, bool, Vec<String>, CodeLog, DiffLog);
    let mut rt = rune::Runtime::new(
        (
            source.to_owned(),
            streaming,
            terms,
            codes.clone(),
            diffs.clone(),
        ),
        |(src, streaming, terms, code_log, diff_log): &RenderState, cx| {
            let code_log = code_log.clone();
            let diff_log = diff_log.clone();
            let streaming = *streaming;
            let query = (!terms.is_empty()).then_some(crate::timeline::search::Query {
                terms,
                ranked: false,
                active: true,
                claimed: None,
            });
            crate::layout::render_with_dark(cx, true, |_| {
                prose_with_images(
                    src,
                    streaming,
                    false,
                    true,
                    query,
                    |_: &mut RenderState, _, _| {},
                    |_: &mut RenderState, _, _, _| {},
                    |_| None,
                    |_, _| true,
                    move |card, frame| {
                        code_log.borrow_mut().push(FrameSnap {
                            raw_index: frame.index,
                            global_index: frame.index,
                            language: frame.language.map(str::to_owned),
                            source: frame.source.to_owned(),
                            open: frame.open,
                        });
                        card
                    },
                    move |card, frame| {
                        diff_log.borrow_mut().push(DiffSnap {
                            raw_index: frame.index,
                            global_index: frame.index,
                            source: frame.source.to_owned(),
                            open: frame.open,
                        });
                        card
                    },
                    &|src, liftable| {
                        if src == "missing.png" && liftable {
                            Some("Missing image".into())
                        } else {
                            None
                        }
                    },
                    &|_| ImageSearch::Inline,
                    |_| None,
                    |el, _, _| el,
                )
            })
        },
        (720.0, 1200.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);

    let elements = rt
        .elements()
        .into_iter()
        .map(|el| ElementSnap {
            role: el.role.to_owned(),
            key: el.key,
            text: el.text,
        })
        .collect();
    let code_snaps = codes.borrow_mut().drain(..).collect();
    let diff_snaps = diffs.borrow_mut().drain(..).collect();
    (elements, code_snaps, diff_snaps)
}

fn char_step_offsets(s: &str, step: usize) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut i = 0usize;
    while i < s.len() {
        let mut next = (i + step).min(s.len());
        while next < s.len() && !s.is_char_boundary(next) {
            next += 1;
        }
        offsets.push(next);
        i = next;
    }
    if offsets.last().copied() != Some(s.len()) {
        offsets.push(s.len());
    }
    offsets
}

#[test]
fn streaming_prefix_equivalence_matches_uncached_parse_across_rich_markdown() {
    let rich_doc = concat!(
        "# Streaming Overview\n\n",
        "Intro with **bold**, *italic*, `inline_code`, https://example.test/auto, ",
        "[Guide](https://example.test/guide), $x^2 + \\alpha = \\beta$, and price $10.00.\n",
        "Second line of intro with <b>HTML bold</b> and <kbd>Ctrl+K</kbd>.\n\n",
        "```rust\n",
        "fn compute<T: Copy>(items: &[T]) -> usize {\n",
        "    let msg = \"hello <world>\";\n\n",
        "    items.len() + msg.len()\n",
        "}\n",
        "```\n\n",
        "- [x] Completed task\n",
        "- [ ] Open task\n",
        "  - Nested bullet item\n\n",
        "- Loose item one\n\n",
        "- Loose item two\n\n",
        "Paragraph closing the loose list before an indented block.\n\n",
        "    let indented_one = 1;\n\n",
        "    let indented_two = 2;\n\n",
        "> Blockquote line one\n",
        ">\n",
        "> Blockquote line two with `code`\n\n",
        "| Col A | Col B | Col C |\n",
        "|:------|:-----:|------:|\n",
        "| one   | two   | three |\n",
        "| four  | five  | six   |\n\n",
        "```javascript\n",
        "export function greet(name) {\n",
        "  const label = `hi ${name}`;\n",
        "  return label.toUpperCase();\n",
        "}\n",
        "```\n\n",
        "$$\n",
        "\\sum_{i=1}^n i = \\frac{n(n+1)}{2}\n\n",
        "a + b = c\n",
        "$$\n\n",
        "<table><thead><tr><th>Key</th><th>Val</th></tr></thead>",
        "<tbody><tr><td>A</td><td>B</td></tr></tbody></table>\n\n",
        "```mermaid\n",
        "graph TD\n",
        "  A[Start] --> B[End]\n",
        "```\n\n",
        "```diff\n",
        "-const oldVal = 1;\n",
        "+const newVal = 2;\n",
        "```\n\n",
        "![Diagram](missing.png)\n\n",
        "##### Deep Heading Five\n\n",
        "Trailing text under H5 with compute keyword and final sentence.\n",
    );

    let ref_doc = concat!(
        "Paragraph referencing [Alpha][a] and footnote style.\n\n",
        "```rust\n",
        "let x = 42;\n",
        "```\n\n",
        "Middle paragraph before definition arrives.\n\n",
        "[a]: https://example.test/alpha \"Alpha Title\"\n",
        "[^1]: Footnote body\n",
    );

    let fallback = |src: &str, liftable: bool| -> Option<String> {
        if src == "missing.png" && liftable {
            Some("Missing image".into())
        } else {
            None
        }
    };

    for doc in [rich_doc, ref_doc] {
        for truncated in [false, true] {
            clear_prefix_cache();
            for end in char_step_offsets(doc, 17) {
                let prefix = &doc[..end];
                let cached = literal_breaks_with_images(prefix, truncated, &fallback);
                let uncached = literal_breaks_with_images_uncached(prefix, truncated, &fallback);
                assert_eq!(
                    cached.as_ref(),
                    uncached.as_ref(),
                    "normalization diverged at byte {end} (truncated={truncated})"
                );
            }
        }
    }

    // Text, roles and code/diff indices must survive incremental cache reuse.
    let query_terms = vec!["compute".to_owned()];
    clear_prefix_cache();
    clear_syntax_cache();

    let milestones = [
        rich_doc.find("items.len()").unwrap(),
        rich_doc.find("- [ ] Open task").unwrap(),
        rich_doc.find("| four").unwrap(),
        rich_doc.find("label.toUpperCase").unwrap(),
        rich_doc.find("A[Start]").unwrap(),
        rich_doc.find("Deep Heading Five").unwrap(),
        rich_doc.len(),
    ];

    for &end in &milestones {
        let prefix = &rich_doc[..end];
        let warm = render_prose_snapshot(prefix, true, &query_terms);
        clear_prefix_cache();
        clear_syntax_cache();
        let fresh = render_prose_snapshot(prefix, true, &query_terms);
        assert_eq!(
            warm, fresh,
            "warm streaming render must match fresh uncached render at offset {end}"
        );
    }

    // Reference-link document must also render identically when streamed with warm caches.
    clear_prefix_cache();
    clear_syntax_cache();
    for end in char_step_offsets(ref_doc, 23) {
        let prefix = &ref_doc[..end];
        let warm = render_prose_snapshot(prefix, true, &[]);
        clear_prefix_cache();
        let fresh = render_prose_snapshot(prefix, true, &[]);
        assert_eq!(
            warm, fresh,
            "reference-link doc render diverged at offset {end}"
        );
    }
}

#[test]
fn streaming_prefix_and_syntax_caches_eliminate_redundant_work() {
    clear_prefix_cache();
    clear_syntax_cache();

    let completed_rust = concat!(
        "fn fibonacci(n: u64) -> u64 {\n",
        "    match n {\n",
        "        0 | 1 => n,\n",
        "        _ => fibonacci(n - 1) + fibonacci(n - 2),\n",
        "    }\n",
        "}\n",
    );
    let completed_js = concat!(
        "export async function loadItems(url) {\n",
        "  const res = await fetch(url);\n",
        "  return res.json();\n",
        "}\n",
    );

    // Build a realistic multi-block response and stream 40 trailing deltas into its final block.
    let prefix_blocks = format!(
        "# Architecture\n\nFirst paragraph explaining <Vec<String>> and $x + y$ math.\n\n\
         ```rust\n{completed_rust}```\n\n\
         Middle explanation paragraph with **strong** emphasis.\n\n\
         ```javascript\n{completed_js}```\n\n\
         | Metric | Value |\n| --- | --- |\n| Latency | 4ms |\n\n"
    );
    let trailing_text = "Streaming trailing explanation sentence ".repeat(15);
    let full = format!("{prefix_blocks}{trailing_text}");

    let mut total_input_bytes = 0usize;
    let mut streamed = String::from(&prefix_blocks);
    let _ = literal_breaks(&streamed);
    total_input_bytes += streamed.len();

    for chunk in trailing_text.as_bytes().chunks(16) {
        streamed.push_str(std::str::from_utf8(chunk).expect("ascii chunk"));
        total_input_bytes += streamed.len();
        let cached = literal_breaks(&streamed);
        let uncached = literal_breaks_with_images_uncached(&streamed, false, &|_, _| None);
        assert_eq!(cached.as_ref(), uncached.as_ref());
    }
    assert_eq!(streamed, full);

    let pstats = prefix_cache_stats();
    assert!(
        pstats.prefix_hits >= 30,
        "expected repeated streaming deltas to hit committed prefix cache, got {pstats:?}"
    );
    assert_eq!(
        pstats.entries, 1,
        "a single growing stream should reuse one prefix cache slot instead of piling up prefixes: {pstats:?}"
    );
    assert!(
        pstats.normalized_bytes * 2 < total_input_bytes,
        "incremental prefix normalization must process far fewer bytes than quadratic full re-normalizations: normalized={} vs total_input={total_input_bytes}",
        pstats.normalized_bytes
    );

    // Syntax cache effectiveness: a completed code block highlighted once hits on every
    // subsequent trailing delta without re-highlighting.
    let first = cached_syntax_spans(true, "rust", completed_rust);
    assert!(!first.is_empty());
    assert_eq!(syntax_cache_stats().misses, 1);
    assert_eq!(syntax_cache_stats().hits, 0);

    for _ in 0..25 {
        let again = cached_syntax_spans(true, "rust", completed_rust);
        assert!(
            again
                .iter()
                .map(|s| s.start..s.end)
                .eq(first.iter().map(|s| s.start..s.end))
        );
        let _ = crate::layout::with_appearance(true, || {
            search_code(completed_rust, "rust", true, true, None)
        });
    }
    let sstats = syntax_cache_stats();
    assert_eq!(
        sstats.misses, 1,
        "completed code block must not be re-highlighted on subsequent deltas: {sstats:?}"
    );
    assert_eq!(
        sstats.hits, 50,
        "all 25 direct + 25 search_code calls must hit the syntax cache: {sstats:?}"
    );
}

#[test]
fn syntax_cache_isolates_dark_mode_palettes_high_contrast_and_custom_palettes() {
    clear_syntax_cache();

    let sample = "fn greet(name: &str) -> String { format!(\"hi {name}\") }\n";
    let dark_a = built_in()
        .iter()
        .find(|p| p.dark)
        .expect("first dark palette");
    let dark_b = built_in()
        .iter()
        .find(|p| p.dark && p.id != dark_a.id)
        .expect("second dark palette");
    let dark_hc = increased_contrast(Some(dark_a), true).expect("high-contrast dark palette");
    let light_a = built_in()
        .iter()
        .find(|p| !p.dark)
        .expect("first light palette");
    let custom_a = custom(Some("syntax-test"), true, false, dark_a.colors());
    let custom_b = custom(
        Some("syntax-test"),
        true,
        false,
        dark_a
            .colors()
            .with(ColorField::TextPrimary, "#aaffcc")
            .expect("valid hex"),
    );

    let check = |dark: bool, palette: Option<ResolvedPalette>| {
        with_resolved(palette, || {
            assert!(!cached_syntax_spans(dark, "rust", sample).is_empty());
        })
    };

    check(true, Some(ResolvedPalette::BuiltIn(dark_a)));
    assert_eq!(syntax_cache_stats().misses, 1);

    check(true, Some(ResolvedPalette::BuiltIn(dark_a)));
    assert_eq!(syntax_cache_stats().hits, 1);

    check(true, Some(ResolvedPalette::BuiltIn(dark_b)));
    assert_eq!(syntax_cache_stats().misses, 2);

    check(true, Some(ResolvedPalette::BuiltIn(dark_hc)));
    assert_eq!(syntax_cache_stats().misses, 3);

    check(false, Some(ResolvedPalette::BuiltIn(light_a)));
    assert_eq!(syntax_cache_stats().misses, 4);

    // Switching to custom palette A, then editing custom palette color to B isolates both.
    check(true, Some(custom_a));
    assert_eq!(syntax_cache_stats().misses, 5);
    check(true, Some(custom_b));
    assert_eq!(syntax_cache_stats().misses, 6);

    check(true, Some(ResolvedPalette::BuiltIn(dark_a)));
    assert_eq!(syntax_cache_stats().hits, 2);
    assert_eq!(syntax_cache_stats().misses, 6);
}

#[test]
fn image_fallback_changes_invalidate_cached_prefix_accurately() {
    clear_prefix_cache();

    let source = "![Chart](local.png)\n\nStreaming tail paragraph.";
    let loading = |src: &str, liftable: bool| {
        (src == "local.png" && liftable).then(|| "Loading chart".to_owned())
    };
    let loaded = |_: &str, _: bool| None;
    let missing = |src: &str, liftable: bool| {
        (src == "local.png" && liftable).then(|| "Missing chart".to_owned())
    };

    for f in [
        &loading as &dyn Fn(&str, bool) -> Option<String>,
        &loaded,
        &missing,
        &loaded,
    ] {
        let cached = literal_breaks_with_images(source, false, f);
        let uncached = literal_breaks_with_images_uncached(source, false, f);
        assert_eq!(cached.as_ref(), uncached.as_ref());
    }
}

#[test]
fn caches_enforce_strict_entry_and_byte_bounds() {
    clear_syntax_cache();
    clear_prefix_cache();

    // 1. Syntax cache: 400 distinct code blocks stay strictly bounded.
    for i in 0..400usize {
        let code =
            format!("fn item_{i}(v: usize) -> usize {{ let s = \"val-{i}\"; v + s.len() }}\n");
        let spans = cached_syntax_spans(true, "rust", &code);
        assert!(!spans.is_empty());
        let stats = syntax_cache_stats();
        assert!(
            stats.entries <= MAX_SYNTAX_CACHE_ENTRIES,
            "syntax cache exceeded entry cap: {stats:?}"
        );
        assert!(
            stats.total_bytes <= MAX_SYNTAX_CACHE_BYTES,
            "syntax cache exceeded byte budget: {stats:?}"
        );
    }

    // 2. Oversized code block bypasses cache without bloating memory.
    let before_oversized = syntax_cache_stats();
    let huge_line = "let alpha = \"beta\";\n";
    let huge_code = huge_line.repeat(MAX_SYNTAX_ENTRY_SOURCE_BYTES / huge_line.len() + 16);
    assert!(huge_code.len() > MAX_SYNTAX_ENTRY_SOURCE_BYTES);
    for _ in 0..2 {
        assert!(!cached_syntax_spans(true, "rust", &huge_code).is_empty());
    }
    let after_oversized = syntax_cache_stats();
    assert_eq!(
        after_oversized.misses,
        before_oversized.misses + 2,
        "oversized block must bypass syntax cache"
    );
    assert_eq!(
        after_oversized.entries, before_oversized.entries,
        "oversized block must not evict or bloat syntax cache"
    );
    assert!(after_oversized.total_bytes <= MAX_SYNTAX_CACHE_BYTES);

    // 3. Streaming prefix cache: 200 distinct multi-block documents stay strictly bounded.
    for i in 0..200usize {
        let doc = format!(
            "Document {i} intro paragraph with **bold**.\n\n```rust\nlet x_{i} = {i};\n```\n\nTail {i}."
        );
        let out = literal_breaks(&doc);
        let expected = literal_breaks_with_images_uncached(&doc, false, &|_, _| None);
        assert_eq!(out.as_ref(), expected.as_ref());
        let pstats = prefix_cache_stats();
        assert!(
            pstats.entries <= MAX_PREFIX_ENTRIES,
            "prefix cache exceeded entry cap: {pstats:?}"
        );
        assert!(
            pstats.total_bytes <= MAX_PREFIX_TOTAL_BYTES,
            "prefix cache exceeded byte budget: {pstats:?}"
        );
    }

    // 4. Oversized prefix bypasses cache cleanly while preserving exact output.
    let big_block = "word ".repeat(MAX_PREFIX_ENTRY_BYTES / 5 + 32);
    let huge_doc = format!("{big_block}\n\nSmall tail.");
    let out = literal_breaks(&huge_doc);
    let expected = literal_breaks_with_images_uncached(&huge_doc, false, &|_, _| None);
    assert_eq!(out.as_ref(), expected.as_ref());
    assert!(prefix_cache_stats().total_bytes <= MAX_PREFIX_TOTAL_BYTES);
}

#[test]
fn streaming_trailing_whitespace_display_math_matches_uncached() {
    let doc = "$$ \na + b\n\n$$ \n\nHello\n\n$$\nc + d\n$$";
    clear_prefix_cache();

    // Reproduces the exact two-delta sequence (commit before trailing bare `$$\n` arrives).
    let delta1 = "$$ \na + b\n\n$$ \n\nHello";
    assert_eq!(
        literal_breaks(delta1).as_ref(),
        literal_breaks_with_images_uncached(delta1, false, &|_, _| None).as_ref(),
        "delta 1 must match uncached normalization"
    );
    assert_eq!(
        literal_breaks(doc).as_ref(),
        literal_breaks_with_images_uncached(doc, false, &|_, _| None).as_ref(),
        "delta 2 must match uncached normalization"
    );

    // Also verify byte-by-byte streaming across the full document.
    clear_prefix_cache();
    for end in 1..=doc.len() {
        let prefix = &doc[..end];
        assert_eq!(
            literal_breaks(prefix).as_ref(),
            literal_breaks_with_images_uncached(prefix, false, &|_, _| None).as_ref(),
            "trailing-whitespace display math diverged at byte {end}"
        );
    }
}

#[test]
fn streaming_display_math_across_fenced_code() {
    assert_stream_math_parity("$$\n```txt\nx\n```\n\n$$\nTexte\n$$\ny^2\n$$");
}

#[test]
fn streaming_display_math_across_html_code() {
    assert_stream_math_parity("$$\n<code>x^2</code>\n\n$$\nTexte\n$$\ny^2\n$$");
    assert_stream_math_parity("$$\n<code>\n$$\n</code>\n\n$$\nTexte\n$$\ny^2\n$$");
}

fn assert_stream_math_parity(doc: &str) {
    clear_prefix_cache();
    let doc = format!("{doc}\n\nTail");
    assert_prefix_parity(&doc);
    assert!(prefix_cache_stats().prefix_hits > 0);
}

fn assert_prefix_parity(doc: &str) {
    for end in char_step_offsets(doc, 1) {
        let prefix = &doc[..end];
        assert_eq!(
            literal_breaks(prefix),
            literal_breaks_with_images_uncached(prefix, false, &|_, _| None),
            "{prefix:?}"
        );
    }
}

#[test]
fn mixed_display_math_preserves_intervening_prose_and_single_line_formulas() {
    let doc = "$$x^2\n$$\n\nTexte\n\n$$z^2$$\n\n$$\ny^2$$";
    clear_prefix_cache();
    for streaming in [false, true] {
        let (elements, frames, _) = render_prose_snapshot(doc, streaming, &[]);
        let formulas: Vec<_> = frames
            .iter()
            .filter(|frame| frame.language.as_deref() == Some("math"))
            .map(|frame| frame.source.trim())
            .collect();
        assert_eq!(formulas, ["x²", "z²", "y²"]);
        assert!(
            elements
                .iter()
                .any(|el| el.text.as_deref() == Some("Texte"))
        );
    }
}

#[test]
fn mixed_display_math_delimiter_matrix() {
    use pulldown_cmark::Parser;

    let expected = "```math\nx²\n```\n\nTexte\n\n```math\ny²\n```";
    for x in ["$$x^2$$", "$$x^2\n$$", "$$\nx^2$$", "$$\nx^2\n$$"] {
        for y in ["$$y^2$$", "$$y^2\n$$", "$$\ny^2$$", "$$\ny^2\n$$"] {
            let doc = format!("{x}\n\nTexte\n\n{y}");
            assert_stream_math_parity(&doc);
            let full = literal_breaks_with_images_uncached(&doc, false, &|_, _| None);
            assert!(
                Parser::new(&full).eq(Parser::new(expected)),
                "{doc:?} => {full:?}"
            );
        }
    }
}

#[test]
fn protected_mixed_display_math_delimiter_matrix() {
    use pulldown_cmark::Parser;

    for code in ["<code>x^2</code>", "`x^2`"] {
        for (before, after) in [("", ""), ("", "\n"), ("\n", ""), ("\n", "\n")] {
            let x = format!("$${before}{code}{after}$$");
            let literal = x.replace(code, "`x^2`").replace('\n', "  \n");
            let expected = format!("{literal}\n\nTexte\n\n```math\ny²\n```");
            for y in ["$$y^2$$", "$$y^2\n$$", "$$\ny^2$$", "$$\ny^2\n$$"] {
                let doc = format!("{x}\n\nTexte\n\n{y}");
                assert_stream_math_parity(&doc);
                let full = literal_breaks_with_images_uncached(&doc, false, &|_, _| None);
                assert!(
                    Parser::new(&full).eq(Parser::new(&expected)),
                    "{doc:?} => {full:?}"
                );
            }
        }
    }
}

#[test]
fn protected_images_and_links_keep_prose_and_next_formula() {
    use pulldown_cmark::Parser;

    for code in [
        "`![x](a)`",
        "<code>![x](a)</code>",
        "<code><https://example.test></code>",
        "![x](a)",
        "[x](https://example.test/$$)",
        "<https://example.test>",
    ] {
        let pair = format!("$${code}\n$$");
        let doc = format!("{pair}\n\nTexte\n\n$$\ny^2$$");
        let literal = literal_breaks_with_images_uncached(&pair, false, &|_, _| None);
        let expected = format!("{literal}\n\nTexte\n\n```math\ny²\n```");
        clear_prefix_cache();
        assert_prefix_parity(&doc);
        let full = literal_breaks_with_images_uncached(&doc, false, &|_, _| None);
        assert!(
            Parser::new(&full).eq(Parser::new(&expected)),
            "{doc:?} => {full:?}"
        );
        if code.contains("![") && !code.starts_with("![") {
            assert!(Parser::new(&literal).eq(Parser::new("$$`![x](a)`  \n$$")));
        }
    }
}

#[test]
fn streaming_bare_path_rewriting_preserves_prefix_cache_locality_and_equivalence() {
    clear_prefix_cache();
    let doc = concat!(
        "Opened src/app.ts:10:5 and `docs/算法.md#L10-L20` first.\n\n",
        "```rust\nlet keep = \"src/app.ts\";\n```\n\n",
        "Then check README.md#L12 and 看看src/my_file.rs吧."
    );
    let resolve = |href: &str, _: bool| {
        let (base, _) = super::bare_paths::split_line_anchor(href);
        matches!(
            base,
            "src/app.ts" | "docs/算法.md" | "README.md" | "src/my_file.rs"
        )
        .then(|| href.to_owned())
    };
    let mut prev_hits = 0usize;
    for (idx, ch) in doc.char_indices() {
        let end = idx + ch.len_utf8();
        let prefix = &doc[..end];
        let cached_norm = literal_breaks(prefix);
        let uncached_norm = literal_breaks_with_images_uncached(prefix, false, &|_, _| None);
        assert_eq!(
            cached_norm.as_ref(),
            uncached_norm.as_ref(),
            "prefix cache diverged at byte {end}"
        );
        let cached_rewritten = super::bare_paths::rewrite_markdown(&cached_norm, &resolve);
        let uncached_rewritten = super::bare_paths::rewrite_markdown(&uncached_norm, &resolve);
        assert_eq!(
            cached_rewritten.as_ref(),
            uncached_rewritten.as_ref(),
            "bare-path rewrite diverged at byte {end}"
        );
        prev_hits = prefix_cache_stats().prefix_hits;
    }
    assert!(
        prev_hits > 0,
        "streaming with bare paths must still hit the streaming prefix cache"
    );
}

#[test]
fn streaming_prose_preserves_code_scroll_across_growth_and_settlement() {
    struct Doc {
        text: String,
        streaming: bool,
    }
    let long_line = "x".repeat(400);
    let mut rt = rune::Runtime::new(
        Doc {
            text: format!("```txt\n{long_line}\n```{}", "\n\np".repeat(31)),
            streaming: true,
        },
        |s: &Doc, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                rune::col().w(300.0).child(prose_with_images(
                    &s.text,
                    s.streaming,
                    false,
                    false,
                    None,
                    |_: &mut Doc, _, _| {},
                    |_: &mut Doc, _, _, _| {},
                    |_| None,
                    |_, _| false,
                    |card, _| card,
                    |card, _| card,
                    &|_, _| None,
                    &|_| ImageSearch::Inline,
                    |_| None,
                    |el, _, _| el,
                ))
            })
        },
        (300.0, 500.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let els_before = rt.elements();
    assert!(
        els_before
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-bar")),
        "streaming unwrapped code fence must mount horizontal scroll-bar"
    );
    let viewport = els_before
        .into_iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some("scroll"))
        .expect("code scroll viewport present");
    assert_eq!(viewport.scroll_axes, [true, false]);
    let path_before = viewport.path.clone();
    rt.update(|_, tx| tx.scroll_to_x(&path_before, 140.0));
    rt.frame(1.0 / 60.0);
    let scrolled_x = rt.scroll_offset_f64("scroll").expect("scrolled").0;
    assert!(
        scrolled_x > 120.0,
        "expected scrolled code fence, got {scrolled_x}"
    );

    // Growing past the 32-block chunk boundary keeps both path and horizontal scroll offset.
    rt.update(|doc, _| doc.text.push_str("\n\nblock 33"));
    rt.frame(2.0 / 60.0);
    let els_after_growth = rt.elements();
    assert!(
        els_after_growth
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-bar")),
        "horizontal scroll-bar must stay mounted after chunk growth"
    );
    let after_growth = els_after_growth
        .into_iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some("scroll"))
        .expect("code scroll viewport after growth");
    assert_eq!(after_growth.path, path_before);
    let x_after_growth = rt.scroll_offset_f64("scroll").expect("scrolled").0;
    assert!(
        (x_after_growth - scrolled_x).abs() < 0.5,
        "lost code scroll on growth: {scrolled_x} -> {x_after_growth}"
    );

    // Settling from streaming = true to streaming = false keeps path and horizontal scroll offset.
    rt.update(|doc, _| doc.streaming = false);
    rt.frame(3.0 / 60.0);
    let els_after_settle = rt.elements();
    assert!(
        els_after_settle
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-bar")),
        "horizontal scroll-bar must stay mounted after settlement"
    );
    let after_settle = els_after_settle
        .into_iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some("scroll"))
        .expect("code scroll viewport after settlement");
    assert_eq!(after_settle.path, path_before);
    let x_after_settle = rt.scroll_offset_f64("scroll").expect("scrolled").0;
    assert!(
        (x_after_settle - scrolled_x).abs() < 0.5,
        "lost code scroll on settlement: {scrolled_x} -> {x_after_settle}"
    );
}

#[test]
fn code_wrap_toggle_preserves_body_path_and_selection_with_code_scroll_bar() {
    struct Doc {
        text: String,
        wrapped: bool,
        document_mode: bool,
    }
    let long_line = "x".repeat(400);
    let source = format!("```txt\n{long_line}\n```");

    for document_mode in [false, true] {
        let mut rt = rune::Runtime::new(
            Doc {
                text: source.clone(),
                wrapped: false,
                document_mode,
            },
            |s: &Doc, cx| {
                let wrapped = s.wrapped;
                crate::layout::render_with_dark(cx, true, |_| {
                    let md = if s.document_mode {
                        let style = *super::codenomad_markdown_style(
                            &crate::kit(true),
                            true,
                            rune::Color::TRANSPARENT,
                            false,
                        );
                        super::render_document_markdown(
                            true,
                            &s.text,
                            style,
                            "diagram",
                            Rc::new(|_: &mut Doc, _: &str, _: &mut rune::Tx| {}),
                            Rc::new(move |_: usize, _: &str| wrapped),
                            Rc::new(|_: &rune_kit::CodeFrame<'_>| rune::el().key("hdr")),
                            Rc::new(|_: &str| None),
                        )
                    } else {
                        prose_with_images(
                            &s.text,
                            false,
                            false,
                            false,
                            None,
                            |_: &mut Doc, _, _| {},
                            |_: &mut Doc, _, _, _| {},
                            |_| None,
                            move |_, _| wrapped,
                            |card, _| {
                                rune::col()
                                    .w_full()
                                    .child(rune::el().key("hdr"))
                                    .child(card)
                            },
                            |card, _| card,
                            &|_, _| None,
                            &|_| ImageSearch::Inline,
                            |_| None,
                            |el, _, _| el,
                        )
                    };
                    rune::col().w(300.0).child(md.key("md"))
                })
            },
            (300.0, 400.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let els0 = rt.elements();
        assert!(
            els0.iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-scroll-area"))
        );
        assert!(
            els0.iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-bar"))
        );
        let scroll0 = els0
            .iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some("scroll"))
            .expect("unwrapped code scroll viewport");
        assert_eq!(scroll0.scroll_axes, [true, false]);

        rt.update(|_, tx| tx.select_all_text("md"));
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.selected_text().as_deref(), Some(long_line.as_str()));
        let body_path0 = rt
            .elements()
            .into_iter()
            .find(|el| !el.exiting && el.text.as_deref() == Some(long_line.as_str()))
            .expect("code body text")
            .path;

        // Toggling wrap on unmounts scroll-bar while keeping the wrapper, body path and selection.
        rt.update(|doc, _| doc.wrapped = true);
        rt.frame(2.0 / 60.0);
        let els1 = rt.elements();
        assert!(
            els1.iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-scroll-area"))
        );
        assert!(
            !els1
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-bar"))
        );
        let scroll1 = els1
            .iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some("scroll"))
            .expect("wrapped code viewport");
        assert_eq!(scroll1.scroll_axes, [false, false]);
        let body_path1 = els1
            .into_iter()
            .find(|el| !el.exiting && el.text.as_deref() == Some(long_line.as_str()))
            .expect("wrapped code body text")
            .path;
        assert_eq!(body_path1, body_path0);
        assert_eq!(rt.selected_text().as_deref(), Some(long_line.as_str()));

        // Toggling wrap back off remounts scroll-bar without disturbing path or selection.
        rt.update(|doc, _| doc.wrapped = false);
        rt.frame(3.0 / 60.0);
        let els2 = rt.elements();
        assert!(
            els2.iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("scroll-bar"))
        );
        let body_path2 = els2
            .into_iter()
            .find(|el| !el.exiting && el.text.as_deref() == Some(long_line.as_str()))
            .expect("re-unwrapped code body text")
            .path;
        assert_eq!(body_path2, body_path0);
        assert_eq!(rt.selected_text().as_deref(), Some(long_line.as_str()));
    }
}
