//! Streaming serde visitors for `outlinePreview` that extract only bounded 4,096-UTF-16-unit
//! prose and tool excerpts without allocating large tool inputs or attachments.
use super::{
    parse_fields::{drain_map, drain_seq, ignore_non_map_variants, ignore_non_string_variants, ignore_scalars},
    preview_subagent::{
        PartTimeSeed, StateErrorSeed, StateInputPromptSeed, StateMetadataSeed, TimeCreatedSeed,
        format_subagent_preview, format_subagent_prompt_reserved, is_subagent_tool_name, is_valid_child_id,
    },
};
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{borrow::Cow, fmt};

pub(super) const PREVIEW_UTF16_LIMIT: usize = 4096;

#[derive(Default)]
pub(super) struct BoundedPreview {
    pub(super) buf: String,
    pub(super) utf16_len: usize,
}

impl BoundedPreview {
    /// Mirrors `append(current, value)` in `outline-preview.ts`: counts UTF-16 code units,
    /// joins non-empty prefixes with `\n\n`, and never leaves a trailing high surrogate.
    pub(super) fn append(&mut self, value: &str) {
        if self.utf16_len >= PREVIEW_UTF16_LIMIT {
            return;
        }
        if !self.buf.is_empty() {
            let sep = (PREVIEW_UTF16_LIMIT - self.utf16_len).min(2);
            self.buf.push_str(&"\n\n"[..sep]);
            self.utf16_len += sep;
        }
        let remain = PREVIEW_UTF16_LIMIT - self.utf16_len;
        let n = value.len().min(remain);
        if value.as_bytes()[..n].is_ascii() {
            self.buf.push_str(&value[..n]);
            self.utf16_len += n;
            return;
        }
        for ch in value.chars() {
            let units = ch.len_utf16();
            if self.utf16_len + units > PREVIEW_UTF16_LIMIT {
                break;
            }
            self.buf.push(ch);
            self.utf16_len += units;
        }
    }
}

pub(super) fn truncate_utf16(value: &str, max_units: usize) -> String {
    let n = value.len().min(max_units);
    if value.as_bytes()[..n].is_ascii() {
        return value[..n].to_owned();
    }
    let mut units = 0usize;
    let mut end_byte = 0usize;
    for (byte, ch) in value.char_indices() {
        let u = ch.len_utf16();
        if units + u > max_units {
            break;
        }
        units += u;
        end_byte = byte + ch.len_utf8();
    }
    value[..end_byte].to_owned()
}

fn format_tool_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(PREVIEW_UTF16_LIMIT) + 4);
    out.push_str("**");
    let mut units = 2usize;
    let mut truncated = false;
    for ch in name.chars() {
        if matches!(ch, '\\' | '*' | '`' | '_') {
            continue;
        }
        let u = ch.len_utf16();
        if units + u > PREVIEW_UTF16_LIMIT {
            truncated = true;
            break;
        }
        out.push(ch);
        units += u;
    }
    if !truncated {
        for ch in "**".chars() {
            if units + 1 > PREVIEW_UTF16_LIMIT {
                break;
            }
            out.push(ch);
            units += 1;
        }
    }
    out
}

#[derive(Default)]
pub(super) struct PreviewBudget {
    pub(super) utf16_len: usize,
    tail_kept: bool,
}

impl PreviewBudget {
    /// Mirrors `BoundedPreview::append` UTF-16 counting (including `\n\n` separators and
    /// dropping a surrogate that would straddle `PREVIEW_UTF16_LIMIT`). Once the zero-prefix
    /// count reaches `PREVIEW_UTF16_LIMIT`, keeps at most one trailing item so a non-empty
    /// prefix that landed on `PREVIEW_UTF16_LIMIT - 1` still receives its final `\n`.
    pub(super) fn take(&mut self, value: &str) -> bool {
        if self.utf16_len >= PREVIEW_UTF16_LIMIT {
            if self.tail_kept {
                return false;
            }
            self.tail_kept = true;
            return true;
        }
        if self.utf16_len == 0 && value.is_empty() {
            return false;
        }
        if self.utf16_len > 0 {
            let sep = (PREVIEW_UTF16_LIMIT - self.utf16_len).min(2);
            self.utf16_len += sep;
        }
        let remain = PREVIEW_UTF16_LIMIT - self.utf16_len;
        let n = value.len().min(remain);
        if value.as_bytes()[..n].is_ascii() {
            self.utf16_len += n;
            return true;
        }
        for ch in value.chars() {
            let u = ch.len_utf16();
            if self.utf16_len + u > PREVIEW_UTF16_LIMIT {
                break;
            }
            self.utf16_len += u;
        }
        true
    }

    pub(super) fn exhausted(&self) -> bool {
        self.utf16_len >= PREVIEW_UTF16_LIMIT && self.tail_kept
    }
}

#[derive(Default)]
pub(super) struct PartPreview {
    pub(super) part_type: Option<String>,
    pub(super) part_id: Option<String>,
    text: Option<String>,
    synthetic_truthy: bool,
    ignored_truthy: bool,
    name: Option<String>,
    is_subagent_name: bool,
    part_started: Option<u64>,
    state_status: Option<String>,
    state_error: Option<String>,
    input_prompt: Option<String>,
    meta_status: Option<String>,
    meta_session_id: Option<String>,
    state_title: Option<String>,
    state_output: Option<String>,
    leading_empty_state_blocks: u16,
    state_texts: Vec<String>,
    non_object_block: bool,
}

impl PartPreview {
    fn reset_state(&mut self) {
        self.state_status = None;
        self.state_error = None;
        self.input_prompt = None;
        self.meta_status = None;
        self.meta_session_id = None;
        self.state_title = None;
        self.state_output = None;
        self.leading_empty_state_blocks = 0;
        self.state_texts.clear();
        self.non_object_block = false;
    }

    pub(super) fn is_background_subagent(&self) -> bool {
        self.part_type.as_deref() == Some("tool")
            && self.is_subagent_name
            && self.state_status.as_deref() == Some("completed")
            && self.meta_status.as_deref() == Some("running")
    }

    pub(super) fn background_child(&self) -> Option<&str> {
        self.is_background_subagent()
            .then_some(self.meta_session_id.as_deref())
            .flatten()
            .filter(|id| is_valid_child_id(id))
    }

    pub(super) fn launch_at(&self, msg_created: Option<u64>) -> Option<u64> {
        self.part_started.or(msg_created)
    }

    fn foreground_result(&self) -> Cow<'_, str> {
        if let Some(out) = self.state_output.as_deref().filter(|s| !s.trim().is_empty()) {
            return Cow::Borrowed(out);
        }
        let joined: Vec<&str> = self.state_texts.iter().map(String::as_str).filter(|s| !s.trim().is_empty()).collect();
        if !joined.is_empty() {
            return Cow::Owned(joined.join("\n\n"));
        }
        if self.state_status.as_deref() == Some("error")
            && let Some(err) = self.state_error.as_deref().filter(|s| !s.trim().is_empty())
        {
            return Cow::Borrowed(err);
        }
        Cow::Borrowed("")
    }

    pub(super) fn apply_with_report(
        &self,
        text: &mut BoundedPreview,
        tools: &mut BoundedPreview,
        report_body: Option<&str>,
    ) -> Result<(), &'static str> {
        if self.non_object_block && self.part_type.as_deref() == Some("tool") {
            return Err("preview_non_object_block");
        }
        match self.part_type.as_deref() {
            Some("text") if !self.synthetic_truthy && !self.ignored_truthy => {
                if let Some(t) = self.text.as_deref() {
                    text.append(t);
                }
            }
            Some("tool") if self.is_subagent_name => {
                let prompt = self.input_prompt.as_deref().unwrap_or("");
                let result = if self.is_background_subagent() {
                    Cow::Borrowed(report_body.unwrap_or(""))
                } else {
                    self.foreground_result()
                };
                let formatted = format_subagent_preview(prompt, &result);
                if !formatted.is_empty() {
                    tools.append(&formatted);
                }
            }
            Some("tool") => {
                tools.append(self.name.as_deref().unwrap_or(""));
                if let Some(title) = self.state_title.as_deref() {
                    tools.append(title);
                }
                if let Some(output) = self.state_output.as_deref() {
                    tools.append(output);
                }
                for _ in 0..self.leading_empty_state_blocks {
                    if tools.utf16_len >= PREVIEW_UTF16_LIMIT || tools.buf.is_empty() {
                        break;
                    }
                    tools.append("");
                }
                for block in &self.state_texts {
                    tools.append(block);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct EnvelopePreview {
    pub(super) is_object: bool,
    pub(super) created: Option<u64>,
    pub(super) top_text: Option<String>,
    pub(super) top_summary: Option<String>,
    pub(super) top_command: Option<String>,
    pub(super) content_is_array: bool,
    pub(super) all_content_objects: bool,
    pub(super) parts: Vec<PartPreview>,
}

macro_rules! ignore_non_seq {
    ($ret:expr) => {
        ignore_scalars!($ret);
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok($ret)
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            drain_map(map)?;
            Ok($ret)
        }
    };
}

struct BoundedStrSeed {
    limit: usize,
    tool_name: bool,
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
        f.write_str("any json value")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(if self.tool_name { format_tool_name(v) } else { truncate_utf16(v, self.limit) }))
    }
    ignore_non_string_variants!(None);
}

struct ToolNameSeed;
impl<'de> DeserializeSeed<'de> for ToolNameSeed {
    type Value = Option<(String, bool)>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ToolNameSeed {
    type Value = Option<(String, bool)>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool name")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some((format_tool_name(v), is_subagent_tool_name(v))))
    }
    ignore_non_string_variants!(None);
}

struct ExactStrSeed;
impl<'de> DeserializeSeed<'de> for ExactStrSeed {
    type Value = Option<String>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ExactStrSeed {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(v.to_owned()))
    }
    ignore_non_string_variants!(None);
}

/// Evaluates JavaScript truthiness (`Boolean(v)`) while streaming any JSON value.
struct JsTruthySeed;
impl<'de> DeserializeSeed<'de> for JsTruthySeed {
    type Value = bool;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for JsTruthySeed {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any json value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(v)
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(v != 0)
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(v != 0)
    }
    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(v != 0.0 && !v.is_nan())
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(!v.is_empty())
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(false)
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(false)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(true)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        drain_map(map)?;
        Ok(true)
    }
}

struct StateOutputSeed;
impl<'de> DeserializeSeed<'de> for StateOutputSeed {
    type Value = Option<String>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for StateOutputSeed {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("state output")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(truncate_utf16(v, PREVIEW_UTF16_LIMIT)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut inner = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "output" {
                inner = map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: false })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(inner)
    }
    ignore_scalars!(None);
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        drain_seq(seq)?;
        Ok(None)
    }
}

struct BlockSeed;
impl<'de> DeserializeSeed<'de> for BlockSeed {
    type Value = (bool, Option<String>);
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for BlockSeed {
    type Value = (bool, Option<String>);
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool content block")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut is_text, mut text) = (false, None);
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "type" => is_text = map.next_value_seed(ExactStrSeed)?.as_deref() == Some("text"),
                "text" => {
                    text = map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: false })?
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok((true, if is_text { text } else { None }))
    }
    ignore_non_map_variants!((false, None));
}

struct StateContentSeed<'a> {
    out: &'a mut Vec<String>,
    leading_empty: &'a mut u16,
    non_object: &'a mut bool,
}
impl<'de> DeserializeSeed<'de> for StateContentSeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for StateContentSeed<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool state content")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut budget = PreviewBudget::default();
        while let Some((is_obj, text)) = seq.next_element_seed(BlockSeed)? {
            if !is_obj {
                *self.non_object = true;
            } else if let Some(t) = text {
                if budget.utf16_len == 0 && t.is_empty() {
                    if (*self.leading_empty as usize) < PREVIEW_UTF16_LIMIT / 2 {
                        *self.leading_empty += 1;
                    }
                } else if budget.take(&t) {
                    self.out.push(t);
                }
            }
        }
        Ok(())
    }
    ignore_non_seq!(());
}

struct PartStateSeed<'a>(&'a mut PartPreview);
impl<'de> DeserializeSeed<'de> for PartStateSeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for PartStateSeed<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("tool state")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        self.0.reset_state();
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "status" => {
                    self.0.state_status = map.next_value_seed(BoundedStrSeed { limit: 32, tool_name: false })?;
                }
                "error" => self.0.state_error = map.next_value_seed(StateErrorSeed)?,
                "input" => self.0.input_prompt = map.next_value_seed(StateInputPromptSeed)?,
                "metadata" => {
                    let (status, session_id) = map.next_value_seed(StateMetadataSeed)?;
                    self.0.meta_status = status;
                    self.0.meta_session_id = session_id;
                }
                "title" => {
                    self.0.state_title =
                        map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: false })?;
                }
                "output" => self.0.state_output = map.next_value_seed(StateOutputSeed)?,
                "content" => {
                    self.0.leading_empty_state_blocks = 0;
                    self.0.state_texts.clear();
                    self.0.non_object_block = false;
                    map.next_value_seed(StateContentSeed {
                        out: &mut self.0.state_texts,
                        leading_empty: &mut self.0.leading_empty_state_blocks,
                        non_object: &mut self.0.non_object_block,
                    })?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
    ignore_non_map_variants!(());
}

struct PartSeed {
    capture_id: bool,
}
impl<'de> DeserializeSeed<'de> for PartSeed {
    type Value = Option<PartPreview>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for PartSeed {
    type Value = Option<PartPreview>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("part object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut p = PartPreview::default();
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "type" => p.part_type = map.next_value_seed(ExactStrSeed)?,
                "id" if self.capture_id => p.part_id = map.next_value_seed(ExactStrSeed)?,
                "text" => {
                    p.text = map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: false })?
                }
                "synthetic" => p.synthetic_truthy = map.next_value_seed(JsTruthySeed)?,
                "ignored" => p.ignored_truthy = map.next_value_seed(JsTruthySeed)?,
                "name" => match map.next_value_seed(ToolNameSeed)? {
                    Some((formatted, is_subagent)) => {
                        p.name = Some(formatted);
                        p.is_subagent_name = is_subagent;
                    }
                    None => {
                        p.name = None;
                        p.is_subagent_name = false;
                    }
                },
                "time" => p.part_started = map.next_value_seed(PartTimeSeed)?,
                "state" => {
                    p.reset_state();
                    map.next_value_seed(PartStateSeed(&mut p))?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Some(p))
    }
    ignore_non_map_variants!(None);
}

#[derive(Default)]
pub(super) struct PartCollector {
    text_budget: PreviewBudget,
    tool_budget: PreviewBudget,
    leading_empty_text: usize,
    leading_empty_tool: usize,
    promptless_bg_subagents: usize,
    pub(super) parts: Vec<PartPreview>,
}

impl PartCollector {
    pub(super) fn push(&mut self, p: PartPreview) {
        match p.part_type.as_deref() {
            Some("text") if !p.synthetic_truthy && !p.ignored_truthy && !self.text_budget.exhausted() => {
                let Some(t) = p.text.as_deref() else {
                    return;
                };
                if self.text_budget.utf16_len == 0 && t.is_empty() {
                    if self.leading_empty_text < PREVIEW_UTF16_LIMIT / 2 {
                        self.leading_empty_text += 1;
                        self.parts.push(p);
                    }
                } else if self.text_budget.take(t) {
                    self.parts.push(p);
                }
            }
            Some("tool") if p.is_subagent_name && (p.non_object_block || !self.tool_budget.exhausted()) => {
                if p.non_object_block {
                    self.parts.push(p);
                    return;
                }
                if p.is_background_subagent() {
                    let reserved = format_subagent_prompt_reserved(p.input_prompt.as_deref().unwrap_or(""));
                    if !reserved.is_empty() {
                        if self.tool_budget.take(&reserved) {
                            self.parts.push(p);
                        }
                    } else if p.background_child().is_some() && self.promptless_bg_subagents < PREVIEW_UTF16_LIMIT / 2 {
                        self.promptless_bg_subagents += 1;
                        self.parts.push(p);
                    }
                } else {
                    let formatted =
                        format_subagent_preview(p.input_prompt.as_deref().unwrap_or(""), &p.foreground_result());
                    if !formatted.is_empty() && self.tool_budget.take(&formatted) {
                        self.parts.push(p);
                    }
                }
            }
            Some("tool") if p.non_object_block || !self.tool_budget.exhausted() => {
                if p.non_object_block {
                    self.parts.push(p);
                    return;
                }
                let mut keep = false;
                let name = p.name.as_deref().unwrap_or("");
                if self.tool_budget.utf16_len > 0 || !name.is_empty() {
                    keep |= self.tool_budget.take(name);
                }
                for s in [p.state_title.as_deref(), p.state_output.as_deref()].into_iter().flatten() {
                    if self.tool_budget.utf16_len > 0 || !s.is_empty() {
                        keep |= self.tool_budget.take(s);
                    }
                }
                for _ in 0..p.leading_empty_state_blocks {
                    if self.tool_budget.utf16_len == 0 || self.tool_budget.exhausted() {
                        break;
                    }
                    keep |= self.tool_budget.take("");
                }
                for b in &p.state_texts {
                    if self.tool_budget.utf16_len > 0 || !b.is_empty() {
                        keep |= self.tool_budget.take(b);
                    }
                }
                if keep {
                    self.parts.push(p);
                } else if self.tool_budget.utf16_len == 0 && self.leading_empty_tool < PREVIEW_UTF16_LIMIT / 2 {
                    self.leading_empty_tool += 1;
                    self.parts.push(p);
                }
            }
            _ => {}
        }
    }
}

struct ContentArraySeed<'a>(&'a mut EnvelopePreview);
impl<'de> DeserializeSeed<'de> for ContentArraySeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ContentArraySeed<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("message content")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        self.0.content_is_array = true;
        self.0.all_content_objects = true;
        self.0.parts.clear();
        let mut collector = PartCollector::default();
        while let Some(part) = seq.next_element_seed(PartSeed { capture_id: false })? {
            let Some(p) = part else {
                self.0.all_content_objects = false;
                continue;
            };
            collector.push(p);
        }
        self.0.parts = collector.parts;
        Ok(())
    }
    ignore_non_seq!(());
}

struct EnvelopeSeed;
impl<'de> DeserializeSeed<'de> for EnvelopeSeed {
    type Value = EnvelopePreview;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for EnvelopeSeed {
    type Value = EnvelopePreview;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("message envelope")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut env = EnvelopePreview { is_object: true, all_content_objects: true, ..Default::default() };
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "time" => env.created = map.next_value_seed(TimeCreatedSeed)?,
                "text" => {
                    env.top_text =
                        map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: false })?
                }
                "summary" => {
                    env.top_summary =
                        map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: false })?
                }
                "command" => {
                    env.top_command =
                        map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: false })?
                }
                "content" => {
                    env.content_is_array = false;
                    env.all_content_objects = true;
                    env.parts.clear();
                    map.next_value_seed(ContentArraySeed(&mut env))?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(env)
    }
    ignore_non_map_variants!(EnvelopePreview::default());
}

pub(super) fn parse_preview_envelope(raw: &str) -> Result<EnvelopePreview, ()> {
    // `JSON.parse`, which wrote these rows, accepts unpaired surrogates.
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    let env = EnvelopeSeed.deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(env)
}

pub(super) fn parse_preview_split_part(raw: &str) -> Result<Option<PartPreview>, ()> {
    // `JSON.parse`, which wrote these rows, accepts unpaired surrogates.
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    let part = PartSeed { capture_id: true }.deserialize(&mut de).map_err(|_| ())?;
    de.end().map_err(|_| ())?;
    Ok(part)
}
