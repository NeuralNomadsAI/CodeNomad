use super::{Backend, Project, Session, bounded};
use crate::{Phase, State, files::test_http::Http};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod after_a_turn;
mod cold_progressive;
mod kept_page;
mod live_return;
mod picture_return;
mod reading_position;
mod reattach_fields;
mod reattach_selection;
mod reconnect;
mod record_after_rebind;
mod reopen;
mod saved_after_reconnect;
mod selection;
mod send_from_older_page;
mod stale_restore;
mod undone_place;
mod warm_disk_and_prefetch;
mod warm_preview;
mod writes;

/// Hang guard for one fixture settle loop (matches `files::test_http::FIXTURE_DEADLINE`).
/// Settling finishes in milliseconds locally, but loaded shared CI builders can exceed 20 s
/// while still making progress.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
struct Gates {
    placement: Arc<Mutex<Option<codenomad_client::Receiver<()>>>>,
    window: Arc<Mutex<Option<codenomad_client::Receiver<()>>>>,
    fast_tail: Arc<Mutex<Option<codenomad_client::Receiver<()>>>>,
    deleted: Arc<Mutex<std::collections::HashSet<String>>>,
    moved: Arc<Mutex<std::collections::HashSet<String>>>,
    /// The conversations now in another worktree of the folder.
    relocated: Arc<Mutex<std::collections::HashSet<String>>>,
    reverted: Arc<Mutex<std::collections::HashMap<String, String>>>,
    events: Arc<Mutex<Vec<(&'static str, Instant)>>>,
    /// The history comes in pages: the last twelve messages, or those around an anchor.
    paged: Arc<std::sync::atomic::AtomicBool>,
    /// The preferences show `read` tool blocks open.
    reads_open: Arc<std::sync::atomic::AtomicBool>,
    /// The history around an anchor cannot be read.
    unreadable_around: Arc<std::sync::atomic::AtomicBool>,
    /// The answer of a conversation still being written.
    reply: live_return::Reply,
    /// Messages of new turns, as (conversation, row).
    turns: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    /// This workspace's history can never be read.
    blocked: Arc<std::sync::atomic::AtomicBool>,
    /// The window around a place reaches the latest message.
    around_to_end: Arc<std::sync::atomic::AtomicBool>,
    /// The server was replaced: it lists no folder and opens one under a new ID.
    restarted: Arc<std::sync::atomic::AtomicBool>,
    /// ses-warm asks one question.
    question: Arc<std::sync::atomic::AtomicBool>,
    /// The server is gone: nothing answers, and the open event stream ends.
    down: Arc<std::sync::atomic::AtomicBool>,
    /// The server dies before it answers a send.
    dead: Arc<std::sync::atomic::AtomicBool>,
    /// Another installation answers.
    another: Arc<std::sync::atomic::AtomicBool>,
    /// ses-warm asks one permission.
    permission: Arc<std::sync::atomic::AtomicBool>,
    /// Someone closed the project: the same server lists no folder.
    closed: Arc<std::sync::atomic::AtomicBool>,
    /// The renames and deletions it received, by request line.
    changes: Arc<Mutex<Vec<String>>>,
    /// The host gives up bringing a server back.
    gone: Arc<std::sync::atomic::AtomicBool>,
    /// The server refuses the sign-in of what would change a conversation.
    refusing: Arc<std::sync::atomic::AtomicBool>,
    /// The conversations the server lists.
    listed: Arc<Mutex<Vec<&'static str>>>,
    /// Holds the folder a replaced server is asked to open again.
    opening: Arc<Mutex<Option<codenomad_client::Receiver<()>>>>,
    /// A reply whose text changed since, or, with none, that left.
    edited: Arc<Mutex<Option<(&'static str, Option<&'static str>)>>>,
    /// An undo already committed: the history ends before this message, the record says nothing.
    committed: Arc<Mutex<Option<String>>>,
    /// How many reads of a session record, a placement aside, fail.
    refused_records: Arc<std::sync::atomic::AtomicUsize>,
}

impl Gates {
    fn record(&self, tag: &'static str) {
        self.events.lock().unwrap().push((tag, Instant::now()));
    }

    fn count_after(&self, tag: &str, since: Instant) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, at)| *k == tag && *at >= since)
            .count()
    }

    fn session(&self, id: &str, revert: Option<&str>) -> serde_json::Value {
        let mut record = session_record_with_revert(id, revert);
        if self.relocated.lock().unwrap().contains(id) {
            record["location"]["directory"] = "/private/.worktrees/other".into();
            record["listWorktreeSlug"] = "other".into();
        }
        record
    }
}

fn session_record_with_revert(id: &str, revert: Option<&str>) -> serde_json::Value {
    let mut record = session_record(id);
    if let Some(boundary) = revert {
        record["revert"] = json!({ "messageID": boundary });
    }
    record
}

fn rich_numbered_messages(prefix: &str, count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|i| {
            let id = format!("{prefix}-{i:02}");
            if i % 2 == 0 {
                json!({
                    "id": id,
                    "type": "user",
                    "time": { "created": 1_700_000_000_000u64 + (i as u64) * 1000 },
                    "text": format!(
                        "{prefix} user turn {i:02} {}",
                        "with enough prose to scroll. ".repeat(10)
                    )
                })
            } else {
                json!({
                    "id": id,
                    "type": "assistant",
                    "agent": "build",
                    "model": { "providerID": "fixture", "id": "fixture" },
                    "time": {
                        "created": 1_700_000_000_000u64 + (i as u64) * 1000,
                        "completed": 1_700_000_000_500u64 + (i as u64) * 1000
                    },
                    "content": [
                        {
                            "type": "reasoning",
                            "text": format!("Hidden reasoning block {i:02} with multi-line notes.\nSecond line of reasoning.")
                        },
                        {
                            "type": "tool",
                            "id": format!("tool-{prefix}-{i:02}"),
                            "name": "bash",
                            "state": {
                                "status": "completed",
                                "input": { "command": format!("echo tool-step-{i:02}") },
                                "output": format!("tool-output-secret-{i:02}\nline 2\nline 3\nline 4")
                            }
                        },
                        {
                            "type": "text",
                            "text": format!(
                                "{prefix} assistant reply {i:02} {}",
                                "with settled visible prose. ".repeat(10)
                            )
                        }
                    ]
                })
            }
        })
        .collect()
}

/// What the window shows. The accessibility tree leaves out the preview of a pending conversation,
/// which is inert.
fn texts(rt: &rune::Runtime<State>) -> String {
    let elements = rt.elements().into_iter();
    let texts: Vec<String> = elements.flat_map(|e| [e.text, e.label]).flatten().collect();
    texts.join("\n")
}

fn session_record(id: &str) -> serde_json::Value {
    json!({
        "id": id,
        "projectID": "prj-ux",
        "location": { "directory": "/private" },
        "title": id,
        "model": { "providerID": "fixture", "id": "fixture" },
        "time": { "created": 1 }
    })
}

fn numbered_messages(prefix: &str, count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|i| {
            let id = format!("{prefix}-{i:02}");
            if i % 2 == 0 {
                json!({
                    "id": id,
                    "type": "user",
                    "time": { "created": 1_700_000_000_000u64 + (i as u64) * 1000 },
                    "text": format!("{prefix} user turn {i:02} with enough text to occupy multiple lines in the transcript viewport.")
                })
            } else {
                json!({
                    "id": id,
                    "type": "assistant",
                    "agent": "build",
                    "model": { "providerID": "fixture", "id": "fixture" },
                    "time": {
                        "created": 1_700_000_000_000u64 + (i as u64) * 1000,
                        "completed": 1_700_000_000_500u64 + (i as u64) * 1000
                    },
                    "content": [
                        {
                            "type": "text",
                            "text": format!("{prefix} assistant reply {i:02} describing details cleanly across the visible reading area.")
                        }
                    ]
                })
            }
        })
        .collect()
}

async fn ux_fixture(
    gates: Gates,
) -> (
    Backend,
    codenomad_client::Receiver<()>,
    codenomad_client::Sender<serde_json::Value>,
) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let (hold, live) = bounded(1);
    let (events, incoming) = bounded::<serde_json::Value>(8);
    let warm_rows = Arc::new(numbered_messages("warm", 24));
    let cold_rows = Arc::new(numbered_messages("cold", 36));
    let rich_rows = Arc::new(rich_numbered_messages("rich", 24));
    crate::platform::spawn(async move {
        while let Some(socket) =
            codenomad_client::runtime::until_closed(&hold, http.accept_socket()).await
        {
            let hold = hold.clone();
            let gates = gates.clone();
            let incoming = incoming.clone();
            let warm_rows = warm_rows.clone();
            let cold_rows = cold_rows.clone();
            let rich_rows = rich_rows.clone();
            crate::platform::spawn(async move {
                let Some(mut request) = Http::read_until_closed(socket, &hold).await else {
                    return;
                };
                if gates.down.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let line = request.header.lines().next().unwrap();
                let target = line.split_whitespace().nth(1).unwrap();
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let header = request.header.to_ascii_lowercase();
                if path == "/api/events" {
                    request
                        .send_open(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n",
                        )
                        .await;
                    // A closed stream takes no frame: the server broadcasts, so none is lost there.
                    while let Some(Some(Ok(frame))) = request
                        .while_open(codenomad_client::runtime::until_closed(
                            &hold,
                            incoming.recv(),
                        ))
                        .await
                    {
                        if gates.down.load(std::sync::atomic::Ordering::SeqCst) {
                            return;
                        }
                        // A list is several frames in one write.
                        let frames = frame
                            .as_array()
                            .map_or(std::slice::from_ref(&frame), Vec::as_slice);
                        let body: String =
                            frames.iter().map(|f| format!("data: {f}\n\n")).collect();
                        request.send_open("", body.as_bytes()).await;
                    }
                    return;
                }
                if path.ends_with("/instance/api/session") {
                    let reverted = gates.reverted.lock().unwrap().clone();
                    let listed = gates.listed.lock().unwrap().clone();
                    let rows: Vec<_> = reverted
                        .iter()
                        .map(|(id, boundary)| session_record_with_revert(id, Some(boundary)))
                        .chain(listed.iter().map(|id| session_record(id)))
                        .collect();
                    request
                        .reply(200, json!({"data": rows, "cursor": {}}))
                        .await;
                    return;
                }
                if path.ends_with("/permission-receipts") {
                    crate::files::test_http::expect_reply_or_disconnect(
                        request.try_reply(200, json!({"receipts": []})).await,
                    );
                    return;
                }
                if path.ends_with("/session-history/window")
                    || path.ends_with("/session-history/outline")
                {
                    let outline = path.ends_with("/outline");
                    let id = request.body["sessionID"].as_str().unwrap();
                    if id == "ses-obs-child" {
                        gates.record("child-read");
                    }
                    if !outline {
                        gates.record("window");
                        if id == "ses-cold" && request.body["target"]["kind"] == "latest" {
                            gates.record("latest-cold");
                        }
                        let gate = gates.window.lock().unwrap().clone();
                        if let Some(gate) = gate
                            && codenomad_client::runtime::until_closed(&hold, gate.recv())
                                .await
                                .is_none()
                        {
                            return;
                        }
                    }
                    let mut rows = match id {
                        "ses-warm" => (*warm_rows).clone(),
                        "ses-cold" => (*cold_rows).clone(),
                        "ses-rich" => (*rich_rows).clone(),
                        "ses-usage-a" => vec![
                            json!({
                                "id": "ua-00",
                                "type": "user",
                                "time": { "created": 1_700_000_000_000u64 },
                                "text": "Departing prompt"
                            }),
                            json!({
                                "id": "ua-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_001_000u64, "completed": 1_700_000_001_500u64 },
                                "cost": 42.50,
                                "tokens": { "input": 99999, "output": 88888, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
                                "content": [
                                    { "type": "text", "text": "Departing assistant reply with expensive usage" }
                                ]
                            }),
                        ],
                        "ses-usage-b" => vec![
                            json!({
                                "id": "ub-00",
                                "type": "user",
                                "time": { "created": 1_700_000_002_000u64 },
                                "text": "Incoming warm prompt",
                                "content": [
                                    { "type": "text", "text": "Incoming warm prompt" },
                                    {
                                        "type": "file",
                                        "id": "file-ub-00",
                                        "filename": "notes.txt",
                                        "mime": "text/plain",
                                        "url": "data:text/plain;base64,aGVsbG8="
                                    }
                                ]
                            }),
                            json!({
                                "id": "ub-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_003_000u64, "completed": 1_700_000_003_500u64 },
                                "cost": 0.01,
                                "tokens": { "input": 123, "output": 45, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
                                "content": [
                                    { "type": "text", "text": "Incoming warm assistant reply" }
                                ]
                            }),
                        ],
                        "ses-obs-a" => vec![
                            json!({
                                "id": "oa-00",
                                "type": "user",
                                "time": { "created": 1_700_000_000_000u64 },
                                "text": "Departing session with image tool output"
                            }),
                            json!({
                                "id": "oa-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_001_000u64, "completed": 1_700_000_001_500u64 },
                                "content": [
                                    {
                                        "type": "tool",
                                        "id": "depart-img",
                                        "name": "mcp",
                                        "state": {
                                            "status": "completed",
                                            "content": [
                                                {
                                                    "type": "file",
                                                    "name": "shot.png",
                                                    "mime": "image/png",
                                                    "uri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                                                }
                                            ]
                                        }
                                    },
                                    { "type": "text", "text": "Departing session output ready" }
                                ]
                            }),
                        ],
                        "ses-obs-b" => vec![
                            json!({
                                "id": "ob-00",
                                "type": "user",
                                "time": { "created": 1_700_000_002_000u64 },
                                "text": "Incoming warm prompt with attachment",
                                "content": [
                                    { "type": "text", "text": "Incoming warm prompt with attachment" },
                                    {
                                        "type": "file",
                                        "id": "img-ob-00",
                                        "filename": "attach.png",
                                        "mime": "image/png",
                                        "url": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                                    }
                                ]
                            }),
                            json!({
                                "id": "ob-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_003_000u64, "completed": 1_700_000_003_500u64 },
                                "content": [
                                    {
                                        "type": "tool",
                                        "id": "task-ob",
                                        "name": "task",
                                        "state": {
                                            "status": "running",
                                            "input": { "prompt": "Inspect warm child" },
                                            "metadata": { "sessionId": "ses-obs-child", "status": "running" },
                                            "time": { "start": 1_700_000_003_100u64 }
                                        }
                                    },
                                    {
                                        "type": "tool",
                                        "id": "r0",
                                        "name": "read",
                                        "state": { "status": "completed", "input": { "filePath": "a.rs" } }
                                    },
                                    {
                                        "type": "tool",
                                        "id": "r1",
                                        "name": "read",
                                        "state": { "status": "completed", "input": { "filePath": "b.rs" } }
                                    },
                                    {
                                        "type": "text",
                                        "text": "Preview prose referencing local image:\n\n![shot](shot.png)"
                                    }
                                ]
                            }),
                        ],
                        _ => vec![json!({
                            "id": "a-00",
                            "type": "user",
                            "time": { "created": 1_700_000_000_000u64 },
                            "text": "Anchor session message"
                        })],
                    };
                    rows.extend(gates.reply.row(id));
                    let turns = gates.turns.lock().unwrap().clone();
                    rows.extend(
                        turns
                            .into_iter()
                            .filter(|(of, _)| of == id)
                            .map(|turn| turn.1),
                    );
                    let revert = gates.reverted.lock().unwrap().get(id).cloned();
                    let revert = revert.or_else(|| gates.committed.lock().unwrap().clone());
                    if let Some(boundary) = revert.as_deref() {
                        let cut = rows
                            .iter()
                            .position(|row| row["id"].as_str() == Some(boundary))
                            .unwrap_or(rows.len());
                        rows.truncate(cut);
                    }
                    if let Some((at, text)) = *gates.edited.lock().unwrap() {
                        match text {
                            Some(text) => {
                                for row in rows.iter_mut().filter(|row| row["id"] == at) {
                                    row["content"][0]["text"] = text.into();
                                }
                            }
                            None => rows.retain(|row| row["id"] != at),
                        }
                    }
                    let mut older = json!(null);
                    let mut newer = json!(null);
                    if !outline && gates.paged.load(std::sync::atomic::Ordering::SeqCst) {
                        let target = &request.body["target"];
                        let at = target["messageID"]
                            .as_str()
                            .and_then(|at| rows.iter().position(|row| row["id"] == at));
                        let (start, end) = match (target["kind"].as_str(), at) {
                            (Some("around"), Some(at)) => {
                                let to_end = &gates.around_to_end;
                                let end = if to_end.load(std::sync::atomic::Ordering::SeqCst) {
                                    rows.len()
                                } else {
                                    rows.len().min(at + 8)
                                };
                                // Match the server's budget redistribution (#4193) when hitting session end.
                                (at.saturating_sub(4).min(end.saturating_sub(12)), end)
                            }
                            (Some("before"), Some(at)) => {
                                (at.saturating_sub(11), (at + 1).min(rows.len()))
                            }
                            _ => (rows.len().saturating_sub(12), rows.len()),
                        };
                        if start > 0 {
                            older = json!({"kind": "before", "messageID": rows[start]["id"]});
                        }
                        if end < rows.len() {
                            newer = json!({"kind": "after", "messageID": rows[end - 1]["id"]});
                        }
                        rows = rows[start..end].to_vec();
                    }
                    if gates
                        .unreadable_around
                        .load(std::sync::atomic::Ordering::SeqCst)
                        && request.body["target"]["kind"] == "around"
                    {
                        newer = json!("not a cursor");
                    }
                    // As the server does, which reads nothing past a staged undo.
                    let target = &request.body["target"];
                    let undone_anchor = revert.is_some()
                        && target["kind"] == "around"
                        && !rows.iter().any(|row| row["id"] == target["messageID"]);
                    let value = if outline {
                        json!({"status": "outline", "rows": []})
                    } else if undone_anchor {
                        json!({"status": "blocked", "reason": "anchor_missing"})
                    } else if gates.blocked.load(std::sync::atomic::Ordering::SeqCst) {
                        json!({"status": "blocked", "reason": "unavailable",
                            "cause": "unsupported_opencode"})
                    } else {
                        json!({
                            "status": "window",
                            "messages": rows,
                            "older": older,
                            "latest": newer.is_null(),
                            "newer": newer
                        })
                    };
                    gates.reply.outlast_words(id).await;
                    let row = gates.session(id, revert.as_deref());
                    let scope = json!([
                        row["id"],
                        row["projectID"],
                        row["location"]["directory"],
                        row["revert"]
                    ]);
                    let stamp = if header.contains("x-codenomad-history-placement: 1") {
                        let digest = codenomad_client::speech::sha256_bytes_hex(
                            scope.to_string().as_bytes(),
                        );
                        format!("X-CodeNomad-History-Placement: {digest}\r\n")
                    } else {
                        String::new()
                    };
                    let body = value.to_string();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                        {stamp}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    request.send_cancellable(&head, body.as_bytes()).await;
                    return;
                }
                if header.starts_with("post")
                    && path.ends_with("/prompt")
                    && gates.dead.load(std::sync::atomic::Ordering::SeqCst)
                {
                    gates.record("prompt-dropped");
                    return;
                }
                if let Some(rest) = path.rsplit_once("/api/session/").map(|(_, r)| r)
                    && let Some(id) = rest.strip_suffix("/message")
                    && !id.contains('/')
                {
                    gates.record("fast-tail");
                    let gate = gates.fast_tail.lock().unwrap().clone();
                    if let Some(gate) = gate
                        && codenomad_client::runtime::until_closed(&hold, gate.recv())
                            .await
                            .is_none()
                    {
                        return;
                    }
                    let limit = query
                        .split('&')
                        .find_map(|pair| pair.strip_prefix("limit="))
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(12);
                    let source = match id {
                        "ses-cold" => Some(&*cold_rows),
                        "ses-warm" => Some(&*warm_rows),
                        "ses-rich" => Some(&*rich_rows),
                        _ => None,
                    };
                    let value = if let Some(rows) = source {
                        let tail: Vec<_> = (gates.reply.tail_row(id).into_iter())
                            .chain(rows.iter().rev().cloned())
                            .take(limit)
                            .collect();
                        let has_older = rows.len() > tail.len();
                        json!({
                            "data": tail,
                            "cursor": if has_older { json!({"next": "cur-older"}) } else { json!({}) }
                        })
                    } else {
                        json!({"data": [], "cursor": {}})
                    };
                    let body = value.to_string();
                    request
                        .send_cancellable(
                            &format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            ),
                            body.as_bytes(),
                        )
                        .await;
                    return;
                }
                if let Some(rest) = path.rsplit_once("/api/session/").map(|(_, r)| r)
                    && let Some(id) = rest.strip_suffix("/prompt")
                {
                    let body = request.body.clone();
                    let row = json!({"id": body["id"], "type": "user",
                        "time": {"created": 1_700_000_200_000u64}, "text": body["text"]});
                    gates.turns.lock().unwrap().push((id.into(), row));
                    let data = json!({"data": {"id": body["id"], "sessionID": id}});
                    request.reply(200, data).await;
                    return;
                }
                if path.ends_with("/revert/stage") {
                    let message = request.body["messageID"].as_str().unwrap().to_owned();
                    let id = path.rsplit('/').nth(2).unwrap().to_owned();
                    gates.reverted.lock().unwrap().insert(id, message.clone());
                    let data = json!({"data": {"messageID": message}});
                    request.reply(200, data).await;
                    return;
                }
                if (header.starts_with("patch ") || header.starts_with("delete "))
                    && path.contains("/instance/api/session/")
                {
                    gates.changes.lock().unwrap().push(line.into());
                    if gates.refusing.load(std::sync::atomic::Ordering::SeqCst) {
                        request.reply(401, json!({})).await;
                        return;
                    }
                }
                let restarted = gates.restarted.load(std::sync::atomic::Ordering::SeqCst);
                let value = if path == "/api/workspaces" && restarted {
                    if request.header.starts_with("POST") {
                        let gate = gates.opening.lock().unwrap().clone();
                        if let Some(gate) = gate
                            && codenomad_client::runtime::until_closed(&hold, gate.recv())
                                .await
                                .is_none()
                        {
                            return;
                        }
                        json!({
                            "id": "reopened",
                            "location": { "directory": "/private" },
                            "requestId": request.body["requestId"],
                        })
                    } else {
                        json!([])
                    }
                } else if path.ends_with("/api/session/ses-warm/form")
                    && gates.question.load(std::sync::atomic::Ordering::SeqCst)
                {
                    let note = json!({"key": "note", "title": "Note", "type": "string"});
                    json!({"data": [{"id": "frm_note", "sessionID": "ses-warm", "title": "Note", "fields": [note]}]})
                } else if path.ends_with("/api/session/ses-warm/permission")
                    && gates.permission.load(std::sync::atomic::Ordering::SeqCst)
                {
                    json!({"data": [{"id": "per_1", "sessionID": "ses-warm", "action": "bash", "resources": ["ls"]}]})
                } else if path == "/api/workspaces"
                    && gates.closed.load(std::sync::atomic::Ordering::SeqCst)
                {
                    json!([])
                } else if let Some(workspace) = path
                    .strip_prefix("/api/workspaces/")
                    .and_then(|rest| rest.strip_suffix("/files/preview"))
                {
                    json!({"workspaceId": workspace, "relativePath": "notes.txt",
                        "encoding": "base64", "contents": "", "version": "v1"})
                } else if path.ends_with("/worktrees") && !gates.listed.lock().unwrap().is_empty() {
                    json!({"worktrees": [], "isGitRepo": false})
                } else if path.ends_with("/instance/api/location") {
                    json!({"directory": "/private", "project": {"id": "global"}})
                } else if path.starts_with("/api/direct/threads") {
                    let thread = json!({
                        "id": "dth_a", "target": {"sessionId": "ses-a", "directory": "/private"},
                        "title": "Release", "unreadCount": 0, "needsReply": false,
                        "createdAt": 1, "updatedAt": 2, "messageCount": 0, "messages": []
                    });
                    if path.ends_with("/dth_a") {
                        json!({"thread": thread})
                    } else {
                        json!({"threads": [thread]})
                    }
                } else if path == "/api/meta" {
                    json!({
                        "apiContract": 1,
                        "serverId": if gates.another.load(std::sync::atomic::Ordering::SeqCst) {
                            "another-server"
                        } else {
                            "ux-switch-fixture"
                        },
                        "capabilities": ["history-prefetch", "conversation-permissions", "missions"]
                    })
                } else if path == "/api/panel-scripts" {
                    json!([])
                } else if path == "/api/storage/config/ui"
                    && gates.reads_open.load(std::sync::atomic::Ordering::SeqCst)
                {
                    json!({"settings": {"toolCallExpansionDefaults": {"tools": {"read": "expanded"}}}})
                } else if path.ends_with("/instance/api/session") {
                    let rows = [
                        "ses-a",
                        "ses-warm",
                        "ses-cold",
                        "ses-rich",
                        "ses-usage-a",
                        "ses-usage-b",
                        "ses-obs-a",
                        "ses-obs-b",
                    ]
                    .map(session_record);
                    json!({
                        "data": rows,
                        "cursor": {}
                    })
                } else if let Some(id) = path.rsplit_once("/api/session/").map(|(_, id)| id)
                    && !id.contains('/')
                    && id.starts_with("ses-")
                {
                    if id == "ses-obs-child" {
                        gates.record("child-read");
                    }
                    if header.contains("x-codenomad-session-placement: 1") {
                        gates.record("placement");
                        let gate = gates.placement.lock().unwrap().clone();
                        if let Some(gate) = gate
                            && codenomad_client::runtime::until_closed(&hold, gate.recv())
                                .await
                                .is_none()
                        {
                            return;
                        }
                    } else if (gates.refused_records)
                        .try_update(
                            std::sync::atomic::Ordering::SeqCst,
                            std::sync::atomic::Ordering::SeqCst,
                            |n| n.checked_sub(1),
                        )
                        .is_ok()
                    {
                        request.reply(500, json!({})).await;
                        return;
                    }
                    if gates.deleted.lock().unwrap().contains(id) {
                        let body = json!({
                            "_tag": "SessionNotFoundError",
                            "sessionID": id
                        })
                        .to_string();
                        request
                            .send(
                                &format!(
                                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                ),
                                body.as_bytes(),
                            )
                            .await;
                        return;
                    }
                    if gates.moved.lock().unwrap().contains(id) {
                        let body = json!({
                            "reason": "session_located_elsewhere"
                        })
                        .to_string();
                        request
                            .send(
                                &format!(
                                    "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                ),
                                body.as_bytes(),
                            )
                            .await;
                        return;
                    }
                    let revert = gates.reverted.lock().unwrap().get(id).cloned();
                    json!({"data": gates.session(id, revert.as_deref())})
                } else if path.ends_with("/api/status") {
                    json!({"data": {}})
                } else {
                    json!({"data": []})
                };
                let body = value.to_string();
                request
                    .send(
                        &format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        ),
                        body.as_bytes(),
                    )
                    .await;
            });
        }
    });
    (backend, live, events)
}

#[test]
fn idle_socket_cannot_block_a_session_switch_metadata_request() {
    crate::platform::block_on(async {
        let (backend, _server, _frames) = ux_fixture(Gates::default()).await;
        let address = backend
            .base
            .trim_start_matches("http://")
            .trim_end_matches('/');
        let idle = tokio::net::TcpStream::connect(address).await.unwrap();
        assert_eq!(backend.attest_server().await.unwrap(), "ux-switch-fixture");
        drop(idle);
    });
}

fn ux_state(backend: &Backend) -> (State, Backend) {
    let project = Project {
        id: "owned".into(),
        path: "/private".into(),
        temporary: false,
    };
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    crate::settings::fixture_transcript(&mut state, json!({}));
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    state.workspace = Some(ui);
    crate::workspace::opened(&mut state, &project);
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.connection = Some(backend.clone());
    launcher.project = Some(project.clone());
    launcher.sessions = [
        "ses-a",
        "ses-warm",
        "ses-cold",
        "ses-rich",
        "ses-usage-a",
        "ses-usage-b",
        "ses-obs-a",
        "ses-obs-b",
    ]
    .into_iter()
    .map(|id| Session {
        id: id.into(),
        title: id.into(),
    })
    .collect();
    super::connection::watch_catalogue(launcher);
    let initial = Backend {
        workspace: project.id.clone(),
        session: "ses-a".into(),
        session_directory: Some(project.path.clone()),
        ..backend.clone()
    };
    crate::workspace::bound_with_adopt(&mut state, &initial, false);
    state
        .transcript_display
        .bind(&initial.base, &initial.workspace, &initial.session);
    crate::files::bind(&mut state, &initial);
    state.phase = Phase::Ready;
    state.show_chat();
    (state, initial)
}
