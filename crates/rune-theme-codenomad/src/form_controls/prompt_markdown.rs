//! Bounded, passive Markdown rendering for verified native Question prompts.
//!
//! Plain text and simply punctuated prompts bypass parsing and memoization completely. Richer
//! prompts pass a single bounded `pulldown_cmark` admission walk memoized per field via
//! `rune::memo` (without any global content cache) and fall back to full selectable plain text
//! whenever a construct could hide information, trigger external loading or link/task/diagram
//! actions, require an unmeasured table layout, or exceed the 10,000 UTF-16 budget.

use super::question_prompt;
use crate::{
    TextRole, kit, layout,
    markdown::{self, ProseAccent},
    tokens,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use rune::El;
use rune_kit::{Markdown, MarkdownRenderers, markdown::Dialect};

const MAX_QUESTION_MARKDOWN_UTF16: usize = 10_000;
const MAX_ADMISSION_EVENTS: usize = 2_000;
const MAX_NESTING_DEPTH: usize = 8;

thread_local! {
    static PASSIVE_RENDERERS: MarkdownRenderers = MarkdownRenderers::new()
        .with_diagram(|_, _| None)
        .with_math(|_, _| None)
        .with_inline_math(|_, _| None);
    #[cfg(test)]
    static ADMISSION_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Renders a verified native Question prompt with bounded, read-only Markdown when it contains
/// admitted Markdown syntax, falling back to full selectable plain text otherwise.
///
/// `key` must uniquely identify the rendered prompt slot across Questions and fields; `rune::memo`
/// keys the admission and rendered Markdown on `(layout::appearance_key(), prompt)` without
/// retaining prompt text in a global cache.
pub fn question_prompt_markdown(key: &str, prompt: &str) -> El {
    if !needs_markdown_admission(prompt) {
        return question_prompt(prompt).selectable(true).key(key.to_owned());
    }
    rune::memo(key.to_owned(), (layout::appearance_key(), prompt), || {
        if !admit_candidate_markdown(prompt) {
            return question_prompt(prompt).selectable(true);
        }
        render_question_markdown(prompt)
    })
}

fn render_question_markdown(prompt: &str) -> El {
    let dark = layout::dark();
    let k = &*kit(dark);
    let dialect = Dialect::new()
        .autolink(false)
        .autolink_code(false)
        .hard_breaks(true)
        .html_as_text(true);
    Markdown::new(prompt.to_owned())
        .style(question_markdown_style(k, dark))
        .dialect(dialect)
        .heading_level_offset(2)
        .selectable(true)
        .copy_html(false)
        .tasks_read_only()
        .link_menu(false)
        .link_targets(|_| false)
        .renderers(PASSIVE_RENDERERS.with(Clone::clone))
        .images(|_| None)
        .wrap_code(true)
        .wrap_anywhere(true)
        .scroll_wide(false)
        .quote_frame(markdown::blockquote_frame(dark))
        .build(k)
}

fn question_markdown_style(kit: &rune_kit::Kit, dark: bool) -> rune_kit::MarkdownStyle {
    let t = tokens(dark);
    let heading = t.text(TextRole::Title);
    (*markdown::with_prose_accent(ProseAccent::Assistant, || {
        markdown::prose_style(kit, dark, false)
    }))
    .body_font(t.text(TextRole::UiSmall))
    .code_block_font(t.text(TextRole::MonoSmall))
    .heading_font(1, heading)
    .heading_font(2, heading)
    .heading_font(3, heading)
    .heading_font(4, heading)
}

fn needs_markdown_admission(prompt: &str) -> bool {
    !prompt.is_empty()
        && prompt.len() <= MAX_QUESTION_MARKDOWN_UTF16 * 3
        && may_contain_markdown(prompt)
}

#[cfg(test)]
fn admit_question_markdown(prompt: &str) -> bool {
    needs_markdown_admission(prompt) && admit_candidate_markdown(prompt)
}

fn admit_candidate_markdown(prompt: &str) -> bool {
    #[cfg(test)]
    ADMISSION_RUNS.with(|n| n.set(n.get() + 1));

    if prompt
        .encode_utf16()
        .take(MAX_QUESTION_MARKDOWN_UTF16 + 1)
        .count()
        > MAX_QUESTION_MARKDOWN_UTF16
    {
        return false;
    }
    if has_math_delimiter(prompt) || prompt.contains("[~]") || has_table_delimiter_line(prompt) {
        return false;
    }

    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(prompt, options);
    if parser.reference_definitions().iter().next().is_some() {
        return false;
    }

    let mut has_formatting = false;
    let mut depth = 0usize;
    let mut events = 0usize;
    for event in parser {
        events += 1;
        if events > MAX_ADMISSION_EVENTS {
            return false;
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph | Tag::Item => {}
                Tag::Heading { .. } | Tag::Emphasis | Tag::Strong | Tag::Strikethrough => {
                    has_formatting = true;
                }
                Tag::BlockQuote(_) | Tag::List(_) => {
                    depth += 1;
                    if depth > MAX_NESTING_DEPTH {
                        return false;
                    }
                    has_formatting = true;
                }
                Tag::CodeBlock(kind) => {
                    if let CodeBlockKind::Fenced(info) = kind
                        && !admit_fence_info(&info)
                    {
                        return false;
                    }
                    has_formatting = true;
                }
                _ => return false,
            },
            Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_)) => {
                depth = depth.saturating_sub(1);
            }
            Event::End(_) | Event::Text(_) | Event::SoftBreak | Event::HardBreak => {}
            Event::Code(_) | Event::Rule | Event::TaskListMarker(_) => {
                has_formatting = true;
            }
            _ => return false,
        }
    }
    has_formatting
}

fn may_contain_markdown(src: &str) -> bool {
    if src.as_bytes().iter().any(|&b| {
        matches!(
            b,
            b'`' | b'*' | b'_' | b'~' | b'#' | b'>' | b'-' | b'+' | b'=' | b'\t'
        )
    }) {
        return true;
    }
    src.split(['\n', '\r']).any(|line| {
        line.starts_with("    ")
            || (line
                .trim_start_matches(' ')
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_digit)
                && line.contains(['.', ')']))
    })
}

fn has_math_delimiter(src: &str) -> bool {
    src.contains('$') || src.contains("\\(") || src.contains("\\[")
}

fn has_table_delimiter_line(src: &str) -> bool {
    if !src.contains('|') {
        return false;
    }
    src.split(['\n', '\r']).any(|line| {
        let trimmed = line.trim_start_matches([' ', '\t', '>']).trim();
        trimmed.contains('|')
            && trimmed.contains('-')
            && trimmed
                .bytes()
                .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
    })
}

fn admit_fence_info(info: &str) -> bool {
    let trimmed = info.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.len() > 24 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "c#" | "f#") {
        return true;
    }
    if !trimmed.as_bytes()[0].is_ascii_alphabetic()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+'))
    {
        return false;
    }
    !matches!(
        lower.as_str(),
        "mermaid" | "math" | "latex" | "tex" | "diff" | "patch"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form_controls::primary_button;
    use rune::{Cx, Env, Key, KeyEvent, Runtime, col};

    fn nodes_with_role<'a>(
        tree: &'a rune::rune_json::Value,
        role: &str,
        out: &mut Vec<&'a rune::rune_json::Value>,
    ) {
        if tree["role"] == role {
            out.push(tree);
        }
        if let Some(children) = tree["children"].as_array() {
            for child in children {
                nodes_with_role(child, role, out);
            }
        }
    }

    fn has_action(node: &rune::rune_json::Value, action: &str) -> bool {
        node["actions"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|a| a == action))
    }

    #[test]
    fn admission_accepts_safe_markdown_and_rejects_plain_unsafe_or_oversized_prompts() {
        for plain in [
            "",
            "Pick a deployment target.",
            "Pick one. Then submit.",
            "#1: Use -1 or +2 for v1.2 (default)?",
            "Compare foo_bar and baz_qux before continuing.",
            "2026: select option A or B",
            "Path: C:\\Users\\admin\\project",
        ] {
            assert!(
                !admit_question_markdown(plain),
                "plain prompt must stay plain text: {plain:?}"
            );
        }

        for safe in [
            "Use **fast** or *deep* mode.",
            "Run `cargo check` before deploying.",
            "Skip ~~legacy~~ builds.",
            "# Scope\n\nPick one option.",
            "- [ ] Verify `src/lib.rs`\n- [x] Keep config",
            "1. First step\n2. Second step",
            "> Important note\n\nContinue?",
            "```rust\nfn main() {}\n```",
            "```c++\nint main() {}\n```",
            "```c#\nclass A {}\n```",
            "    cargo test",
        ] {
            assert!(
                admit_question_markdown(safe),
                "safe Markdown must be admitted: {safe:?}"
            );
        }

        for rejected in [
            "**See** [docs](https://example.com)",
            "**Open** <https://example.com>",
            "**Look** ![preview](https://example.com/a.png)",
            "**Note**\n\n[ref]: https://example.com",
            "**Note** [ref]\n\n[ref]: https://example.com",
            "**Matrix**\n\n| A | B |\n|---|---|\n| 1 | 2 |",
            "**Matrix**\n| A | B |\n|---|---|\n| 1 | 2 |",
            "**Matrix**\r| A | B |\r|---|---|\r| 1 | 2 |",
            "**Keep** <!-- hidden comment -->",
            "**Keep** <details>extra</details>",
            "- [~] Check config",
            "```mermaid\ngraph TD; A-->B\n```",
            "```diff\n-old\n+new\n```",
            "```math\nx + y\n```",
            "```rust title=\"main.rs\"\nfn main() {}\n```",
            "```rust{1-3}\nfn main() {}\n```",
            "```ts:src/app.ts\nexport {}\n```",
            "```rust=10\nfn main() {}\n```",
            "```rust#note\nfn main() {}\n```",
            "**Cost** $$x + y$$",
            "**Confirm**\n\n$\nx + y\n$",
            "**Formula** $a_1$",
            "**Formula** \\(x + 1\\)",
            &format!("{}> deep", "> ".repeat(MAX_NESTING_DEPTH + 1)),
            &format!("**{}**", "a".repeat(MAX_QUESTION_MARKDOWN_UTF16)),
            &format!("**{}**", "😀".repeat(MAX_QUESTION_MARKDOWN_UTF16 / 2)),
        ] {
            assert!(
                !admit_question_markdown(rejected),
                "unsafe or oversized prompt must fall back to plain text: {rejected:?}"
            );
        }
    }

    #[test]
    fn question_prompt_markdown_memoizes_renders_read_only_and_falls_back_without_truncation() {
        struct App {
            prompt: String,
            tick: usize,
        }

        fn view(s: &App, cx: &mut Cx<App>) -> El {
            let _ = s.tick;
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(question_prompt_markdown("prompt:q0", &s.prompt))
                    .child(primary_button("next-btn", "Next", false, |_: &mut App| {}))
            })
        }

        // Plain prompt short-circuits without invoking admission or memoization.
        ADMISSION_RUNS.with(|n| n.set(0));
        let mut rt = Runtime::new(
            App {
                prompt: "Pick a mode.".into(),
                tick: 0,
            },
            view,
            (420.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert_eq!(ADMISSION_RUNS.with(std::cell::Cell::get), 0);

        // Safe Markdown renders once and reuses its memo across unchanged redraws.
        rt.update(|s, _| {
            s.prompt = "# Scope\n\n- [ ] Check `src/lib.rs`\n- Use **safe** mode".into();
        });
        rt.frame(1.0 / 60.0);
        let after_first = ADMISSION_RUNS.with(std::cell::Cell::get);
        assert_eq!(after_first, 1);
        rt.update(|s, _| s.tick += 1);
        rt.frame(2.0 / 60.0);
        assert_eq!(
            ADMISSION_RUNS.with(std::cell::Cell::get),
            after_first,
            "unchanged prompt must hit rune::memo without reparsing"
        );

        let tree = rt.accessibility_json();
        let (mut headings, mut lists, mut tasks, mut links) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        nodes_with_role(&tree, "heading", &mut headings);
        nodes_with_role(&tree, "list", &mut lists);
        nodes_with_role(&tree, "check-box", &mut tasks);
        nodes_with_role(&tree, "link", &mut links);
        assert_eq!(headings.len(), 1);
        assert_eq!(lists.len(), 1);
        assert_eq!(tasks.len(), 1);
        assert!(links.is_empty());
        assert!(
            !has_action(tasks[0], "click") && !has_action(tasks[0], "focus"),
            "task checkbox must be read-only without click or focus actions"
        );
        rt.key(KeyEvent::from(Key::Tab));
        rt.frame(3.0 / 60.0);
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("next-btn"));

        // Same-key replacement with unsafe link + HTML comment + 2 leading spaces invalidates
        // memo and falls back verbatim without trimming and with no link role.
        let unsafe_prompt = "  **See** [docs](https://example.com/secret) <!-- keep -->  ";
        rt.update(|s, _| s.prompt = unsafe_prompt.into());
        rt.frame(4.0 / 60.0);
        assert_eq!(ADMISSION_RUNS.with(std::cell::Cell::get), after_first + 1);
        let tree = rt.accessibility_json();
        let mut links = Vec::new();
        nodes_with_role(&tree, "link", &mut links);
        assert!(links.is_empty());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(unsafe_prompt)),
            "fallback must preserve full raw prompt text verbatim"
        );

        // Over-10k UTF-16 prompt falls back to full plain text without truncating the tail.
        let oversized = format!(
            "**Start** {} TAIL-MARKER",
            "x".repeat(MAX_QUESTION_MARKDOWN_UTF16)
        );
        rt.update(|s, _| s.prompt = oversized.clone());
        rt.frame(5.0 / 60.0);
        let tree = rt.accessibility_json();
        let mut lists = Vec::new();
        nodes_with_role(&tree, "list", &mut lists);
        assert!(lists.is_empty());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(oversized.as_str())),
            "oversized prompt fallback must preserve full text without truncation"
        );
    }
}
