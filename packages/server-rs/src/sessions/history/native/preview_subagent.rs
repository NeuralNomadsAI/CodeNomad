//! Streaming helpers for subagent `outlinePreview` extraction, synthetic report parsing,
//! boundary pairing, and bounded `**Prompt**` / `**Output**` formatting.
use super::{
    parse_fields::{drain_map, drain_seq, ignore_non_map_variants, ignore_non_string_variants, ignore_scalars},
    preview_parse::{PREVIEW_UTF16_LIMIT, truncate_utf16},
};
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt,
};

pub(super) fn is_subagent_tool_name(name: &str) -> bool {
    let trimmed = name.trim();
    let canonical = match trimmed.as_bytes().get(..9) {
        Some(prefix) if prefix.eq_ignore_ascii_case(b"opencode_") => &trimmed[9..],
        _ => trimmed,
    };
    canonical.eq_ignore_ascii_case("task") || canonical.eq_ignore_ascii_case("subagent")
}

/// Matches `codenomad_client::history::valid_id`.
pub(super) fn is_valid_child_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}

fn utf16_len(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.encode_utf16().count() }
}

/// Formats a subagent preview matching `packages/rune-app/src/timeline/preview/format.rs`:
/// reserves half of the remaining 4,096 UTF-16 budget for `Output` when both sections are non-empty.
pub(super) fn format_subagent_preview(prompt: &str, output: &str) -> String {
    let mut text = String::new();
    let mut remaining = PREVIEW_UTF16_LIMIT;
    for (heading_label, value, reserve) in [("Prompt", prompt, !output.trim().is_empty()), ("Output", output, false)] {
        let sep = if text.is_empty() { "" } else { "\n\n" };
        let heading = format!("{sep}**{heading_label}**\n\n");
        let heading_units = utf16_len(&heading);
        let budget = if reserve { remaining / 2 } else { remaining };
        let bounded = truncate_utf16(value, budget.saturating_sub(heading_units));
        let trimmed = bounded.trim();
        if !trimmed.is_empty() && heading_units <= remaining {
            text.push_str(&heading);
            text.push_str(trimmed);
            remaining = remaining.saturating_sub(heading_units.saturating_add(utf16_len(trimmed)));
        }
    }
    text
}

/// Minimum guaranteed prompt contribution under `reserve = true` so background launches charge
/// only what `format_subagent_preview` will definitely emit when a report is present.
pub(super) fn format_subagent_prompt_reserved(prompt: &str) -> String {
    let heading = "**Prompt**\n\n";
    let heading_units = utf16_len(heading);
    let budget = PREVIEW_UTF16_LIMIT / 2;
    let bounded = truncate_utf16(prompt, budget.saturating_sub(heading_units));
    let trimmed = bounded.trim();
    if trimmed.is_empty() { String::new() } else { format!("{heading}{trimmed}") }
}

/// Matches the boundary-pairing rule in `packages/rune-app/src/chat/tools/task/delivery.rs`.
pub(super) fn resolve_report<'a>(
    launch_at: Option<u64>,
    same_child_launches: &[u64],
    reports: &'a [(u64, String, String)],
) -> Option<&'a str> {
    let from = launch_at?;
    let mut boundaries: Vec<u64> = same_child_launches.iter().copied().filter(|at| *at > from).collect();
    boundaries.sort_unstable();
    let first = reports.iter().filter(|(created, _, _)| *created >= from).map(|(created, _, _)| *created).min()?;
    let end = boundaries.into_iter().find(|next| *next > first).unwrap_or(u64::MAX);
    reports
        .iter()
        .filter(|(created, _, _)| *created >= from && *created < end)
        .max_by_key(|(created, row_id, _)| (*created, row_id.as_str()))
        .map(|(_, _, body)| body.as_str())
}

struct BoundedStrSeed {
    limit: usize,
}
impl<'de> DeserializeSeed<'de> for BoundedStrSeed {
    type Value = Option<String>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for BoundedStrSeed {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("string")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(truncate_utf16(v, self.limit)))
    }
    ignore_non_string_variants!(None);
}

struct PositiveU64Seed;
impl<'de> DeserializeSeed<'de> for PositiveU64Seed {
    type Value = Option<u64>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for PositiveU64Seed {
    type Value = Option<u64>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("timestamp")
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok((v > 0).then_some(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok((v > 0).then_some(v as u64))
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok(None)
    }
}

pub(super) struct TimeCreatedSeed;
impl<'de> DeserializeSeed<'de> for TimeCreatedSeed {
    type Value = Option<u64>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for TimeCreatedSeed {
    type Value = Option<u64>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("time object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut created = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "created" {
                created = map.next_value_seed(PositiveU64Seed)?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(created)
    }
    ignore_non_map_variants!(None);
}

pub(super) struct PartTimeSeed;
impl<'de> DeserializeSeed<'de> for PartTimeSeed {
    type Value = Option<u64>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for PartTimeSeed {
    type Value = Option<u64>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("part time object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut ran, mut created) = (None, None);
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "ran" => ran = map.next_value_seed(PositiveU64Seed)?,
                "created" => created = map.next_value_seed(PositiveU64Seed)?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(ran.or(created))
    }
    ignore_non_map_variants!(None);
}

pub(super) struct StateErrorSeed;
impl<'de> DeserializeSeed<'de> for StateErrorSeed {
    type Value = Option<String>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for StateErrorSeed {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool state error")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(truncate_utf16(v, PREVIEW_UTF16_LIMIT)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut msg = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "message" {
                msg = map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(msg)
    }
    ignore_scalars!(None);
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(None)
    }
}

pub(super) struct StateInputPromptSeed;
impl<'de> DeserializeSeed<'de> for StateInputPromptSeed {
    type Value = Option<String>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for StateInputPromptSeed {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool state input")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut prompt = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "prompt" {
                prompt = map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(prompt)
    }
    ignore_non_map_variants!(None);
}

struct NonNegativeU64Seed;
impl<'de> DeserializeSeed<'de> for NonNegativeU64Seed {
    type Value = Option<u64>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for NonNegativeU64Seed {
    type Value = Option<u64>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("non-negative timestamp")
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Some(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok((v >= 0).then_some(v as u64))
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok(None)
    }
}

struct ReportTimeCreatedSeed;
impl<'de> DeserializeSeed<'de> for ReportTimeCreatedSeed {
    type Value = Option<u64>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ReportTimeCreatedSeed {
    type Value = Option<u64>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("report time object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut created = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "created" {
                created = map.next_value_seed(NonNegativeU64Seed)?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(created)
    }
    ignore_non_map_variants!(None);
}

enum MetaChild {
    Missing,
    Empty,
    Valid(String),
    Invalid,
}

struct ChildIdSeed;
impl<'de> DeserializeSeed<'de> for ChildIdSeed {
    type Value = MetaChild;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ChildIdSeed {
    type Value = MetaChild;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("child session id")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        if v.is_empty() {
            Ok(MetaChild::Empty)
        } else if is_valid_child_id(v) {
            Ok(MetaChild::Valid(v.to_owned()))
        } else {
            Ok(MetaChild::Invalid)
        }
    }
    ignore_non_string_variants!(MetaChild::Missing);
}

pub(super) struct StateMetadataSeed;
impl<'de> DeserializeSeed<'de> for StateMetadataSeed {
    type Value = (Option<String>, Option<String>);
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for StateMetadataSeed {
    type Value = (Option<String>, Option<String>);
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool state metadata")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut status, mut camel, mut upper) = (None, MetaChild::Missing, MetaChild::Missing);
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "status" => status = map.next_value_seed(BoundedStrSeed { limit: 32 })?,
                "sessionId" => camel = map.next_value_seed(ChildIdSeed)?,
                "sessionID" => upper = map.next_value_seed(ChildIdSeed)?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        let child = match camel {
            MetaChild::Valid(id) => Some(id),
            MetaChild::Invalid => None,
            MetaChild::Missing | MetaChild::Empty => match upper {
                MetaChild::Valid(id) => Some(id),
                _ => None,
            },
        };
        Ok((status, child))
    }
    ignore_non_map_variants!((None, None));
}

pub(super) struct SubagentReportPreview {
    pub(super) child: String,
    pub(super) created: u64,
    pub(super) body: String,
}

/// Mirrors `crates/codenomad-client/src/content/subagent.rs`, checking closing tags and `wanted`
/// before allocating a bounded UTF-16 excerpt of the body.
fn parse_report_text(raw: &str, wanted: &HashSet<String>) -> Option<(String, String)> {
    let trimmed = raw.trim_end();
    let (header, body) = trimmed.split_once('\n')?;
    let (closing, rest) = if let Some(rest) = header.strip_prefix("<subagent sessionID=\"") {
        ("\n</subagent>", rest)
    } else if let Some(rest) = header.strip_prefix("<background-result kind=\"subagent\" sessionID=\"") {
        ("\n</background-result>", rest)
    } else {
        return None;
    };
    let (child, tail) = rest.split_once('"')?;
    if !is_valid_child_id(child) || !wanted.contains(child) {
        return None;
    }
    let (state, attributes) = tail.strip_prefix(" state=\"")?.split_once('"')?;
    if !matches!(state, "running" | "completed" | "error" | "cancelled") || !attributes.ends_with('>') {
        return None;
    }
    let inner = body.strip_suffix(closing)?;
    Some((child.to_owned(), truncate_utf16(inner, PREVIEW_UTF16_LIMIT)))
}

struct ReportTextSeed<'a>(&'a HashSet<String>);
impl<'de> DeserializeSeed<'de> for ReportTextSeed<'_> {
    type Value = Option<(String, String)>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ReportTextSeed<'_> {
    type Value = Option<(String, String)>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("report text")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(parse_report_text(v, self.0))
    }
    ignore_non_string_variants!(None);
}

struct ReportPartSeed<'a>(&'a HashSet<String>);
impl<'de> DeserializeSeed<'de> for ReportPartSeed<'_> {
    type Value = Option<(String, String)>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ReportPartSeed<'_> {
    type Value = Option<(String, String)>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("synthetic part")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut is_text, mut matched) = (false, None);
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "type" => is_text = map.next_value_seed(BoundedStrSeed { limit: 16 })?.as_deref() == Some("text"),
                "text" => matched = map.next_value_seed(ReportTextSeed(self.0))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(if is_text { matched } else { None })
    }
    ignore_non_map_variants!(None);
}

struct ReportContentSeed<'a> {
    wanted: &'a HashSet<String>,
    out: &'a mut HashMap<String, String>,
}
impl<'de> DeserializeSeed<'de> for ReportContentSeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ReportContentSeed<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("synthetic content")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while let Some(item) = seq.next_element_seed(ReportPartSeed(self.wanted))? {
            if let Some((child, body)) = item {
                self.out.insert(child, body);
            }
        }
        Ok(())
    }
    ignore_scalars!(());
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)
    }
}

struct ReportEnvelopeSeed<'a>(&'a HashSet<String>);
impl<'de> DeserializeSeed<'de> for ReportEnvelopeSeed<'_> {
    type Value = Vec<SubagentReportPreview>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ReportEnvelopeSeed<'_> {
    type Value = Vec<SubagentReportPreview>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("synthetic message envelope")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut created = None;
        let mut matches: HashMap<String, String> = HashMap::new();
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "time" => created = map.next_value_seed(ReportTimeCreatedSeed)?,
                "text" => {
                    if let Some((child, body)) = map.next_value_seed(ReportTextSeed(self.0))? {
                        matches.insert(child, body);
                    }
                }
                "content" => {
                    map.next_value_seed(ReportContentSeed { wanted: self.0, out: &mut matches })?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        let Some(created) = created else {
            return Ok(Vec::new());
        };
        Ok(matches.into_iter().map(|(child, body)| SubagentReportPreview { child, created, body }).collect())
    }
    ignore_non_map_variants!(Vec::new());
}

pub(super) fn parse_subagent_report_preview(
    raw: &str,
    wanted: &HashSet<String>,
) -> Result<Vec<SubagentReportPreview>, ()> {
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    let reports = ReportEnvelopeSeed(wanted).deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(reports)
}

struct SubagentNameBoolSeed;
impl<'de> DeserializeSeed<'de> for SubagentNameBoolSeed {
    type Value = bool;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for SubagentNameBoolSeed {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool name")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(is_subagent_tool_name(v))
    }
    ignore_non_string_variants!(false);
}

struct LaunchStateSeed<'a>(&'a HashSet<String>);
impl<'de> DeserializeSeed<'de> for LaunchStateSeed<'_> {
    type Value = Option<String>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for LaunchStateSeed<'_> {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("launch tool state")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut status, mut meta_status, mut child) = (None, None, None);
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "status" => status = map.next_value_seed(BoundedStrSeed { limit: 32 })?,
                "metadata" => {
                    let (ms, cid) = map.next_value_seed(StateMetadataSeed)?;
                    meta_status = ms;
                    child = cid;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        if status.as_deref() == Some("completed") && meta_status.as_deref() == Some("running") {
            Ok(child.filter(|id| self.0.contains(id)))
        } else {
            Ok(None)
        }
    }
    ignore_non_map_variants!(None);
}

struct LaunchPartSeed<'a>(&'a HashSet<String>);
impl<'de> DeserializeSeed<'de> for LaunchPartSeed<'_> {
    type Value = Option<(String, Option<u64>)>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for LaunchPartSeed<'_> {
    type Value = Option<(String, Option<u64>)>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("assistant tool part")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut is_tool, mut is_subagent, mut started, mut child) = (false, false, None, None);
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "type" => is_tool = map.next_value_seed(BoundedStrSeed { limit: 16 })?.as_deref() == Some("tool"),
                "name" => is_subagent = map.next_value_seed(SubagentNameBoolSeed)?,
                "time" => started = map.next_value_seed(PartTimeSeed)?,
                "state" => child = map.next_value_seed(LaunchStateSeed(self.0))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(if is_tool && is_subagent { child.map(|cid| (cid, started)) } else { None })
    }
    ignore_non_map_variants!(None);
}

struct LaunchContentSeed<'a> {
    wanted: &'a HashSet<String>,
    out: &'a mut Vec<(String, Option<u64>)>,
}
impl<'de> DeserializeSeed<'de> for LaunchContentSeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for LaunchContentSeed<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("assistant content")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while let Some(item) = seq.next_element_seed(LaunchPartSeed(self.wanted))? {
            if let Some(launch) = item {
                self.out.push(launch);
            }
        }
        Ok(())
    }
    ignore_scalars!(());
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)
    }
}

struct LaunchEnvelopeSeed<'a>(&'a HashSet<String>);
impl<'de> DeserializeSeed<'de> for LaunchEnvelopeSeed<'_> {
    type Value = Vec<(String, u64)>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for LaunchEnvelopeSeed<'_> {
    type Value = Vec<(String, u64)>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("assistant message envelope")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut created = None;
        let mut launches = Vec::new();
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "time" => created = map.next_value_seed(TimeCreatedSeed)?,
                "content" => {
                    map.next_value_seed(LaunchContentSeed { wanted: self.0, out: &mut launches })?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(launches.into_iter().filter_map(|(child, started)| started.or(created).map(|at| (child, at))).collect())
    }
    ignore_non_map_variants!(Vec::new());
}

struct MessageCreatedSeed;
impl<'de> DeserializeSeed<'de> for MessageCreatedSeed {
    type Value = Option<u64>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for MessageCreatedSeed {
    type Value = Option<u64>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("message envelope")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut created = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "time" {
                created = map.next_value_seed(TimeCreatedSeed)?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(created)
    }
    ignore_non_map_variants!(None);
}

pub(super) fn parse_message_created(raw: &str) -> Result<Option<u64>, ()> {
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    let created = MessageCreatedSeed.deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(created)
}

pub(super) fn parse_subagent_launches(raw: &str, wanted_children: &HashSet<String>) -> Result<Vec<(String, u64)>, ()> {
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    let launches = LaunchEnvelopeSeed(wanted_children).deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(launches)
}

pub(super) fn parse_split_subagent_launch(
    raw: &str,
    msg_created: Option<u64>,
    wanted_children: &HashSet<String>,
) -> Result<Option<(String, u64)>, ()> {
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    let launch = LaunchPartSeed(wanted_children).deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(launch.and_then(|(child, started)| started.or(msg_created).map(|at| (child, at))))
}
