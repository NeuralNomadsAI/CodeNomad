//! Streaming serde visitors for `outlinePreview` that extract only bounded 4,096-UTF-16-unit
//! prose and tool excerpts without allocating large tool inputs or attachments.
use super::parse_fields::{drain_map, drain_seq, ignore_non_map_variants, ignore_non_string_variants, ignore_scalars};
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

fn truncate_utf16(value: &str, max_units: usize) -> String {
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
struct PreviewBudget {
    utf16_len: usize,
    tail_kept: bool,
}

impl PreviewBudget {
    /// Mirrors `BoundedPreview::append` UTF-16 counting (including `\n\n` separators and
    /// dropping a surrogate that would straddle `PREVIEW_UTF16_LIMIT`). Once the zero-prefix
    /// count reaches `PREVIEW_UTF16_LIMIT`, keeps at most one trailing item so a non-empty
    /// prefix that landed on `PREVIEW_UTF16_LIMIT - 1` still receives its final `\n`.
    fn take(&mut self, value: &str) -> bool {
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

    fn exhausted(&self) -> bool {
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
    state_title: Option<String>,
    state_output: Option<String>,
    leading_empty_state_blocks: u16,
    state_texts: Vec<String>,
    non_object_block: bool,
}

impl PartPreview {
    fn reset_state(&mut self) {
        self.state_title = None;
        self.state_output = None;
        self.leading_empty_state_blocks = 0;
        self.state_texts.clear();
        self.non_object_block = false;
    }

    pub(super) fn apply(&self, text: &mut BoundedPreview, tools: &mut BoundedPreview) -> Result<(), &'static str> {
        if self.non_object_block && self.part_type.as_deref() == Some("tool") {
            return Err("preview_non_object_block");
        }
        match self.part_type.as_deref() {
            Some("text") if !self.synthetic_truthy && !self.ignored_truthy => {
                if let Some(t) = self.text.as_deref() {
                    text.append(t);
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
                "name" => {
                    p.name = map.next_value_seed(BoundedStrSeed { limit: PREVIEW_UTF16_LIMIT, tool_name: true })?
                }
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
        let mut text_budget = PreviewBudget::default();
        let mut tool_budget = PreviewBudget::default();
        let (mut leading_empty_text, mut leading_empty_tool) = (0usize, 0usize);
        while let Some(part) = seq.next_element_seed(PartSeed { capture_id: false })? {
            let Some(p) = part else {
                self.0.all_content_objects = false;
                continue;
            };
            match p.part_type.as_deref() {
                Some("text") if !p.synthetic_truthy && !p.ignored_truthy && !text_budget.exhausted() => {
                    let Some(t) = p.text.as_deref() else {
                        continue;
                    };
                    if text_budget.utf16_len == 0 && t.is_empty() {
                        if leading_empty_text < PREVIEW_UTF16_LIMIT / 2 {
                            leading_empty_text += 1;
                            self.0.parts.push(p);
                        }
                    } else if text_budget.take(t) {
                        self.0.parts.push(p);
                    }
                }
                Some("tool") if p.non_object_block || !tool_budget.exhausted() => {
                    if p.non_object_block {
                        self.0.parts.push(p);
                        continue;
                    }
                    let mut keep = false;
                    let name = p.name.as_deref().unwrap_or("");
                    if tool_budget.utf16_len > 0 || !name.is_empty() {
                        keep |= tool_budget.take(name);
                    }
                    for s in [p.state_title.as_deref(), p.state_output.as_deref()].into_iter().flatten() {
                        if tool_budget.utf16_len > 0 || !s.is_empty() {
                            keep |= tool_budget.take(s);
                        }
                    }
                    for _ in 0..p.leading_empty_state_blocks {
                        if tool_budget.utf16_len == 0 || tool_budget.exhausted() {
                            break;
                        }
                        keep |= tool_budget.take("");
                    }
                    for b in &p.state_texts {
                        if tool_budget.utf16_len > 0 || !b.is_empty() {
                            keep |= tool_budget.take(b);
                        }
                    }
                    if keep {
                        self.0.parts.push(p);
                    } else if tool_budget.utf16_len == 0 && leading_empty_tool < PREVIEW_UTF16_LIMIT / 2 {
                        leading_empty_tool += 1;
                        self.0.parts.push(p);
                    }
                }
                _ => {}
            }
        }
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

#[cfg(test)]
mod tests {
    use super::{BoundedPreview, PREVIEW_UTF16_LIMIT, PreviewBudget, truncate_utf16};

    #[test]
    fn bounded_preview_and_truncate_respect_ascii_and_utf16_limits() {
        let exact = "a".repeat(PREVIEW_UTF16_LIMIT);
        let over = "a".repeat(PREVIEW_UTF16_LIMIT + 10);
        let ascii_then_emoji = format!("{exact}😀");
        let straddles = format!("{}😀", "a".repeat(PREVIEW_UTF16_LIMIT - 1));
        assert_eq!(truncate_utf16(&exact, PREVIEW_UTF16_LIMIT), exact);
        assert_eq!(truncate_utf16(&over, PREVIEW_UTF16_LIMIT), exact);
        assert_eq!(truncate_utf16(&ascii_then_emoji, PREVIEW_UTF16_LIMIT), exact);
        assert_eq!(truncate_utf16(&straddles, PREVIEW_UTF16_LIMIT), "a".repeat(PREVIEW_UTF16_LIMIT - 1));

        let mut preview = BoundedPreview::default();
        preview.append(&straddles);
        assert_eq!(preview.utf16_len, PREVIEW_UTF16_LIMIT - 1);
        assert_eq!(preview.buf, "a".repeat(PREVIEW_UTF16_LIMIT - 1));
        preview.append("x");
        assert_eq!(preview.utf16_len, PREVIEW_UTF16_LIMIT);
        assert!(preview.buf.ends_with('\n') && !preview.buf.ends_with("\n\n"));

        let mut emoji_after = BoundedPreview::default();
        emoji_after.append(&ascii_then_emoji);
        assert_eq!(emoji_after.buf, exact);
        assert_eq!(emoji_after.utf16_len, PREVIEW_UTF16_LIMIT);
    }

    #[test]
    fn preview_budget_matches_separator_emoji_and_tail_kept() {
        let mut budget = PreviewBudget::default();
        assert!(!budget.take(""));
        assert!(budget.take(&format!("{}😀", "a".repeat(PREVIEW_UTF16_LIMIT - 1))));
        assert_eq!(budget.utf16_len, PREVIEW_UTF16_LIMIT - 1);
        assert!(!budget.exhausted());
        assert!(budget.take("x"));
        assert_eq!(budget.utf16_len, PREVIEW_UTF16_LIMIT);
        assert!(!budget.exhausted());
        assert!(budget.take("y"));
        assert!(budget.exhausted());
        assert!(!budget.take("z"));
    }
}
