//! An extension's agent or skill file as this server writes it for OpenCode: rebuilt from what the plugin reads in it
//! (`extension-agents.ts`), so that a field the plugin refuses, permissions among them, never applies through a file.
//! The comments of its header stay: they carry the licence notices, which go wherever a copy goes.
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use regex::Regex;
use serde_json::json;

macro_rules! pattern {
    ($name:ident, $source:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($source).expect("static pattern"));
    };
}
pattern!(AGENT, r"^agents/([a-z][a-z0-9-]{0,39})\.md$");
pattern!(SKILL, r"^skills/([a-z][a-z0-9-]{0,63})/SKILL\.md$");
pattern!(LINE, r"^( *)([A-Za-z0-9_/-]+):(?: (.+))?$");
pattern!(PLAIN, r"^[A-Za-z][A-Za-z0-9 ._/-]*[A-Za-z0-9]$|^[A-Za-z]$");
pattern!(KEYWORD, r"(?i)^(?:null|true|false|yes|no|on|off|y|n)$");

const HEADER: &str = "# Written by CodeNomad from an extension.";

#[derive(Clone, Copy)]
pub(super) enum Kind<'a> {
    Agent(&'a str),
    Skill(&'a str),
}

pub(super) fn kind(path: &str) -> Option<Kind<'_>> {
    let id = |pattern: &Regex| pattern.captures(path).map(|found| found.get(1).expect("one group").as_str());
    id(&AGENT).map(Kind::Agent).or_else(|| id(&SKILL).map(Kind::Skill))
}

/// The content to write at `path`; `None` for a file the plugin refuses too.
pub(super) fn canonical(path: &str, source: &str) -> Option<String> {
    let kind = kind(path)?;
    let allowed: &[&str] = match kind {
        Kind::Agent(_) => &["description", "mode"],
        Kind::Skill(_) => &["name", "description"],
    };
    let text = source.replace("\r\n", "\n").replace('\r', "\n");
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
        let found = LINE.captures(line)?;
        let (indent, key, raw) = (&found[1], found.get(2)?.as_str(), found.get(3).map(|raw| raw.as_str()));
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
    (PLAIN.is_match(raw) && !KEYWORD.is_match(raw)).then(|| raw.to_owned())
}
