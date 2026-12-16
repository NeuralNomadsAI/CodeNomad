use crate::{
    Message,
    agent_permissions::truncate_utf8,
    content::{Part, Text, TextProvenance},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc};
pub type Row = Arc<Message>;
pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
pub const MAX_ROWS: usize = 2048;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MESSAGE_BYTES: usize = 16 * 1024 * 1024;
pub const WINDOW_BYTES: usize = 24 * 1024 * 1024;
pub(crate) const MAX_TOOL_TEXT_BYTES: usize = 32 * 1024 * 1024;
const MAX_SHELL_BODY_BYTES: usize = 32 * 1024;

/// How many leading messages (session order) a staged undo at `boundary` leaves visible: those
/// before the boundary message when it is loaded, whatever their IDs (earlier prompts may carry
/// random IDs), else those before the first message whose ID sorts at or after it.
pub fn before_revert<T>(messages: &[T], boundary: &str, id: impl Fn(&T) -> &str) -> usize {
    messages
        .iter()
        .position(|message| id(message) == boundary)
        .or_else(|| messages.iter().position(|message| id(message) >= boundary))
        .unwrap_or(messages.len())
}

#[derive(Clone, Debug)]
pub struct Page {
    pub rows: Vec<Row>,
    pub older: Option<Value>,
    pub newer: Option<Value>,
    pub running: bool,
    pub user_file_references: bool,
}

pub fn retained_bytes(rows: &[Row]) -> usize {
    rows.iter().fold(0usize, |total, row| {
        total.saturating_add(
            size_of::<Message>()
                + row.id.len()
                + row.role.len()
                + row.body.len()
                + crate::content::bytes(&row.parts)
                + crate::content::tool_text_bytes(&row.parts)
                + crate::content::media_bytes(&row.parts),
        )
    })
}
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
fn decode_message_parts(v: &Value, parts: Vec<crate::content::Part>) -> Result<Message> {
    let id = v["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or("invalid message id")?;
    let role = v["type"].as_str().ok_or("missing message type")?;
    let body = match role {
        "user" => v["text"].as_str().ok_or("invalid native user text")?.into(),
        "system" => v["text"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| crate::content::text_body(&parts)),
        "compaction" => v["summary"]
            .as_str()
            .or_else(|| v["error"]["message"].as_str())
            .unwrap_or_default()
            .into(),
        "shell" => {
            let command = v["command"].as_str().unwrap_or_default();
            let output = v["output"]["output"]
                .as_str()
                .or_else(|| v["output"].as_str())
                .unwrap_or_default();
            let mut body = match (command.is_empty(), output.is_empty()) {
                (false, false) => {
                    let cmd_limit = MAX_SHELL_BODY_BYTES.saturating_sub(3);
                    let prefix = format!("$ {}\n", truncate_utf8(command, cmd_limit).0);
                    let remaining = MAX_SHELL_BODY_BYTES.saturating_sub(prefix.len());
                    format!("{prefix}{}", truncate_utf8(output, remaining).0)
                }
                (true, false) => truncate_utf8(output, MAX_SHELL_BODY_BYTES).0.into(),
                (false, true) => truncate_utf8(command, MAX_SHELL_BODY_BYTES).0.into(),
                (true, true) => String::new(),
            };
            body.shrink_to_fit();
            body
        }
        _ => crate::content::text_body(&parts),
    };
    Ok(Message {
        id: id.into(),
        role: role.into(),
        completed: role == "user"
            || !v["time"]["completed"].is_null()
            || (role == "shell" && v["status"].as_str().is_some_and(|s| s != "running")),
        body,
        usage: (role == "assistant")
            .then(|| crate::content::Usage::decode(v))
            .flatten(),
        parts,
    })
}
pub fn decode_message(v: &Value) -> Result<Message> {
    let parts = crate::content::decode(v)?;
    decode_message_parts(v, parts)
}
fn decode_window_message(v: &Value) -> Result<Message> {
    let mut row = match decode_message(v) {
        Ok(message) => message,
        Err(error) if error.is::<ResidentLimit>() => {
            let parts = crate::content::decode_bounded(v, MAX_BYTES)?;
            decode_message_parts(v, parts)?
        }
        Err(error) => return Err(error),
    };
    if matches!(
        row.role.as_str(),
        "system" | "synthetic" | "compaction" | "idle"
    ) {
        row.parts.extend(crate::content::notice_gap(v));
    }
    Ok(row)
}
fn cursor_fits(v: &Value) -> bool {
    struct Cap(usize);
    impl std::io::Write for Cap {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(buf.len())
                .ok_or(std::io::ErrorKind::FileTooLarge)?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Cap(4096), v).is_ok()
}

pub(crate) fn cursor(v: &Value, kind: &str) -> Result<Option<Value>> {
    if v.is_null() {
        return Ok(None);
    }
    if v["kind"] != kind || !v["messageID"].as_str().is_some_and(valid_id) || !cursor_fits(v) {
        return Err("invalid history cursor".into());
    }
    Ok(Some(v.clone()))
}
#[derive(Debug)]
pub(crate) struct AnchorMissing;
impl std::fmt::Display for AnchorMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("history anchor missing")
    }
}
impl std::error::Error for AnchorMissing {}

#[derive(Debug)]
pub(crate) struct HistoryUnavailable;
impl std::fmt::Display for HistoryUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("history unavailable or anchor changed")
    }
}
impl std::error::Error for HistoryUnavailable {}

pub fn decode(v: Value) -> Result<Page> {
    decode_target(v, &Value::Null)
}

pub(crate) fn decode_target(v: Value, target: &Value) -> Result<Page> {
    if v["status"] == "blocked" && v["reason"] == "anchor_missing" {
        return Err(AnchorMissing.into());
    }
    if v["status"] == "blocked" && v["reason"] == "unavailable" {
        return Err(HistoryUnavailable.into());
    }
    if v["status"] != "window" {
        return Err("history unavailable or anchor changed".into());
    }
    let mut v = v;
    let native = v["messages"]
        .as_array_mut()
        .filter(|rows| rows.len() <= 200)
        .ok_or("invalid history window")?;
    let mut window_bytes = 0;
    let mut seen_ids = HashSet::with_capacity(native.len());
    for row in native.iter_mut() {
        let bytes = stored_size(row)?;
        window_bytes += bytes;
        if bytes > MESSAGE_BYTES || window_bytes > WINDOW_BYTES {
            return Err("native history window exceeds its bound".into());
        }
        let id = row["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid message id")?;
        if !seen_ids.insert(id.to_owned()) {
            return Err("duplicate native row".into());
        }
    }
    let mut rows = native
        .iter()
        .map(|value| decode_window_message(value).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    let mut running = false;
    for row in native {
        if row["type"] == "assistant" {
            running = row["time"]["completed"].is_null();
        }
        if row["type"] == "idle" {
            running = false;
        }
    }
    let mut newer = cursor(&v["newer"], "after")?;
    if v["latest"].as_bool() != Some(newer.is_none()) {
        return Err("inconsistent latest marker".into());
    }
    let mut older = cursor(&v["older"], "before")?;
    // The wire window has a fixed size. Keep a smaller contiguous reader window
    // around the requested row; a single large native row must remain readable.
    if !rows.is_empty() {
        let anchor = target["messageID"]
            .as_str()
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .unwrap_or_else(|| match target["kind"].as_str() {
                Some("oldest" | "after") => 0,
                _ => rows.len() - 1,
            });
        let bias_older = !matches!(target["kind"].as_str(), Some("oldest" | "after"));
        let (start, end) = trim_window(&rows, anchor, bias_older, &target["kind"]);
        if end < rows.len() {
            newer = Some(serde_json::json!({"kind":"after","messageID":rows[end - 1].id}));
        }
        if start > 0 {
            older = Some(serde_json::json!({"kind":"before","messageID":rows[start].id}));
        }
        rows.truncate(end);
        rows.drain(..start);
        bound_window_rows(&mut rows);
    }
    check(&rows)?;
    Ok(Page {
        rows,
        older,
        newer,
        running,
        user_file_references: v["userFiles"] == crate::attachments::USER_FILES_REFERENCE,
    })
}

/// Decodes a descending native `GET /api/session/:id/message?limit=N&order=desc` tail response
/// into chronological ascending rows plus whether older history exists behind the tail.
pub(crate) fn decode_tail_messages(mut v: Value, limit: usize) -> Result<(Vec<Row>, bool)> {
    let native = v["data"]
        .as_array_mut()
        .filter(|rows| rows.len() <= limit)
        .ok_or("invalid message tail")?;
    let mut window_bytes = 0usize;
    let mut seen_ids = HashSet::with_capacity(native.len());
    for row in native.iter_mut() {
        let bytes = stored_size(row)?;
        window_bytes += bytes;
        if bytes > MESSAGE_BYTES || window_bytes > WINDOW_BYTES {
            return Err("native message tail exceeds its bound".into());
        }
        let id = row["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid message id")?;
        if !seen_ids.insert(id.to_owned()) {
            return Err("duplicate native row".into());
        }
    }
    let mut rows: Vec<Row> = native
        .iter()
        .rev()
        .map(|value| decode_window_message(value).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    let mut has_older = v["cursor"]["next"]
        .as_str()
        .is_some_and(|cursor| !cursor.is_empty());
    if !rows.is_empty() {
        let (start, end) = trim_window(&rows, rows.len() - 1, true, &serde_json::json!("latest"));
        if start > 0 {
            has_older = true;
        }
        rows.truncate(end);
        rows.drain(..start);
        bound_window_rows(&mut rows);
    }
    check(&rows)?;
    Ok((rows, has_older))
}

fn trim_window(rows: &[Row], anchor: usize, bias_older: bool, kind: &Value) -> (usize, usize) {
    let (mut start, mut end) = (anchor, anchor + 1);
    // A continuation retains its overlap anchor and makes progress.
    start -= usize::from(kind == "before" && start > 0);
    end += usize::from(kind == "after" && end < rows.len());
    let mut left_resident = MAX_BYTES.saturating_sub(resident_bytes(&rows[start..end]));
    let mut left_reasoning = MAX_BYTES.saturating_sub(reasoning_bytes(&rows[start..end]));
    let mut left_attachments = WINDOW_BYTES.saturating_sub(attachment_bytes(&rows[start..end]));
    let mut left_media = WINDOW_BYTES.saturating_sub(media_bytes(&rows[start..end]));
    let mut left_tool_text = MAX_TOOL_TEXT_BYTES.saturating_sub(tool_text_bytes(&rows[start..end]));
    loop {
        let previous = (start, end);
        for take_older in [bias_older, !bias_older] {
            if end - start >= MAX_ROWS {
                break;
            }
            let index = if take_older {
                start.checked_sub(1)
            } else {
                (end < rows.len()).then_some(end)
            };
            if let Some(index) = index {
                let row = &rows[index];
                let resident = row_resident_bytes(row);
                let reasoning = crate::content::reasoning_bytes(&row.parts);
                let attachments = crate::content::attachment_bytes(&row.parts);
                let media = crate::content::media_bytes(&row.parts);
                let tool_text = crate::content::tool_text_bytes(&row.parts);
                if resident <= left_resident
                    && reasoning <= left_reasoning
                    && attachments <= left_attachments
                    && media <= left_media
                    && tool_text <= left_tool_text
                {
                    left_resident -= resident;
                    left_reasoning -= reasoning;
                    left_attachments -= attachments;
                    left_media -= media;
                    left_tool_text -= tool_text;
                    if take_older {
                        start -= 1;
                    } else {
                        end += 1;
                    }
                }
            }
        }
        if previous == (start, end) {
            return previous;
        }
    }
}

fn bound_window_rows(rows: &mut [Row]) {
    if resident_bytes(rows) <= MAX_BYTES || rows.is_empty() {
        return;
    }
    // Water-fill: rows that already fit within their fair share keep their full size,
    // so zero-cost rows (e.g. `idle`) never shrink an oversized anchor.
    let sizes: Vec<usize> = rows.iter().map(|r| row_resident_bytes(r)).collect();
    let mut remaining = MAX_BYTES;
    let mut pending: Vec<usize> = (0..rows.len()).collect();
    let mut caps = vec![0usize; rows.len()];
    while !pending.is_empty() {
        let share = remaining / pending.len();
        let (small, large): (Vec<usize>, Vec<usize>) =
            pending.into_iter().partition(|&i| sizes[i] <= share);
        if small.is_empty() {
            let extra = remaining % large.len();
            for (pos, idx) in large.into_iter().enumerate() {
                caps[idx] = share + usize::from(pos < extra);
            }
            break;
        }
        for idx in small {
            caps[idx] = sizes[idx];
            remaining -= sizes[idx];
        }
        pending = large;
    }
    for (i, row) in rows.iter_mut().enumerate() {
        if sizes[i] > caps[i] {
            *row = Arc::new(bound_message(row, caps[i]));
        }
    }
}

impl Message {
    /// Session shell commands are user inputs. Assistant tool calls stay in their step.
    pub fn starts_usage_turn(&self) -> bool {
        matches!(self.role.as_str(), "user" | "shell")
    }

    pub fn truncated_user_digest(&self) -> Option<[u8; 32]> {
        match self.parts.last() {
            Some(Part::Text(text)) => text.user_digest,
            _ => None,
        }
    }
}

fn bound_message(row: &Message, budget: usize) -> Message {
    if row_resident_bytes(row) <= budget {
        return row.clone();
    }
    let mut out = row.clone();
    let derives_body = !matches!(
        out.role.as_str(),
        "user" | "system" | "compaction" | "shell"
    );
    let max_parts = budget / size_of::<Part>();
    out.parts.truncate(max_parts);
    if out.role == "user"
        && out.body.len() > budget.saturating_sub(std::mem::size_of_val(out.parts.as_slice()))
    {
        // Charge the truncation marker to this row's share, just like the attachment slots.
        out.parts.truncate(max_parts.saturating_sub(1));
        out.parts.push(Part::Text(Text {
            user_digest: Some(Sha256::digest(out.body.as_bytes()).into()),
            bounded: true,
            ..Text::new(None, String::new(), TextProvenance::Partial)
        }));
    }
    let parts_overhead = std::mem::size_of_val(out.parts.as_slice());
    let mut remaining = budget.saturating_sub(parts_overhead);
    if let Some(Part::PriorUsage(p)) = out.parts.last_mut() {
        if p.gap_bytes() > remaining {
            p.prior_gap = None;
        }
        remaining -= p.gap_bytes();
    }
    if !derives_body {
        let end = out.body.floor_char_boundary(out.body.len().min(remaining));
        out.body.truncate(end);
        if out.role == "user" {
            out.body.shrink_to_fit();
        }
        remaining = remaining.saturating_sub(out.body.len());
    }
    let mut text_parts = 0usize;
    let mut bounded_parts = Vec::with_capacity(out.parts.len());
    for part in out.parts {
        match part {
            crate::content::Part::Text(mut text) => {
                if derives_body {
                    let sep = usize::from(text_parts > 0);
                    if remaining < sep {
                        continue;
                    }
                    let max_text = (remaining - sep) / 2;
                    if text.text.len() > max_text {
                        let end = text.text.floor_char_boundary(max_text);
                        text.text.truncate(end);
                    }
                    remaining -= text.text.len() * 2 + sep;
                    text_parts += 1;
                } else {
                    if text.text.len() > remaining {
                        let end = text.text.floor_char_boundary(remaining);
                        text.text.truncate(end);
                    }
                    remaining -= text.text.len();
                }
                bounded_parts.push(crate::content::Part::Text(text));
            }
            crate::content::Part::Tool(tool) => {
                if tool.resident_bytes() <= remaining {
                    remaining -= tool.resident_bytes();
                    bounded_parts.push(crate::content::Part::Tool(tool));
                } else if tool.min_resident_bytes() <= remaining {
                    let trimmed = tool.with_resident_budget(remaining);
                    remaining = remaining.saturating_sub(trimmed.resident_bytes());
                    bounded_parts.push(crate::content::Part::Tool(Arc::new(trimmed)));
                }
            }
            crate::content::Part::System(mut ctx) => {
                if ctx.description.len() > remaining {
                    let end = ctx.description.floor_char_boundary(remaining);
                    ctx.description.truncate(end);
                }
                remaining -= ctx.description.len();
                bounded_parts.push(crate::content::Part::System(ctx));
            }
            crate::content::Part::Shell(shell) => {
                if shell.resident_bytes() <= remaining {
                    remaining -= shell.resident_bytes();
                    bounded_parts.push(crate::content::Part::Shell(shell));
                } else if shell.min_resident_bytes() <= remaining {
                    let trimmed = shell.with_resident_budget(remaining);
                    remaining = remaining.saturating_sub(trimmed.resident_bytes());
                    bounded_parts.push(crate::content::Part::Shell(Arc::new(trimmed)));
                }
            }
            other => bounded_parts.push(other),
        }
    }
    out.parts = bounded_parts;
    if derives_body {
        out.body = crate::content::text_body(&out.parts);
    }
    out
}

#[derive(Debug)]
pub(crate) struct ResidentLimit;
impl std::fmt::Display for ResidentLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("resident history limit reached")
    }
}
impl std::error::Error for ResidentLimit {}

#[derive(Debug)]
pub(crate) struct ReasoningLimit;
impl std::fmt::Display for ReasoningLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("resident reasoning exceeds its bound")
    }
}
impl std::error::Error for ReasoningLimit {}

pub(crate) fn row_resident_bytes(r: &Message) -> usize {
    let b = crate::content::part_bytes(&r.parts);
    r.body
        .len()
        .saturating_add(b.bytes)
        .saturating_sub(b.attachment)
        .saturating_sub(b.reasoning)
}

fn resident_bytes(rows: &[Row]) -> usize {
    rows.iter().map(|row| row_resident_bytes(row)).sum()
}

fn reasoning_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::reasoning_bytes(&row.parts))
        .sum()
}

fn attachment_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::attachment_bytes(&row.parts))
        .sum()
}

fn media_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::media_bytes(&row.parts))
        .sum()
}

fn tool_text_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::tool_text_bytes(&row.parts))
        .sum()
}
fn stored_size(row: &mut Value) -> Result<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let fields = row.as_object_mut().ok_or("invalid native history row")?;
    // Source counts the stored projection before adding the database row's identity.
    let id = fields.remove("id");
    let kind = fields.remove("type");
    let mut count = Count(0);
    serde_json::to_writer(&mut count, fields)?;
    fields.extend(id.map(|id| ("id".into(), id)));
    fields.extend(kind.map(|kind| ("type".into(), kind)));
    Ok(count.0)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowTotals {
    pub(crate) resident: usize,
    pub(crate) reasoning: usize,
    pub(crate) attachments: usize,
    pub(crate) media: usize,
    pub(crate) tool_text: usize,
}

impl RowTotals {
    pub(crate) fn of_row(row: &Message) -> Self {
        let b = crate::content::part_bytes(&row.parts);
        Self {
            resident: row
                .body
                .len()
                .saturating_add(b.bytes)
                .saturating_sub(b.attachment)
                .saturating_sub(b.reasoning),
            reasoning: b.reasoning,
            attachments: b.attachment,
            media: b.media,
            tool_text: b.tool_text,
        }
    }

    pub(crate) fn of_rows(rows: &[Row]) -> Self {
        let mut totals = Self::default();
        for row in rows {
            totals.add_assign(Self::of_row(row));
        }
        totals
    }

    pub(crate) fn add(self, other: Self) -> Self {
        Self {
            resident: self.resident.saturating_add(other.resident),
            reasoning: self.reasoning.saturating_add(other.reasoning),
            attachments: self.attachments.saturating_add(other.attachments),
            media: self.media.saturating_add(other.media),
            tool_text: self.tool_text.saturating_add(other.tool_text),
        }
    }

    pub(crate) fn add_assign(&mut self, other: Self) {
        *self = self.add(other);
    }

    pub(crate) fn within_limits(&self) -> Result<()> {
        if self.resident > MAX_BYTES {
            return Err(ResidentLimit.into());
        }
        if self.reasoning > WINDOW_BYTES {
            return Err(ReasoningLimit.into());
        }
        if self.attachments > WINDOW_BYTES {
            return Err("resident attachments exceed their bound".into());
        }
        if self.media > WINDOW_BYTES {
            return Err("resident image references exceed their bound".into());
        }
        if self.tool_text > MAX_TOOL_TEXT_BYTES {
            return Err("resident tool text limit reached".into());
        }
        Ok(())
    }
}

pub fn check(rows: &[Row]) -> Result<()> {
    if rows.len() > MAX_ROWS {
        return Err(ResidentLimit.into());
    }
    RowTotals::of_rows(rows).within_limits()?;
    let mut ids = HashSet::with_capacity(rows.len());
    if rows.iter().any(|row| !ids.insert(&row.id)) {
        return Err("duplicate native row".into());
    }
    Ok(())
}
/// The server's ordered overlap is the continuity proof; IDs never determine ordering.
pub fn join(left: &[Row], right: &[Row]) -> Result<Vec<Row>> {
    if left.is_empty() {
        check(right)?;
        return Ok(right.to_vec());
    }
    if right.is_empty() {
        check(left)?;
        return Ok(left.to_vec());
    }
    let overlap = overlap(left, right)?;
    let prefix = left.len() - overlap;
    let mut rows = left[..prefix].to_vec();
    rows.extend_from_slice(right);
    // A page-head total includes the retained prefix. Walk that prefix locally
    // so omissions still apply, keeping only the intervening filtered work.
    reconcile_usage(left, &mut rows, prefix);
    check(&rows)?;
    Ok(rows)
}

fn reconcile_usage(left: &[Row], rows: &mut [Row], prefix: usize) {
    let relevant = |r: &Row| r.role == "assistant" || r.starts_usage_turn();
    let previous = left[..prefix].iter().rfind(|r| relevant(r));
    let offset = rows[prefix..].iter().position(relevant);
    let index = offset.map_or(rows.len() - 1, |i| prefix + i);
    let row = &mut rows[index];
    if row.starts_usage_turn() {
        return;
    }
    if let Some(old) = left.get(index) {
        if row.role == "assistant" && old.role == "assistant" {
            reconcile_shared_usage(old, row, previous.is_some_and(|r| r.role == "assistant"));
        }
        return;
    }
    let Some(previous) = previous else {
        return;
    };
    let Some((after, usage)) = row.projection().and_then(|p| p.prior_gap.as_ref()) else {
        return;
    };
    let cursor = left.last().unwrap();
    let gap = if after.as_ref() == previous.id {
        *usage
    } else if after.as_ref() == cursor.id
        && let Some((start, carry)) = cursor.projection().and_then(|p| p.prior_gap.as_ref())
        && start.as_ref() == previous.id
    {
        carry.plus(*usage)
    } else {
        return;
    };
    let assistant = row.role == "assistant";
    if let Some(Part::PriorUsage(p)) = Arc::make_mut(row).parts.last_mut() {
        if assistant {
            p.prior = gap;
            p.has_prior = true;
            p.prior_turn_complete = false;
            p.prior_gap = None;
        } else {
            // A whole continuation page can consist of notices.
            p.prior_gap = Some((previous.id.as_str().into(), gap));
        }
    }
}

// Only the first shared assistant can have a different predecessor on the
// two pages. Preserve the interval, never the older fragments or their markers.
fn reconcile_shared_usage(old: &Row, row: &mut Row, retained_assistant: bool) {
    let left = old.projection().filter(|p| p.has_prior);
    let right = row.projection();
    let use_left = match right.filter(|p| p.has_prior) {
        None => left.is_some(),
        Some(p) => {
            p.prior_turn_complete
                && retained_assistant
                && !left.is_some_and(|p| p.prior_turn_complete)
        }
    };
    if !use_left {
        return;
    }
    let mut metadata = right.cloned().unwrap_or_default();
    metadata.prior = left.map(|p| p.prior).unwrap_or_default();
    metadata.has_prior = left.is_some();
    metadata.prior_turn_complete = left.is_some_and(|p| p.prior_turn_complete);
    metadata.prior_gap = None;
    let parts = &mut Arc::make_mut(row).parts;
    if let Some(Part::PriorUsage(p)) = parts.last_mut() {
        *p = metadata;
    } else {
        parts.push(Part::PriorUsage(metadata));
    }
}

fn overlap(left: &[Row], right: &[Row]) -> Result<usize> {
    (1..=left.len().min(right.len()))
        .rev()
        .find(|&n| {
            left[left.len() - n..]
                .iter()
                .zip(&right[..n])
                .all(|(a, b)| a.id == b.id)
        })
        .ok_or_else(|| "history windows lost their overlap".into())
}

pub(crate) fn edge_page(
    page: &Page,
    shown: &[Row],
    edge: crate::transport::HistoryEdge,
) -> Result<()> {
    use crate::transport::HistoryEdge;
    check(&page.rows)?;
    let anchor = match edge {
        HistoryEdge::Oldest if page.older.is_some() => {
            return Err("oldest history has an older cursor".into());
        }
        HistoryEdge::Oldest => return Ok(()),
        HistoryEdge::Before => shown.first(),
        HistoryEdge::After => shown.last(),
    };
    if !shown.is_empty()
        && !page.rows.is_empty()
        && !page
            .rows
            .iter()
            .any(|row| anchor.is_some_and(|anchor| anchor.id == row.id))
    {
        return Err("history windows lost their overlap".into());
    }
    Ok(())
}

/// True when every row present in both snapshots keeps the same relative order.
pub fn order_consistent(left: &[Row], right: &[Row]) -> bool {
    let mut positions = std::collections::HashMap::with_capacity(left.len());
    for (index, row) in left.iter().enumerate() {
        positions.insert(row.id.as_str(), index);
    }
    let mut previous = None;
    for row in right {
        if let Some(&index) = positions.get(row.id.as_str()) {
            if previous.is_some_and(|prior| index <= prior) {
                return false;
            }
            previous = Some(index);
        }
    }
    true
}

#[cfg(test)]
#[test]
fn reasoning_heavy_windows_keep_the_tail_and_restore_the_requested_anchor() {
    use serde_json::json;
    let text = "R".repeat(90 * 1024);
    let rows: Vec<_> = (0..100)
        .map(|i| {
            json!({
                "id":format!("step-{i}"), "type":"assistant", "time":{"completed":i},
                "content":[{"type":"reasoning","text":text},{"type":"text","text":"Reply"}]
            })
        })
        .collect();
    let payload = json!({"status":"window","latest":true,"messages":rows});
    let latest = decode_target(payload.clone(), &json!({"kind":"latest"})).unwrap();
    assert_eq!(latest.rows.last().unwrap().id, "step-99");
    assert!(latest.older.is_some() && latest.newer.is_none());
    assert!(reasoning_bytes(&latest.rows) <= MAX_BYTES && latest.rows.len() < 100);
    let anchored = decode_target(payload, &json!({"kind":"around","messageID":"step-50"})).unwrap();
    let saved = anchored
        .rows
        .iter()
        .find(|row| row.id == "step-50")
        .unwrap();
    assert!(matches!(&saved.parts[0], crate::content::Part::Reasoning(part) if part.text == text));
    assert!(anchored.older.is_some() && anchored.newer.is_some());
    assert!(reasoning_bytes(&anchored.rows) <= MAX_BYTES);
}

#[cfg(test)]
#[test]
fn shell_messages_decode_into_structured_shell_parts_and_preserve_hidden_rows() {
    use crate::content::Part;
    use serde_json::json;

    let payload = json!({
        "status": "window",
        "latest": true,
        "messages": [
            {
                "id": "shell-running",
                "type": "shell",
                "shellID": "shl_running",
                "command": "sleep 30",
                "status": "running",
                "time": { "created": 1000 }
            },
            {
                "id": "shell-success",
                "type": "shell",
                "shellID": "shl_success",
                "command": "echo SHELL_MODE_OK",
                "status": "exited",
                "exit": 0,
                "output": { "output": "SHELL_MODE_OK\n", "cursor": 14, "size": 14, "truncated": false },
                "time": { "created": 2000, "completed": 2200 }
            },
            {
                "id": "shell-failed",
                "type": "shell",
                "shellID": "shl_failed",
                "command": "grep missing /tmp/x",
                "status": "exited",
                "exit": 2,
                "output": { "output": "grep: /tmp/x: No such file\n" },
                "time": { "created": 3000, "completed": 3400 }
            },
            {
                "id": "shell-killed",
                "type": "shell",
                "command": "long-task",
                "status": "killed",
                "time": { "created": 4000, "completed": 4100 }
            },
            {
                "id": "shell-timeout",
                "type": "shell",
                "command": "hang",
                "status": "timeout",
                "output": { "output": "partial\n" },
                "time": { "created": 5000, "completed": 6000 }
            },
            { "id": "hid-syn", "type": "synthetic", "text": "internal notice" },
            { "id": "hid-idle", "type": "idle" },
            { "id": "hid-skill", "type": "skill", "text": "skill payload" }
        ]
    });

    let page = decode_target(payload, &json!({"kind": "latest"})).unwrap();
    assert_eq!(page.rows.len(), 8);

    let running = &page.rows[0];
    assert_eq!(running.role, "shell");
    assert!(!running.completed);
    let [Part::Shell(shell)] = running.parts.as_slice() else {
        panic!("expected Part::Shell on running shell row");
    };
    assert_eq!(shell.command, "sleep 30");
    assert_eq!(shell.status, "running");
    assert_eq!(shell.exit, None);
    assert_eq!(shell.output, None);
    assert_eq!(shell.created, Some(1000));
    assert_eq!(shell.completed, None);
    let running_tool = shell.as_tool(&running.id, None);
    assert_eq!(running_tool.name, "shell");
    assert_eq!(running_tool.status, "running");
    assert_eq!(running_tool.part_index, None);
    assert_eq!(running_tool.input, json!({"command": "sleep 30"}));
    assert_eq!(running_tool.metadata, json!({}));

    let success = &page.rows[1];
    assert!(success.completed);
    let [Part::Shell(shell)] = success.parts.as_slice() else {
        panic!("expected Part::Shell on succeeded shell row");
    };
    assert_eq!(shell.exit, Some(0));
    assert_eq!(shell.output.as_deref(), Some("SHELL_MODE_OK\n"));
    let ok_tool = shell.as_tool(&success.id, None);
    assert_eq!(ok_tool.status, "completed");
    assert_eq!(ok_tool.output, "SHELL_MODE_OK\n");
    assert_eq!(ok_tool.metadata["output"], "SHELL_MODE_OK\n");
    assert_eq!(ok_tool.started, Some(2000));
    assert_eq!(ok_tool.ended, Some(2200));

    let failed = &page.rows[2];
    assert!(failed.completed);
    let [Part::Shell(shell)] = failed.parts.as_slice() else {
        panic!("expected Part::Shell on failed shell row");
    };
    assert_eq!(shell.exit, Some(2));
    let err_tool = shell.as_tool(&failed.id, Some("Command exited with code 2".into()));
    assert_eq!(err_tool.status, "error");
    assert_eq!(err_tool.error, "Command exited with code 2");
    assert_eq!(err_tool.output, "");
    assert_eq!(err_tool.metadata["output"], "grep: /tmp/x: No such file\n");

    let killed = &page.rows[3];
    assert!(killed.completed);
    assert!(matches!(killed.parts.as_slice(), [Part::Shell(s)] if s.status == "killed"));

    let timed_out = &page.rows[4];
    assert!(timed_out.completed);
    assert!(matches!(
        timed_out.parts.as_slice(),
        [Part::Shell(s)] if s.status == "timeout" && s.output.as_deref() == Some("partial\n")
    ));

    // Normal hidden rows never decode into Part::Shell.
    for row in &page.rows[5..] {
        assert!(
            !row.parts.iter().any(|p| matches!(p, Part::Shell(_))),
            "non-shell row {} must not decode Part::Shell",
            row.role
        );
    }

    // Bounding a shell row preserves its body and truncates Part::Shell cleanly within budget.
    let bounded = bound_message(success, 512);
    assert_eq!(bounded.role, "shell");
    assert!(!bounded.body.is_empty());
    assert!(row_resident_bytes(&bounded) <= 512);
}
