use super::*;
use rune::Runtime;
use serde_json::json;

mod cold_switch;
mod row_height_estimates;
mod sparse_tail;

fn bench_markdown_message(i: usize) -> crate::history::Row {
    let mut lines = vec![
        format!("## Transcript {i}"),
        String::new(),
        "Multilingual shaping: été · 日本語 · עברית · ภาษาไทย · 🦀. **Bold** and `inline code`."
            .to_owned(),
        String::new(),
        "```rust".to_owned(),
        format!("fn transcript_{i}(value: &str) -> usize {{"),
        "    let mut result = 0;".to_owned(),
    ];
    for j in 0..16 {
        lines.push(format!("    result += value.chars().skip({j}).count();"));
    }
    lines.push("    result".to_owned());
    lines.push("}".to_owned());
    lines.push("```".to_owned());
    lines.push(String::new());
    lines.push("> A quoted paragraph with a **formatted** word.".to_owned());
    let text = lines.join("\n");
    crate::history::decode_message(&json!({
        "id": format!("message-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [{"type": "text", "text": text}]
    }))
    .expect("bench markdown message")
    .into()
}

fn short_message(i: usize) -> crate::history::Row {
    let payload = if i % 2 == 0 {
        json!({
            "id": format!("short-{i:05}"),
            "type": "user",
            "time": {"created": i as u64},
            "text": format!("Short conversation {i}")
        })
    } else {
        json!({
            "id": format!("short-{i:05}"),
            "type": "assistant",
            "time": {"created": i as u64, "completed": (i + 1) as u64},
            "content": [{"type": "text", "text": format!("Short conversation {i}")}]
        })
    };
    crate::history::decode_message(&payload)
        .expect("short message")
        .into()
}

fn hidden_tool_only_message(i: usize) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": format!("filtered-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [
            {"type": "tool", "id": format!("read-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("src/f_{i}.rs")}}}
        ]
    }))
    .expect("filtered tool-only message")
    .into()
}

fn collapsed_tool_only_message(i: usize) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": format!("collapsed-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [
            {"type": "tool", "id": format!("edit-{i}"), "name": "edit", "state": {"status": "completed", "input": {"filePath": format!("src/f_{i}.rs")}, "content": [{"type": "text", "text": "ok"}]}}
        ]
    }))
    .expect("collapsed tool-only message")
    .into()
}

fn blank_padded_short_message(i: usize, blank_lines: usize) -> crate::history::Row {
    let text = format!("Short paragraph {i}{}", "\n".repeat(blank_lines));
    crate::history::decode_message(&json!({
        "id": format!("short-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [{"type": "text", "text": text}]
    }))
    .expect("blank-padded short message")
    .into()
}

fn link_def_padded_short_message(i: usize, defs: usize) -> crate::history::Row {
    let mut lines: Vec<String> = (0..defs)
        .map(|d| format!("[r{d}]: https://example.com/{i}/{d}"))
        .collect();
    lines.push(String::new());
    lines.push(format!("Short paragraph {i}."));
    crate::history::decode_message(&json!({
        "id": format!("short-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [{"type": "text", "text": lines.join("\n")}]
    }))
    .expect("link-def padded short message")
    .into()
}

fn whitespace_only_message(i: usize, spaces: usize) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": format!("filtered-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [
            {"type": "text", "text": " ".repeat(spaces)}
        ]
    }))
    .expect("whitespace-only message")
    .into()
}

fn mixed_rich_message(i: usize) -> crate::history::Row {
    match i % 4 {
        0 => crate::history::decode_message(&json!({
            "id": format!("mixed-{i:05}"),
            "type": "user",
            "text": format!("Please inspect module `{i}` and refactor the hot path.")
        }))
        .expect("mixed user")
        .into(),
        1 => crate::history::decode_message(&json!({
            "id": format!("mixed-{i:05}"),
            "type": "assistant",
            "time": {"created": i as u64, "completed": (i + 1) as u64},
            "content": [
                {"type": "reasoning", "text": format!("Analyzing step {i} invariants."), "time": {"created": 100, "completed": 250}},
                {"type": "tool", "id": format!("read-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("src/mod_{i}.rs")}, "content": [{"type": "text", "text": "fn example() {}\n".repeat(40)}]}},
                {"type": "tool", "id": format!("grep-{i}"), "name": "grep", "state": {"status": "completed", "input": {"pattern": "virtual_rows"}, "content": [{"type": "text", "text": "match line\n".repeat(20)}]}},
                {"type": "text", "text": format!("Reviewed `src/mod_{i}.rs`.\n\n- Found allocation in loop\n- Ready to patch")}
            ]
        }))
        .expect("mixed tools")
        .into(),
        2 => {
            let patch = format!(
                "--- a/src/mod_{i}.rs\n+++ b/src/mod_{i}.rs\n@@ -1,3 +1,3 @@\n fn f() {{\n-    let old = {i};\n+    let next = {i} + 1;\n }}\n"
            );
            crate::history::decode_message(&json!({
                "id": format!("mixed-{i:05}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "tool", "id": format!("edit-{i}"), "name": "edit", "state": {"status": "completed", "input": {"filePath": format!("src/mod_{i}.rs")}, "content": [{"type": "text", "text": "Edit applied."}], "metadata": {"diff": patch}}},
                    {"type": "text", "text": format!("Applied patch for `mod_{i}.rs`.")}
                ]
            }))
            .expect("mixed diff")
            .into()
        }
        _ => {
            let mut row = bench_markdown_message(i);
            std::sync::Arc::make_mut(&mut row).id = format!("mixed-{i:05}");
            row
        }
    }
}

struct RowInspection {
    mounted: usize,
    visible: usize,
    rows_subtree_nodes: usize,
    total_nodes: usize,
    covered: bool,
    first_visible_top: Option<(String, f32)>,
}

fn inspect_rows(rt: &Runtime<State>, row_prefixes: &[&str]) -> RowInspection {
    let elements = rt.elements();
    let history = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history"))
        .map(|el| el.rect)
        .unwrap_or([0.0; 4]);
    let rows_path = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("rows") && el.path.contains("/history/"))
        .map(|el| el.path.clone())
        .expect("rows virtual list subtree must exist under /history/");
    let rows_subtree_nodes = elements
        .iter()
        .filter(|el| el.path == rows_path || el.path.starts_with(&format!("{rows_path}/")))
        .count();
    let mut mounted = 0usize;
    let mut visible_spans: Vec<(f32, f32, String)> = Vec::new();
    for el in &elements {
        if let Some(key) = el
            .key
            .as_deref()
            .filter(|k| row_prefixes.iter().any(|p| k.starts_with(p)))
        {
            mounted += 1;
            let top = el.rect[1];
            let bottom = el.rect[1] + el.rect[3];
            if el.rect[3] > 0.5
                && history[3] > 0.0
                && bottom > history[1]
                && top < history[1] + history[3]
            {
                visible_spans.push((top, bottom, key.to_owned()));
            }
        }
    }
    visible_spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let no_interior_gap = visible_spans
        .windows(2)
        .all(|pair| pair[1].0 - pair[0].1 <= 32.0);
    let covered = history[3] > 0.0
        && visible_spans
            .first()
            .is_some_and(|(top, _, _)| *top <= history[1] + 2.0)
        && visible_spans
            .last()
            .is_some_and(|(_, bottom, _)| *bottom >= history[1] + history[3] - 24.0)
        && no_interior_gap;
    let first_visible_top = visible_spans
        .first()
        .map(|(top, _, key)| (key.clone(), *top));
    RowInspection {
        mounted,
        visible: visible_spans.len(),
        rows_subtree_nodes,
        total_nodes: elements.len(),
        covered,
        first_visible_top,
    }
}
