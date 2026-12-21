//! Bounded, passive Markdown rendering for verified native Question prompts.
//!
//! Plain text and simply punctuated prompts bypass parsing completely. Richer prompts pass a
//! single bounded `pulldown_cmark` admission walk and fall back to full selectable plain text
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
}

/// Renders a verified native Question prompt with bounded, read-only Markdown when it contains
/// admitted Markdown syntax, falling back to full selectable plain text otherwise.
pub fn question_prompt_markdown(prompt: &str) -> El {
    if !admit_question_markdown(prompt) {
        return question_prompt(prompt).selectable(true);
    }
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
    let body = t.text(TextRole::UiSmall);
    let heading = rune::TextStyle::new(body.size + 1.0, t.number("font-weight-semibold").px())
        .lh((body.size + 1.0) * t.number("line-height-tight").px());
    let sub_heading =
        rune::TextStyle::new(body.size, t.number("font-weight-semibold").px()).lh(body.line_height);
    let code_size = (body.size - 0.5).max(11.0);
    let code_font = rune::TextStyle::new(code_size, t.number("font-weight-regular").px())
        .lh((code_size * t.number("line-height-normal").px()).round())
        .mono();
    (*markdown::with_prose_accent(ProseAccent::Assistant, || {
        markdown::prose_style(kit, dark, false)
    }))
    .body_font(body)
    .heading_font(1, heading)
    .heading_font(2, heading)
    .heading_font(3, sub_heading)
    .heading_font(4, sub_heading)
    .heading_margin(1, 6.0, 2.0)
    .heading_margin(2, 6.0, 2.0)
    .heading_margin(3, 4.0, 2.0)
    .heading_margin(4, 4.0, 2.0)
    .paragraph_margin(0.0, 6.0)
    .list(20.0, 4.0)
    .list_margin(4.0, 4.0)
    .code_margin(6.0, 6.0)
    .code_block_padding(8.0, 6.0)
    .code_block_font(code_font)
    .inline_code_font(code_size / body.size, t.number("font-weight-regular").px())
    .quote_margin(4.0, 4.0)
    .rule_margin(6.0, 6.0)
}

fn admit_question_markdown(prompt: &str) -> bool {
    if prompt.is_empty() || prompt.len() > MAX_QUESTION_MARKDOWN_UTF16 * 3 {
        return false;
    }
    if !may_contain_markdown(prompt) {
        return false;
    }
    if prompt
        .encode_utf16()
        .take(MAX_QUESTION_MARKDOWN_UTF16 + 1)
        .count()
        > MAX_QUESTION_MARKDOWN_UTF16
    {
        return false;
    }
    if has_math_delimiter(prompt) || has_table_delimiter_line(prompt) {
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
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut at_line_start = true;
    while i < len {
        let b = bytes[i];
        if matches!(b, b'`' | b'*' | b'_' | b'~') {
            return true;
        }
        if at_line_start {
            at_line_start = false;
            let mut j = i;
            let mut spaces = 0usize;
            while j < len && bytes[j] == b' ' && spaces < 4 {
                spaces += 1;
                j += 1;
            }
            if spaces == 4 {
                return true;
            }
            if j < len {
                let next = bytes.get(j + 1).copied();
                let sep_or_eol = next.is_none_or(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'));
                match bytes[j] {
                    b'\t' | b'>' => return true,
                    b'#' if sep_or_eol || next == Some(b'#') => return true,
                    b'+' if sep_or_eol => return true,
                    b'-' if sep_or_eol || next == Some(b'-') => return true,
                    b'=' if sep_or_eol || next == Some(b'=') => return true,
                    b'0'..=b'9' => {
                        let mut k = j;
                        while k < len && k - j < 9 && bytes[k].is_ascii_digit() {
                            k += 1;
                        }
                        if k < len
                            && matches!(bytes[k], b'.' | b')')
                            && bytes
                                .get(k + 1)
                                .is_none_or(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'))
                        {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
            if j > i {
                i = j;
                continue;
            }
        }
        if matches!(b, b'\n' | b'\r') {
            at_line_start = true;
        }
        i += 1;
    }
    false
}

fn has_math_delimiter(src: &str) -> bool {
    src.contains("$$") || src.contains("\\(") || src.contains("\\[")
}

fn has_table_delimiter_line(src: &str) -> bool {
    if !src.contains('|') {
        return false;
    }
    src.lines().any(|line| {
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
    if trimmed.contains(|c: char| c.is_whitespace() || c == ',') {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "mermaid" | "math" | "latex" | "tex" | "diff" | "patch"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form_controls::primary_button;
    use rune::{Cx, Env, Key, KeyEvent, Runtime, col};

    fn collect_roles_and_names(
        tree: &rune::rune_json::Value,
        roles: &mut Vec<String>,
        names: &mut Vec<String>,
    ) {
        if let Some(role) = tree["role"].as_str() {
            roles.push(role.to_owned());
        }
        if let Some(name) = tree["name"].as_str() {
            names.push(name.to_owned());
        }
        if let Some(children) = tree["children"].as_array() {
            for child in children {
                collect_roles_and_names(child, roles, names);
            }
        }
    }

    #[test]
    fn admission_accepts_safe_markdown_and_rejects_plain_unsafe_or_oversized_prompts() {
        // Plain and simply punctuated prompts stay on the plain-text fast path.
        for plain in [
            "",
            "Pick a deployment target.",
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

        // Admitted sober Markdown constructs.
        for safe in [
            "Use **fast** or *deep* mode.",
            "Run `cargo check` before deploying.",
            "Skip ~~legacy~~ builds.",
            "# Scope\n\nPick one option.",
            "- [ ] Verify `src/lib.rs`\n- [x] Keep config",
            "1. First step\n2. Second step",
            "> Important note\n\nContinue?",
            "```rust\nfn main() {}\n```",
            "Snippet:\n\n    cargo test",
        ] {
            assert!(
                admit_question_markdown(safe),
                "safe Markdown must be admitted: {safe:?}"
            );
        }

        // Unsafe, lossy, unmeasured, or special-renderer constructs fall back to plain text.
        for rejected in [
            "**See** [docs](https://example.com)",
            "**Open** <https://example.com>",
            "**Look** ![preview](https://example.com/a.png)",
            "**Note**\n\n[ref]: https://example.com",
            "**Note** [ref]\n\n[ref]: https://example.com",
            "**Matrix**\n\n| A | B |\n|---|---|\n| 1 | 2 |",
            "**Matrix**\n| A | B |\n|---|---|\n| 1 | 2 |",
            "**Keep** <!-- hidden comment -->",
            "**Keep** <details>extra</details>",
            "```mermaid\ngraph TD; A-->B\n```",
            "```diff\n-old\n+new\n```",
            "```math\nx + y\n```",
            "```rust title=\"main.rs\"\nfn main() {}\n```",
            "**Cost** $$x + y$$",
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
    fn question_prompt_markdown_renders_read_only_and_falls_back_without_truncation() {
        struct App {
            prompt: String,
        }

        fn view(s: &App, cx: &mut Cx<App>) -> El {
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(question_prompt_markdown(&s.prompt))
                    .child(primary_button("next-btn", "Next", false, |_: &mut App| {}))
            })
        }

        // Safe Markdown renders structured heading, list, and inert task checkbox without stealing Tab.
        let mut rt = Runtime::new(
            App {
                prompt: "# Scope\n\n- [ ] Check `src/lib.rs`\n- Use **safe** mode".into(),
            },
            view,
            (420.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let (mut roles, mut names) = (Vec::new(), Vec::new());
        collect_roles_and_names(&tree, &mut roles, &mut names);
        assert!(roles.iter().any(|r| r == "heading"));
        assert!(roles.iter().any(|r| r == "list"));
        assert!(roles.iter().any(|r| r == "checkbox"));
        assert!(!roles.iter().any(|r| r == "link"));
        rt.key(KeyEvent::from(Key::Tab));
        rt.frame(1.0 / 60.0);
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("next-btn"));

        // Unsafe link + HTML comment falls back verbatim with no link role.
        let unsafe_prompt = "**See** [docs](https://example.com/secret) <!-- keep -->";
        rt.update(|s, _| s.prompt = unsafe_prompt.into());
        rt.frame(2.0 / 60.0);
        let tree = rt.accessibility_json();
        let (mut roles, mut names) = (Vec::new(), Vec::new());
        collect_roles_and_names(&tree, &mut roles, &mut names);
        assert!(
            !roles
                .iter()
                .any(|r| r == "link" || r == "list" || r == "heading")
        );
        assert!(
            names
                .iter()
                .any(|n| n.contains("https://example.com/secret") && n.contains("<!-- keep -->")),
            "fallback must preserve full raw prompt text verbatim"
        );

        // Over-10k UTF-16 prompt falls back to full plain text without truncating the tail.
        let oversized = format!(
            "**Start** {} TAIL-MARKER",
            "x".repeat(MAX_QUESTION_MARKDOWN_UTF16)
        );
        rt.update(|s, _| s.prompt = oversized.clone());
        rt.frame(3.0 / 60.0);
        let tree = rt.accessibility_json();
        let (mut roles, mut names) = (Vec::new(), Vec::new());
        collect_roles_and_names(&tree, &mut roles, &mut names);
        assert!(!roles.iter().any(|r| r == "heading" || r == "list"));
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(oversized.as_str())),
            "oversized prompt fallback must preserve full text without truncation"
        );
    }
}
