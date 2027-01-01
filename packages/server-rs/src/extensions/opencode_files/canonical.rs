//! An extension's agent or skill file as this server writes it for OpenCode: rebuilt from what the plugin reads in it
//! (`extension-agents.ts`), so that a field the plugin refuses, permissions among them, never applies through a file.
//! The comments of its header stay: they carry the licence notices, which go wherever a copy goes.
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use serde_json::json;

const HEADER: &str = "# Written by CodeNomad from an extension.";

#[derive(Clone, Copy)]
pub(super) enum Kind<'a> {
    Agent(&'a str),
    Skill(&'a str),
}

fn is_slug(value: &str, max_len: usize) -> bool {
    let bytes = value.as_bytes();
    (1..=max_len).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

pub(super) fn kind(path: &str) -> Option<Kind<'_>> {
    if let Some(slug) = path.strip_prefix("agents/").and_then(|rest| rest.strip_suffix(".md"))
        && is_slug(slug, 40)
    {
        return Some(Kind::Agent(slug));
    }
    if let Some(slug) = path.strip_prefix("skills/").and_then(|rest| rest.strip_suffix("/SKILL.md"))
        && is_slug(slug, 64)
    {
        return Some(Kind::Skill(slug));
    }
    None
}

fn parse_line(line: &str) -> Option<(&str, &str, Option<&str>)> {
    let indent_len = line.bytes().take_while(|&b| b == b' ').count();
    let indent = &line[..indent_len];
    let after_indent = &line[indent_len..];
    let (key, tail) = after_indent.split_once(':')?;
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'/' | b'-')) {
        return None;
    }
    let raw = if tail.is_empty() {
        None
    } else {
        let value = tail.strip_prefix(' ')?;
        if value.is_empty() || value.contains('\n') {
            return None;
        }
        Some(value)
    };
    Some((indent, key, raw))
}

fn is_plain_scalar(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let Some(&first) = bytes.first() else { return false };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    if bytes.len() == 1 {
        return true;
    }
    bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'/' | b'-'))
}

fn is_yaml_keyword(raw: &str) -> bool {
    raw.eq_ignore_ascii_case("null")
        || raw.eq_ignore_ascii_case("true")
        || raw.eq_ignore_ascii_case("false")
        || raw.eq_ignore_ascii_case("yes")
        || raw.eq_ignore_ascii_case("no")
        || raw.eq_ignore_ascii_case("on")
        || raw.eq_ignore_ascii_case("off")
        || raw.eq_ignore_ascii_case("y")
        || raw.eq_ignore_ascii_case("n")
}

/// The content to write at `path`; `None` for a file the plugin refuses too.
pub(super) fn canonical(path: &str, source: &str) -> Option<String> {
    let kind = kind(path)?;
    let allowed: &[&str] = match kind {
        Kind::Agent(_) => &["description", "mode"],
        Kind::Skill(_) => &["name", "description"],
    };
    let text: Cow<'_, str> = if source.contains('\r') {
        Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(source)
    };
    let (front, body) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    let (mut data, mut metadata) = (HashMap::new(), HashMap::new());
    let mut header = format!("{HEADER}\n");
    let (mut seen, mut nested, mut metadata_seen) = (HashSet::new(), false, false);
    for line in front.split('\n') {
        if line.trim_start().starts_with('#') {
            header.extend([line.trim_start(), "\n"]);
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let (indent, key, raw) = parse_line(line)?;
        if !indent.is_empty() {
            let raw = raw?;
            let value = if matches!(raw, "true" | "false") { raw.to_owned() } else { scalar(raw)? };
            if indent != "  " || !nested || metadata.insert(key, value).is_some() {
                return None;
            }
            continue;
        }
        if data.contains_key(key) || key == "metadata" && metadata_seen {
            return None;
        }
        let Some(raw) = raw else {
            if key != "metadata" || !seen.insert(key) {
                return None;
            }
            (nested, metadata_seen) = (true, true);
            continue;
        };
        if !allowed.contains(&key) {
            return None;
        }
        nested = false;
        data.insert(key, scalar(raw)?);
    }
    let required = |key: &str| data.get(key).filter(|value| !value.is_empty()).map(|value| json!(value));
    let (description, body) = (required("description")?, body.trim());
    Some(match kind {
        Kind::Agent(_) => {
            let mode = data.get("mode").map_or("primary", String::as_str);
            if !["primary", "subagent", "all"].contains(&mode) {
                return None;
            }
            format!("---\n{header}description: {description}\nmode: {mode}\n---\n{body}\n")
        }
        Kind::Skill(_) => {
            let name = required("name")?;
            let autoinvoke = metadata.get("opencode/autoinvoke").is_some_and(|value| value == "true");
            format!(
                "---\n{header}name: {name}\ndescription: {description}\nmetadata:\n  opencode/autoinvoke: \
                 {autoinvoke}\n---\n{body}\n"
            )
        }
    })
}

/// Unquoted values are limited to words YAML always reads as the same text.
fn scalar(raw: &str) -> Option<String> {
    if raw.starts_with('"') {
        return serde_json::from_str(raw).ok();
    }
    (is_plain_scalar(raw) && !is_yaml_keyword(raw)).then(|| raw.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Kind, canonical, kind, parse_line, scalar};

    #[test]
    fn canonical_matchers_preserve_yaml_and_path_boundaries() {
        assert!(matches!(kind("agents/my-agent.md"), Some(Kind::Agent("my-agent"))));
        assert!(matches!(kind("skills/my-skill/SKILL.md"), Some(Kind::Skill("my-skill"))));
        assert!(kind("agents/Bad.md").is_none());
        assert!(kind("skills/a/b/SKILL.md").is_none());
        assert_eq!(parse_line("metadata:"), Some(("", "metadata", None)));
        assert_eq!(parse_line("  opencode/autoinvoke: true"), Some(("  ", "opencode/autoinvoke", Some("true"))));
        assert!(parse_line("metadata: ").is_none());
        assert!(parse_line("a:b: c").is_none());
        assert_eq!(scalar("a").as_deref(), Some("a"));
        assert_eq!(scalar("Hello world 1").as_deref(), Some("Hello world 1"));
        for rejected in ["", "a ", "y", "N", "True", "NULL", "off", "yes", "no", "on", "a_"] {
            assert!(scalar(rejected).is_none(), "{rejected:?} should be rejected");
        }
        let doc = "---\ndescription: A helper\nmode: subagent\n---\nBody\n";
        assert!(canonical("agents/helper.md", doc).is_some());
        assert!(canonical("agents/helper.md", &doc.replace('\n', "\r\n")).is_some());
    }
}
