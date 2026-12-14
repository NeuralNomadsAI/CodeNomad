//! Per-subscriber event queues bounded in bytes: a slow subscriber's backlog folds the
//! events that supersede or extend each other, then trades a workspace's native events
//! for the resynchronization the UI runs after an upstream reconnect, never silently.
use std::{
    borrow::Borrow,
    collections::{HashMap, HashSet, VecDeque},
    fmt,
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::shared::panic_guard::Lock;

/// Shared immutable SSE frame payload backed by `Arc<str>` so multi-subscriber fan-out
/// never clones the serialized JSON text per recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameText(Arc<str>);

impl FrameText {
    #[cfg(test)]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl From<Arc<str>> for FrameText {
    fn from(text: Arc<str>) -> Self {
        Self(text)
    }
}

impl From<String> for FrameText {
    fn from(text: String) -> Self {
        Self(Arc::from(text))
    }
}

impl Deref for FrameText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for FrameText {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl AsRef<[u8]> for FrameText {
    fn as_ref(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl Borrow<str> for FrameText {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for FrameText {
    fn eq(&self, other: &str) -> bool {
        &*self.0 == other
    }
}

impl PartialEq<&str> for FrameText {
    fn eq(&self, other: &&str) -> bool {
        &*self.0 == *other
    }
}

impl PartialEq<String> for FrameText {
    fn eq(&self, other: &String) -> bool {
        &*self.0 == other.as_str()
    }
}

impl fmt::Display for FrameText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Backlog one subscriber may hold, and all subscribers together.
const SUBSCRIBER_BYTES: usize = 4 << 20;
const RETAINED_BYTES: usize = 32 << 20;
const BACKLOG: &str = "Event backlog exceeded";
const FOLD_BYTES: usize = 64 << 10;
/// Folded file changes beyond this collapse to one whole-directory change each.
const CHANGES: usize = 256;

#[derive(Clone, Copy, PartialEq)]
enum Fold {
    /// Concatenate this string field of the native event's data (volatile deltas).
    Append(&'static str),
    /// The later event carries the whole state.
    Replace,
    /// Union of `workspace.filesChanged` changes.
    Changes,
}

pub struct Frame {
    text: Arc<str>,
    /// Workspace of a native (`instance.event`) frame: what a targeted resync re-reads.
    workspace: Option<String>,
    /// Ordering domain: frames fold only into the latest queued frame of their scope; a
    /// frame without one (status, lifecycle) is a barrier no later frame folds across.
    scope: Option<String>,
    fold: Option<(String, Fold)>,
}

impl Frame {
    fn new(value: &Value) -> Self {
        Self::new_with_text(value, None)
    }

    fn new_with_text(value: &Value, text: Option<String>) -> Self {
        let (workspace, scope, fold) = classify(value);
        let text = Arc::from(text.unwrap_or_else(|| value.to_string()));
        Frame { text, workspace, scope, fold }
    }

    fn new_instance_event(ws: &str, event: &Value, raw_event: Option<&str>) -> Self {
        let (workspace, scope, fold) = classify_instance_event(ws, event);
        let text = instance_event_text(ws, event, raw_event);
        Frame { text, workspace, scope, fold }
    }
}

fn instance_event_text(ws: &str, event: &Value, raw_event: Option<&str>) -> Arc<str> {
    const PREFIX: &str = r#"{"event":"#;
    const MID: &str = r#","instanceId":""#;
    const SUFFIX: &str = r#"","type":"instance.event"}"#;
    match raw_event {
        Some(raw) => {
            let mut out = String::with_capacity(PREFIX.len() + raw.len() + MID.len() + ws.len() + SUFFIX.len());
            out.push_str(PREFIX);
            out.push_str(raw);
            out.push_str(MID);
            out.push_str(ws);
            out.push_str(SUFFIX);
            Arc::from(out)
        }
        None => {
            let mut buf = Vec::with_capacity(PREFIX.len() + 128 + MID.len() + ws.len() + SUFFIX.len());
            buf.extend_from_slice(PREFIX.as_bytes());
            serde_json::to_writer(&mut buf, event).expect("serde_json::Value serialization cannot fail");
            buf.extend_from_slice(MID.as_bytes());
            buf.extend_from_slice(ws.as_bytes());
            buf.extend_from_slice(SUFFIX.as_bytes());
            let out = String::from_utf8(buf).expect("serde_json writes valid UTF-8");
            Arc::from(out)
        }
    }
}

fn classify_instance_event(ws: &str, event: &Value) -> (Option<String>, Option<String>, Option<(String, Fold)>) {
    let data = &event["data"];
    let native = event["type"].as_str().unwrap_or_default();
    let Some(session) = data["sessionID"].as_str() else {
        return (Some(ws.to_owned()), None, None);
    };
    let part = |k: &str| format!("{native}\0{}\0{}", data["assistantMessageID"], data[k]);
    let fold = match native {
        "session.text.delta" | "session.reasoning.delta" => Some((part("ordinal"), Fold::Append("delta"))),
        "session.tool.input.delta" => Some((part("id"), Fold::Append("delta"))),
        "session.compaction.delta" => Some((native.to_owned(), Fold::Append("text"))),
        "session.tool.progress" => Some((part("id"), Fold::Replace)),
        "session.usage.updated" => Some((native.to_owned(), Fold::Replace)),
        _ => None,
    };
    let fold = fold
        .filter(|(_, how)| event.get("durable").is_none() && !matches!(how, Fold::Append(f) if !data[*f].is_string()));
    (Some(ws.to_owned()), Some(format!("{ws}\0{session}")), fold)
}

fn classify(v: &Value) -> (Option<String>, Option<String>, Option<(String, Fold)>) {
    let ty = v["type"].as_str().unwrap_or_default();
    if ty == "instance.event" {
        let Some(ws) = v["instanceId"].as_str() else {
            return (None, None, None);
        };
        return classify_instance_event(ws, &v["event"]);
    }
    let key = match ty {
        "workspace.filesChanged" | "workspace.worktreesChanged" => format!("{ty}\0{}", v["workspaceId"]),
        "instance.dataChanged" => format!("{ty}\0{}", v["instanceId"]),
        "memory.changed" => ty.to_owned(),
        // Panel invalidations carry only the target identity, not a whole-owner snapshot.
        "storage.stateChanged" if matches!(v["owner"].as_str(), Some("panelScriptNotes" | "panelPluginData")) => {
            format!("{ty}\0{}\0{}", v["owner"], v["value"])
        }
        _ if ty.starts_with("storage.") => format!("{ty}\0{}", v["owner"]),
        _ => return (None, None, None),
    };
    let how = if ty == "workspace.filesChanged" { Fold::Changes } else { Fold::Replace };
    (None, Some(key.clone()), Some((key, how)))
}

enum FoldSource<'a> {
    Envelope(&'a Value),
    InstanceEvent(&'a Value),
}

impl<'a> FoldSource<'a> {
    fn append_delta(&self, field: &str) -> Option<&'a str> {
        match self {
            Self::Envelope(v) => v["event"]["data"][field].as_str(),
            Self::InstanceEvent(event) => event["data"][field].as_str(),
        }
    }

    fn changes(&self) -> Option<&'a Vec<Value>> {
        match self {
            Self::Envelope(v) => v["changes"].as_array(),
            Self::InstanceEvent(_) => None,
        }
    }
}

/// Exact byte length of `s` when serialized as JSON string content by `serde_json` (excluding quotes).
fn json_string_content_len(s: &str) -> usize {
    let mut len = s.len();
    for &b in s.as_bytes() {
        if b < 0x20 {
            len += match b {
                b'\x08' | b'\x0c' | b'\n' | b'\r' | b'\t' => 1,
                _ => 5,
            };
        } else if b == b'"' || b == b'\\' {
            len += 1;
        }
    }
    len
}

struct Item {
    frame: Arc<Frame>,
    /// This subscriber's fold of several frames, serialized when sent.
    folded: Option<Value>,
    bytes: usize,
    /// The resync of this workspace is delivered once this item is sent.
    settles: Option<String>,
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    bytes: usize,
    /// Absolute index of `items[0]`; `tails` holds absolute indices.
    base: u64,
    tails: HashMap<String, u64>,
    owed: HashSet<String>,
    closing: bool,
}

#[derive(Default)]
pub struct Sub {
    queue: Lock<Queue>,
    pub ready: Notify,
    reference_files: bool,
}

pub enum Next {
    Frame(FrameText),
    Empty,
    /// The backlog was replaced by a global resync: the stream ends once it is sent.
    Closed,
}

#[derive(Default)]
pub struct Hub {
    subs: Lock<Vec<Arc<Sub>>>,
    /// Latest `instance.eventStatus` per workspace, replayed to new subscribers and
    /// closing a resync, as the TS bus does.
    statuses: Lock<HashMap<String, (u64, Arc<Frame>)>>,
    retained: AtomicUsize,
    pub shutdown: CancellationToken,
}

impl Hub {
    #[cfg(test)]
    pub fn subscribe(&self) -> Arc<Sub> {
        self.subscribe_to(false)
    }
    pub fn subscribe_to(&self, reference_files: bool) -> Arc<Sub> {
        let sub = Arc::new(Sub { reference_files, ..Default::default() });
        let mut subs = self.subs.lock().unwrap();
        {
            let mut q = sub.queue.lock().unwrap();
            for (_, frame) in self.statuses.lock().unwrap().values() {
                q.push(Item::new(frame.clone()), &self.retained);
            }
        }
        subs.push(sub.clone());
        self.trim_shared(&subs);
        sub
    }

    pub fn unsubscribe(&self, sub: &Arc<Sub>) {
        self.subs.lock().unwrap().retain(|s| !Arc::ptr_eq(s, sub));
        let mut q = sub.queue.lock().unwrap();
        self.retained.fetch_sub(std::mem::take(&mut q.bytes), Relaxed);
        q.items.clear();
    }

    pub fn publish(&self, value: Value) {
        self.publish_frame(value, None);
    }

    pub fn publish_serialized(&self, value: Value, text: String) {
        self.publish_frame(value, Some(text));
    }

    /// Publishes an `instance.event` envelope without cloning `event`.
    /// When `raw_event` is `Some`, it must be valid, single-line trimmed JSON matching `event`.
    pub fn publish_instance_event(&self, workspace_id: Uuid, event: &Value, raw_event: Option<&str>) {
        if let Some(raw) = raw_event {
            debug_assert!(
                !raw.is_empty()
                    && !raw.as_bytes()[0].is_ascii_whitespace()
                    && !raw.as_bytes()[raw.len() - 1].is_ascii_whitespace()
                    && memchr::memchr2(b'\n', b'\r', raw.as_bytes()).is_none(),
                "raw_event must be valid single-line trimmed JSON matching event"
            );
        }
        let subs = self.subs.lock().unwrap();
        if subs.is_empty() {
            return;
        }
        let mut ws_buf = Uuid::encode_buffer();
        let ws = workspace_id.hyphenated().encode_lower(&mut ws_buf);
        let frame = Arc::new(Frame::new_instance_event(ws, event, raw_event));
        let preprojected = crate::sessions::user_files::is_projected_inbox(event);
        let projected = if subs.iter().any(|sub| sub.reference_files) {
            crate::sessions::user_files::projected_inbox_files(event).map(|files| {
                let mut projected_event = event.clone();
                projected_event["data"]["item"]["payload"]["files"] = files;
                Arc::new(Frame::new_instance_event(ws, &projected_event, None))
            })
        } else {
            None
        };
        self.deliver_to_subs(&subs, &frame, projected.as_ref(), preprojected, FoldSource::InstanceEvent(event));
    }

    fn publish_frame(&self, value: Value, text: Option<String>) {
        let status = value["type"] == "instance.eventStatus";
        let subs = self.subs.lock().unwrap();
        if !status && subs.is_empty() {
            return;
        }
        let frame = Arc::new(Frame::new_with_text(&value, text));
        let preprojected =
            value["type"] == "instance.event" && crate::sessions::user_files::is_projected_inbox(&value["event"]);
        let projected = if subs.iter().any(|sub| sub.reference_files) {
            crate::sessions::user_files::projected_event(&value).map(|value| Arc::new(Frame::new(&value)))
        } else {
            None
        };
        if status && let Some(id) = value["instanceId"].as_str() {
            let mut statuses = self.statuses.lock().unwrap();
            let reason = value["reason"].as_str().unwrap_or_default();
            if value["status"] == "disconnected" && matches!(reason, "workspace stopped" | "workspace error") {
                statuses.remove(id);
            } else {
                statuses.insert(id.to_owned(), (value["generation"].as_u64().unwrap_or(0), frame.clone()));
            }
        }
        self.deliver_to_subs(&subs, &frame, projected.as_ref(), preprojected, FoldSource::Envelope(&value));
    }

    fn deliver_to_subs(
        &self,
        subs: &[Arc<Sub>],
        frame: &Arc<Frame>,
        projected: Option<&Arc<Frame>>,
        preprojected: bool,
        source: FoldSource<'_>,
    ) {
        for sub in subs.iter() {
            let frame = if sub.reference_files { projected.unwrap_or(frame) } else { frame };
            let mut q = sub.queue.lock().unwrap();
            if q.closing {
                continue;
            }
            if preprojected && !sub.reference_files {
                if let Some(workspace) = frame.workspace.as_deref() {
                    q.resync(workspace, &self.statuses.lock().unwrap(), &self.retained);
                }
                q.closing = true;
                sub.ready.notify_one();
                continue;
            }
            if !q.fold(frame, &source, &self.retained) {
                q.push(Item::new(frame.clone()), &self.retained);
            }
            if q.over() {
                q.shed(&self.statuses.lock().unwrap(), &self.retained, false);
            }
            drop(q);
            sub.ready.notify_one();
        }
        self.trim_shared(subs);
    }

    fn trim_shared(&self, subs: &[Arc<Sub>]) {
        while self.retained.load(Relaxed) > RETAINED_BYTES {
            let worst = subs
                .iter()
                .filter_map(|sub| {
                    let q = sub.queue.lock().unwrap();
                    (!q.closing && q.bytes > 0).then_some((q.bytes, sub))
                })
                .max_by_key(|(bytes, _)| *bytes);
            let Some((_, sub)) = worst else { break };
            sub.queue.lock().unwrap().shed(&self.statuses.lock().unwrap(), &self.retained, true);
            sub.ready.notify_one();
        }
    }

    pub fn pop(&self, sub: &Sub) -> Next {
        let mut q = sub.queue.lock().unwrap();
        let Some(item) = q.items.pop_front() else { return if q.closing { Next::Closed } else { Next::Empty } };
        if let Some(scope) = &item.frame.scope
            && q.tails.get(scope) == Some(&q.base)
        {
            q.tails.remove(scope);
        }
        q.base += 1;
        q.bytes -= item.bytes;
        self.retained.fetch_sub(item.bytes, Relaxed);
        if let Some(ws) = &item.settles {
            q.owed.remove(ws);
        }
        if q.items.is_empty() {
            q.tails.clear();
        }
        Next::Frame(
            item.folded
                .map_or_else(|| FrameText::from(Arc::clone(&item.frame.text)), |v| FrameText::from(v.to_string())),
        )
    }
}

impl Item {
    fn new(frame: Arc<Frame>) -> Self {
        Item { bytes: frame.text.len(), frame, folded: None, settles: None }
    }
}

impl Queue {
    fn push(&mut self, item: Item, retained: &AtomicUsize) {
        let at = self.base + self.items.len() as u64;
        match &item.frame.scope {
            Some(scope) => _ = self.tails.insert(scope.clone(), at),
            None => self.tails.clear(),
        }
        self.bytes += item.bytes;
        retained.fetch_add(item.bytes, Relaxed);
        self.items.push_back(item);
    }

    /// Folds `frame` into the latest queued frame of its scope when that one has the same fold key.
    fn fold(&mut self, frame: &Arc<Frame>, source: &FoldSource<'_>, retained: &AtomicUsize) -> bool {
        let (Some(scope), Some((key, how))) = (&frame.scope, &frame.fold) else { return false };
        let Some(item) =
            self.tails.get(scope).and_then(|at| at.checked_sub(self.base)).and_then(|i| self.items.get_mut(i as usize))
        else {
            return false;
        };
        if item.frame.fold.as_ref().map(|f| &f.0) != Some(key) {
            return false;
        }
        let before = item.bytes;
        match *how {
            Fold::Replace => *item = Item::new(frame.clone()),
            Fold::Append(field) => {
                let Some(next) = source.append_delta(field) else { return false };
                if item.bytes + frame.text.len() > FOLD_BYTES {
                    return false;
                }
                let was_unfolded = item.folded.is_none();
                let folded =
                    item.folded.get_or_insert_with(|| serde_json::from_str(&item.frame.text).unwrap_or_default());
                let Some(Value::String(text)) =
                    folded.get_mut("event").and_then(|e| e.get_mut("data")).and_then(|d| d.get_mut(field))
                else {
                    return false;
                };
                text.push_str(next);
                if was_unfolded {
                    let bytes = item.frame.text.len() + folded.to_string().len();
                    if bytes > FOLD_BYTES {
                        item.folded = None;
                        return false;
                    }
                    item.bytes = bytes;
                } else {
                    item.bytes += json_string_content_len(next);
                }
            }
            Fold::Changes => {
                let Some(next) = source.changes() else { return false };
                let folded =
                    item.folded.get_or_insert_with(|| serde_json::from_str(&item.frame.text).unwrap_or_default());
                let Some(changes) = folded["changes"].as_array_mut() else { return false };
                for change in next {
                    if !changes.contains(change) {
                        changes.push(change.clone());
                    }
                }
                if changes.len() > CHANGES {
                    let mut dirs = Vec::<Value>::new();
                    for change in changes.iter() {
                        let whole = json!({"directory": change["directory"], "path": "."});
                        if !dirs.contains(&whole) {
                            dirs.push(whole);
                        }
                    }
                    *changes = dirs;
                }
                item.bytes = item.frame.text.len() + folded.to_string().len();
            }
        }
        self.bytes = self.bytes + item.bytes - before;
        retained.fetch_add(item.bytes, Relaxed);
        retained.fetch_sub(before, Relaxed);
        true
    }

    /// One legal large frame may pass even when it exceeds the subscriber's backlog limit.
    fn over(&self) -> bool {
        self.bytes > SUBSCRIBER_BYTES
            && self.bytes - self.items.iter().map(|i| i.bytes).max().unwrap_or(0) > SUBSCRIBER_BYTES
    }

    /// Drops the native frames of the workspace holding the most bytes, owing it a resync,
    /// until the backlog fits; what still overflows is replaced by a global resync.
    fn shed(&mut self, statuses: &HashMap<String, (u64, Arc<Frame>)>, retained: &AtomicUsize, shared: bool) {
        self.tails.clear();
        while self.over() || (shared && retained.load(Relaxed) > RETAINED_BYTES) {
            let mut native = HashMap::<&str, usize>::new();
            for item in &self.items {
                if let Some(ws) = &item.frame.workspace {
                    *native.entry(ws).or_default() += item.bytes;
                }
            }
            let Some(ws) = native.into_iter().max_by_key(|(_, bytes)| *bytes).map(|(ws, _)| ws.to_owned()) else {
                break;
            };
            let mut freed = 0;
            self.items.retain(|i| {
                let keep = i.frame.workspace.as_ref() != Some(&ws);
                if !keep {
                    freed += i.bytes;
                }
                keep
            });
            self.bytes -= freed;
            retained.fetch_sub(freed, Relaxed);
            self.resync(&ws, statuses, retained);
        }
        if self.over() || (shared && retained.load(Relaxed) > RETAINED_BYTES) {
            retained.fetch_sub(std::mem::take(&mut self.bytes), Relaxed);
            self.items.clear();
            self.owed.clear();
            for ws in statuses.keys() {
                self.resync(ws, statuses, retained);
            }
            self.closing = true;
        }
    }

    /// `error` then the workspace's current status: the UI's `ConnectionResyncGate`
    /// re-reads this workspace once it is connected.
    fn resync(&mut self, ws: &str, statuses: &HashMap<String, (u64, Arc<Frame>)>, retained: &AtomicUsize) {
        if !self.owed.insert(ws.to_owned()) {
            return;
        }
        let status = statuses.get(ws);
        let error = json!({"type":"instance.eventStatus","instanceId":ws,"status":"error",
            "generation":status.map_or(0, |s| s.0),"reason":BACKLOG});
        let settles = |frame| Item { settles: Some(ws.to_owned()), ..Item::new(frame) };
        match status {
            Some((_, current)) => {
                self.push(Item::new(Arc::new(Frame::new(&error))), retained);
                self.push(settles(current.clone()), retained);
            }
            None => self.push(settles(Arc::new(Frame::new(&error))), retained),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "11111111-1111-1111-1111-111111111111";
    fn native(ws: &str, event: Value) -> Value {
        json!({"type":"instance.event","instanceId":ws,"event":event})
    }
    fn delta(session: &str, ordinal: u32, text: &str) -> Value {
        native(
            WS,
            json!({"type":"session.text.delta","data":{"sessionID":session,"assistantMessageID":"msg_1","ordinal":ordinal,"delta":text}}),
        )
    }
    fn status(status: &str) -> Value {
        json!({"type":"instance.eventStatus","instanceId":WS,"status":status,"generation":3})
    }
    fn drain(hub: &Hub, sub: &Sub) -> Vec<Value> {
        let mut out = vec![];
        while let Next::Frame(text) = hub.pop(sub) {
            out.push(serde_json::from_str(&text).unwrap());
        }
        out
    }
    fn text(events: &[Value], session: &str) -> String {
        events
            .iter()
            .filter(|e| e["event"]["data"]["sessionID"] == session)
            .filter_map(|e| e["event"]["data"]["delta"].as_str())
            .collect()
    }

    fn pending_changes(owner: &str, values: &[Value]) -> Vec<Value> {
        let hub = Hub::default();
        let sub = hub.subscribe();
        for value in values {
            hub.publish(json!({"type":"storage.stateChanged","owner":owner,"value":value}));
        }
        drain(&hub, &sub).into_iter().map(|mut frame| frame["value"].take()).collect()
    }

    #[test]
    fn regression_events_notes_reach_both_packages() {
        let notes = [json!({"id":"panel.a"}), json!({"id":"panel.b"}), json!({"id":"panel.a"})];
        assert_eq!(pending_changes("panelScriptNotes", &notes), notes[..2]);
    }

    #[test]
    fn regression_events_plugin_changes_reach_both_plugins() {
        let changes = [json!({"pluginId":"a","scope":"global"}), json!({"pluginId":"b","scope":"global"})];
        assert_eq!(pending_changes("panelPluginData", &changes), changes);
    }

    #[test]
    fn regression_events_plugin_changes_reach_both_scopes() {
        let changes = [json!({"pluginId":"a","scope":"global"}), json!({"pluginId":"a","scope":"session"})];
        assert_eq!(pending_changes("panelPluginData", &changes), changes);
    }

    #[test]
    fn regression_events_whole_owner_snapshots_still_supersede() {
        let snapshots = [json!({"n":1}), json!({"n":2})];
        assert_eq!(pending_changes("ui", &snapshots), snapshots[1..]);
    }

    #[test]
    fn regression_events_first_fold_respects_retained_item_limit() {
        let hub = Hub::default();
        let sub = hub.subscribe();
        let first = "a".repeat(40 << 10);
        let last = "b".repeat(1 << 10);
        hub.publish(delta("ses_a", 0, &first));
        hub.publish(delta("ses_a", 0, &last));
        let sizes: Vec<_> = sub.queue.lock().unwrap().items.iter().map(|item| item.bytes).collect();
        assert_eq!(text(&drain(&hub, &sub), "ses_a"), first + &last);
        assert_eq!(hub.retained.load(Relaxed), 0);
        assert!(sizes.iter().all(|&n| n <= FOLD_BYTES), "retained item sizes {sizes:?}, limit {FOLD_BYTES}");
    }

    #[test]
    fn a_reading_subscriber_receives_every_frame_unchanged() {
        let hub = Hub::default();
        let sub = hub.subscribe();
        for i in 0..3 {
            hub.publish(delta("ses_a", 0, &i.to_string()));
            assert_eq!(drain(&hub, &sub), [delta("ses_a", 0, &i.to_string())]);
        }
    }

    #[test]
    fn a_large_inbox_attachment_projects_only_for_reference_subscribers() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let hub = Hub::default();
        let legacy = hub.subscribe();
        let references = hub.subscribe_to(true);
        let data = STANDARD.encode(vec![17; 255 * 1024]);
        let event = native(
            WS,
            json!({"type":"session.inbox.enqueued","data":{
                "sessionID":"ses_a","inboxID":"msg_seen","item":{"type":"user","payload":{
                    "files":[{"name":"example.bin","mime":"application/octet-stream","data":data}]
                }}
            }}),
        );
        hub.publish(event.clone());
        hub.publish(delta("ses_a", 1, "follow-up"));
        let raw = drain(&hub, &legacy);
        assert_eq!(&raw[0], &event);
        assert!(raw[0].to_string().len() > 256 * 1024);
        let projected = drain(&hub, &references);
        let file = &projected[0]["event"]["data"]["item"]["payload"]["files"][0];
        assert_eq!(file["source"]["type"], "deferred");
        assert!(file.get("data").is_none());
        assert!(projected[0].to_string().len() < 1024);
        assert_eq!(projected[1], delta("ses_a", 1, "follow-up"));
    }

    #[test]
    fn a_slow_subscriber_folds_deltas_without_crossing_other_events_of_the_session() {
        let hub = Hub::default();
        let (slow, fast) = (hub.subscribe(), hub.subscribe());
        let ended = native(
            WS,
            json!({"type":"session.text.ended","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"text":"abcd"}}),
        );
        let mut sent = vec![];
        for event in [
            delta("ses_a", 0, "a"),
            delta("ses_b", 0, "x"),
            delta("ses_a", 0, "b"),
            delta("ses_a", 1, "c"),
            ended,
            delta("ses_a", 0, "d"),
        ] {
            hub.publish(event.clone());
            sent.push(event);
            assert_eq!(drain(&hub, &fast), [sent.last().unwrap().clone()]);
        }
        let got = drain(&hub, &slow);
        assert_eq!(got.len(), 5, "only a then b fold: another ordinal and the end are barriers");
        assert_eq!(got[0]["event"]["data"]["delta"], "ab");
        assert_eq!(got[2]["event"]["data"]["ordinal"], 1);
        assert_eq!(got[3]["event"]["type"], "session.text.ended");
        assert_eq!(text(&got, "ses_a"), text(&sent, "ses_a"), "no delta lost or doubled");
        assert_eq!(text(&got, "ses_b"), "x");
    }

    #[test]
    fn state_events_keep_only_the_latest_and_statuses_are_never_folded() {
        let hub = Hub::default();
        let sub = hub.subscribe();
        let usage = |n: u32| native(WS, json!({"type":"session.usage.updated","data":{"sessionID":"ses_a","cost":n}}));
        let stored = |n: u32| json!({"type":"storage.configChanged","owner":"ui","value":{"n":n}});
        for event in [usage(1), stored(1), usage(2), stored(2), status("error"), status("connected"), stored(3)] {
            hub.publish(event);
        }
        let got = drain(&hub, &sub);
        let types: Vec<_> = got.iter().map(|e| e["status"].as_str().unwrap_or(e["type"].as_str().unwrap())).collect();
        assert_eq!(types, ["instance.event", "storage.configChanged", "error", "connected", "storage.configChanged"]);
        assert_eq!(got[0]["event"]["data"]["cost"], 2);
        assert_eq!(got[1]["value"]["n"], 2, "a status is a barrier");
    }

    #[test]
    fn file_changes_fold_into_a_union_then_whole_directories() {
        let hub = Hub::default();
        let sub = hub.subscribe();
        let files = |paths: Vec<String>| {
            json!({"type":"workspace.filesChanged","workspaceId":WS,
            "changes": paths.into_iter().map(|p| json!({"directory":"/w","path":p})).collect::<Vec<_>>()})
        };
        hub.publish(files(vec!["a".into(), "b".into()]));
        hub.publish(files(vec!["b".into(), "c".into()]));
        assert_eq!(drain(&hub, &sub)[0]["changes"].as_array().unwrap().len(), 3);
        hub.publish(files(vec!["a".into()]));
        hub.publish(files((0..=CHANGES).map(|i| i.to_string()).collect()));
        assert_eq!(drain(&hub, &sub), [files(vec![".".into()])]);
    }

    #[test]
    fn overflow_trades_the_heaviest_workspace_for_a_targeted_resync() {
        let hub = Hub::default();
        let other = "22222222-2222-2222-2222-222222222222";
        hub.publish(status("connected"));
        let sub = hub.subscribe();
        let big = "x".repeat(64 << 10);
        let started = |ws: &str, i: u32| {
            native(ws, json!({"type":"session.text.started","data":{"sessionID":"ses_a","n":i,"pad":big}}))
        };
        hub.publish(native(other, json!({"type":"session.text.started","data":{"sessionID":"ses_b"}})));
        for i in 0..(SUBSCRIBER_BYTES / big.len() as usize + 8) as u32 {
            hub.publish(started(WS, i));
        }
        hub.publish(json!({"type":"memory.changed"}));
        let got = drain(&hub, &sub);
        let summary: Vec<_> =
            got.iter().map(|e| e["status"].as_str().or(e["instanceId"].as_str()).unwrap_or("-")).collect();
        let tail = summary.iter().position(|s| *s == "error").expect("a resync is owed");
        assert_eq!(&summary[..2], ["connected", other], "the replayed status and the other workspace stay");
        assert_eq!(summary[tail + 1], "connected", "error then the current status");
        assert_eq!(got[tail]["reason"], BACKLOG);
        assert_eq!(summary.iter().filter(|s| **s == "error").count(), 1, "one resync per workspace while owed");
        assert!(
            summary[tail + 2..].iter().all(|s| *s == WS || *s == "-"),
            "later frames of the workspace follow the resync"
        );
        assert!(got.iter().map(|e| e.to_string().len()).sum::<usize>() <= SUBSCRIBER_BYTES + (big.len() + 512) * 2);
        assert_eq!(hub.retained.load(Relaxed), 0, "sent frames release the shared budget");
    }

    #[test]
    fn untargetable_overflow_resyncs_every_workspace_and_closes() {
        let hub = Hub::default();
        hub.publish(status("connected"));
        let sub = hub.subscribe();
        drain(&hub, &sub);
        let big = "y".repeat(256 << 10);
        for i in 0..(SUBSCRIBER_BYTES / big.len() + 4) {
            hub.publish(json!({"type":"workspace.created","workspace":{"id":i,"pad":big}}));
        }
        hub.publish(json!({"type":"memory.changed"}));
        let got = drain(&hub, &sub);
        assert_eq!(
            got,
            [
                json!({"type":"instance.eventStatus","instanceId":WS,"status":"error","generation":3,"reason":BACKLOG}),
                status("connected")
            ]
        );
        assert!(matches!(hub.pop(&sub), Next::Closed));
        hub.unsubscribe(&sub);
        assert_eq!(hub.retained.load(Relaxed), 0);
    }

    #[test]
    fn statuses_replay_to_new_subscribers_until_the_workspace_stops() {
        let hub = Hub::default();
        hub.publish(status("connecting"));
        hub.publish(status("connected"));
        assert_eq!(drain(&hub, &hub.subscribe()), [status("connected")]);
        hub.publish(json!({"type":"instance.eventStatus","instanceId":WS,"status":"disconnected","generation":3,"reason":"workspace stopped"}));
        assert!(drain(&hub, &hub.subscribe()).is_empty());
    }

    #[test]
    fn shared_budget_recovers_the_slowest_queues_without_dropping_the_fast_stream() {
        let hub = Hub::default();
        hub.publish(status("connected"));
        let mut slow = Vec::new();
        for _ in 0..16 {
            slow.push(hub.subscribe());
        }
        let fast = hub.subscribe();
        assert_eq!(drain(&hub, &fast), [status("connected")]);
        let pad = "x".repeat(256 << 10);
        for i in 0..16 {
            let frame = native(WS, json!({"type":"session.text.started","data":{"sessionID":"ses_a","n":i,"pad":pad}}));
            hub.publish(frame.clone());
            assert!(hub.retained.load(Relaxed) <= RETAINED_BYTES);
            assert_eq!(drain(&hub, &fast), [frame]);
        }
        assert!(slow.iter().any(|s| drain(&hub, s).iter().any(|v| v["reason"] == BACKLOG)));
    }

    #[test]
    fn json_string_content_len_matches_serde_json_exactly() {
        for byte in 0u8..=0x7f {
            let s = String::from(byte as char);
            let encoded = serde_json::to_string(&s).unwrap();
            assert_eq!(json_string_content_len(&s), encoded.len() - 2, "byte 0x{byte:02x}");
        }
        for sample in ["", "plain ascii", "line1\nline2\r\t\"\\/\x00\x08\x0c\x1f", "café ☃️ 🚀 日本語"] {
            let encoded = serde_json::to_string(sample).unwrap();
            assert_eq!(json_string_content_len(sample), encoded.len() - 2, "sample {sample:?}");
        }
    }

    #[test]
    fn instance_event_raw_frame_matches_envelope_and_shares_arc_across_subscribers() {
        let hub = Hub::default();
        let (sub_a, sub_b) = (hub.subscribe(), hub.subscribe());
        let ws_id = Uuid::parse_str(WS).unwrap();
        let event = json!({
            "type": "session.text.delta",
            "data": {"sessionID": "ses_a", "assistantMessageID": "msg_1", "ordinal": 0, "delta": "hello\n\"world\""}
        });
        let raw = event.to_string();
        let expected_wire = json!({"type": "instance.event", "instanceId": ws_id, "event": &event}).to_string();

        hub.publish_instance_event(ws_id, &event, Some(&raw));
        let Next::Frame(frame_a) = hub.pop(&sub_a) else { panic!("expected frame for sub_a") };
        let Next::Frame(frame_b) = hub.pop(&sub_b) else { panic!("expected frame for sub_b") };
        assert_eq!(&*frame_a, expected_wire);
        assert!(frame_a.ptr_eq(&frame_b), "subscribers must share the same Arc<str> allocation");

        hub.publish_instance_event(ws_id, &event, None);
        let Next::Frame(no_raw) = hub.pop(&sub_a) else { panic!("expected frame without raw") };
        assert_eq!(&*no_raw, expected_wire);
        let _ = hub.pop(&sub_b);
        assert_eq!(hub.retained.load(Relaxed), 0);
    }

    #[test]
    fn fold_burst_500_deltas_tracks_exact_bytes_and_timing() {
        const DELTAS: usize = 500;
        const ROUNDS: usize = 5;
        let ws_id = Uuid::parse_str(WS).unwrap();
        let payload = "token-abcdefghijklmnopqrstuvwxyz0123456789\n\"\\\t\x07é";
        let events: Vec<Value> = (0..DELTAS).map(|_| delta("ses_a", 0, payload)).collect();
        let raw_events: Vec<(Value, String)> = (0..DELTAS)
            .map(|_| {
                let ev = json!({"type":"session.text.delta","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"delta":payload}});
                let raw = ev.to_string();
                (ev, raw)
            })
            .collect();

        let started = std::time::Instant::now();
        let mut last_bytes = 0usize;
        let mut last_folded_len = 0usize;
        for _ in 0..ROUNDS {
            let hub = Hub::default();
            let sub = hub.subscribe();
            for event in &events {
                hub.publish(event.clone());
            }
            {
                let q = sub.queue.lock().unwrap();
                assert_eq!(q.items.len(), 1, "all 500 deltas should fold into one item");
                last_bytes = q.items[0].bytes;
                last_folded_len = q.items[0].folded.as_ref().unwrap().to_string().len();
                assert_eq!(last_bytes, q.items[0].frame.text.len() + last_folded_len);
                assert_eq!(hub.retained.load(Relaxed), last_bytes);
            }
            let got = drain(&hub, &sub);
            assert_eq!(got.len(), 1);
            assert_eq!(got[0]["event"]["data"]["delta"].as_str().unwrap(), payload.repeat(DELTAS));
            assert_eq!(hub.retained.load(Relaxed), 0);
        }
        let elapsed_publish = started.elapsed();

        let started_raw = std::time::Instant::now();
        for _ in 0..ROUNDS {
            let hub = Hub::default();
            let sub = hub.subscribe();
            for (ev, raw) in &raw_events {
                hub.publish_instance_event(ws_id, ev, Some(raw));
            }
            {
                let q = sub.queue.lock().unwrap();
                assert_eq!(q.items.len(), 1);
                let folded_len = q.items[0].folded.as_ref().unwrap().to_string().len();
                assert_eq!(q.items[0].bytes, q.items[0].frame.text.len() + folded_len);
                assert_eq!(hub.retained.load(Relaxed), q.items[0].bytes);
            }
            let got = drain(&hub, &sub);
            assert_eq!(got.len(), 1);
            assert_eq!(got[0]["event"]["data"]["delta"].as_str().unwrap(), payload.repeat(DELTAS));
            assert_eq!(hub.retained.load(Relaxed), 0);
        }
        let elapsed_raw = started_raw.elapsed();

        // Verify FOLD_BYTES budget still splits folded items once the 64 KiB cap is reached.
        let hub = Hub::default();
        let sub = hub.subscribe();
        let chunk = "a".repeat(2048);
        let count = 40;
        for _ in 0..count {
            let ev = json!({"type":"session.text.delta","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"delta":chunk}});
            let raw = ev.to_string();
            hub.publish_instance_event(ws_id, &ev, Some(&raw));
        }
        {
            let q = sub.queue.lock().unwrap();
            assert!(q.items.len() >= 2, "FOLD_BYTES cap must split oversized folded sequences");
            assert!(q.items.iter().all(|item| item.bytes <= FOLD_BYTES));
        }
        let split = drain(&hub, &sub);
        assert_eq!(text(&split, "ses_a"), chunk.repeat(count));
        assert_eq!(hub.retained.load(Relaxed), 0);

        // Verify exact byte accounting even when the first folded frame came from non-canonical spaced JSON.
        let spaced_raw = r#"{ "type" : "session.text.delta" , "data" : { "sessionID" : "ses_a" , "assistantMessageID" : "msg_1" , "ordinal" : 0 , "delta" : "first" } }"#;
        let spaced_ev: Value = serde_json::from_str(spaced_raw).unwrap();
        let next_ev = json!({"type":"session.text.delta","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"delta":"-second\n"}});
        let next_raw = next_ev.to_string();
        hub.publish_instance_event(ws_id, &spaced_ev, Some(spaced_raw));
        hub.publish_instance_event(ws_id, &next_ev, Some(&next_raw));
        hub.publish_instance_event(ws_id, &next_ev, Some(&next_raw));
        {
            let q = sub.queue.lock().unwrap();
            assert_eq!(q.items.len(), 1);
            let actual_folded_len = q.items[0].folded.as_ref().unwrap().to_string().len();
            assert_eq!(q.items[0].bytes, q.items[0].frame.text.len() + actual_folded_len);
            assert_eq!(hub.retained.load(Relaxed), q.items[0].bytes);
        }
        assert_eq!(text(&drain(&hub, &sub), "ses_a"), "first-second\n-second\n");
        assert_eq!(hub.retained.load(Relaxed), 0);

        eprintln!(
            "hub fold burst: publish {ROUNDS}x{DELTAS} total={:.2}ms avg_per_500={:.2}ms | raw_instance_event total={:.2}ms avg_per_500={:.2}ms | item_bytes={last_bytes} folded_len={last_folded_len}",
            elapsed_publish.as_secs_f64() * 1000.0,
            elapsed_publish.as_secs_f64() * 1000.0 / ROUNDS as f64,
            elapsed_raw.as_secs_f64() * 1000.0,
            elapsed_raw.as_secs_f64() * 1000.0 / ROUNDS as f64,
        );
    }
}
