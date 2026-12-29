//! Agent messages and conversation events a live voice call announces by itself, in a silence.
use std::{
    collections::{HashMap, HashSet},
    future::{Future, pending},
    pin::Pin,
    sync::Mutex,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    sync::broadcast::{
        self,
        error::{RecvError, TryRecvError},
    },
    time::{Instant, sleep_until},
};

use super::contract::{LIVE_VOICE_OUTPUT_RATE, pcm_bytes, valid_identifier};
use crate::{
    Shared,
    direct::{
        voice::{self, DirectTool},
        voice_conversation::{self, ConversationTool},
    },
};

/// Silence kept before the assistant speaks on its own.
pub(super) const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 3_000 });
/// The same while the user still expects an answer, which some models never give.
pub(super) const REPLY_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 10_000 });
const DEDUP_WINDOW: Duration = Duration::from_secs(30);
const MAX_RUNNING_SESSIONS: usize = 1024;
const MAX_DEDUP_ENTRIES: usize = 64;
const MAX_PENDING_NOTICES: usize = 32;
const NOTICE_CHANNELS: usize = 128;

#[derive(Clone, Debug)]
pub(super) enum SessionNotice {
    Reset,
    Started { session_id: String },
    Stopped { session_id: String },
    Finished { session_id: String },
    Failed { session_id: String, summary: String },
    PermissionAsked { session_id: String, request_id: String, summary: String },
    PermissionReplied { request_id: String },
    QuestionAsked { session_id: String, form_id: String, summary: String },
    QuestionSettled { form_id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum NoticeKind {
    Finished,
    Failed,
    Permission,
    Question,
}

#[derive(Clone, Debug)]
struct PendingNotice {
    session_id: String,
    kind: NoticeKind,
    event_id: Option<String>,
    summary: String,
    walk_parent: bool,
}

#[derive(Clone, Debug)]
struct ResolvedNotice {
    notice: PendingNotice,
    root_id: String,
    title: String,
}

type ResolveFuture = Pin<Box<dyn Future<Output = Option<ResolvedNotice>> + Send>>;

async fn resolve_notice(app: Shared, notice: PendingNotice) -> Option<ResolvedNotice> {
    let (root_id, title) = voice_conversation::owned_root(&app, &notice.session_id, notice.walk_parent).await?;
    Some(ResolvedNotice { notice, root_id, title })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NewsEvent {
    WorkingChanged,
    Announce,
}

enum Scope {
    None,
    Session { session_id: String },
    Direct { follow_conversations: bool, open: Option<String>, touched: HashSet<String> },
}

/// Process-wide tracker fed from OpenCode's live event bridge.
pub(super) struct SessionWatcher {
    running: Mutex<HashSet<String>>,
    tx: broadcast::Sender<SessionNotice>,
}

impl Default for SessionWatcher {
    fn default() -> Self {
        Self { running: Mutex::new(HashSet::new()), tx: broadcast::channel(NOTICE_CHANNELS).0 }
    }
}

fn short_summary(candidates: &[&Value]) -> String {
    candidates
        .iter()
        .find_map(|value| value.as_str().map(str::trim).filter(|text| !text.is_empty()))
        .map(|text| text.chars().take(160).collect())
        .unwrap_or_default()
}

impl SessionWatcher {
    pub(super) fn observe_event(&self, event: &Value) {
        let Some(kind) = event["type"].as_str() else { return };
        let data = &event["data"];
        let notice = match kind {
            "server.connected" => {
                self.running.lock().unwrap_or_else(|e| e.into_inner()).clear();
                SessionNotice::Reset
            }
            "session.execution.started"
            | "session.step.started"
            | "session.retry.scheduled"
            | "session.compaction.started" => {
                let Some(id) = valid_identifier(data.get("sessionID")).map(str::to_owned) else { return };
                let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
                if running.len() < MAX_RUNNING_SESSIONS {
                    running.insert(id.clone());
                }
                SessionNotice::Started { session_id: id }
            }
            "session.execution.succeeded" => {
                let Some(id) = valid_identifier(data.get("sessionID")).map(str::to_owned) else { return };
                self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                SessionNotice::Finished { session_id: id }
            }
            "session.execution.failed" => {
                let Some(id) = valid_identifier(data.get("sessionID")).map(str::to_owned) else { return };
                self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                let summary = short_summary(&[
                    &data["error"]["data"]["message"],
                    &data["error"]["message"],
                    &data["error"]["type"],
                    &data["message"],
                ]);
                SessionNotice::Failed { session_id: id, summary }
            }
            "session.execution.interrupted" => {
                let Some(id) = valid_identifier(data.get("sessionID")).map(str::to_owned) else { return };
                self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                if data["reason"] == "inactivity" {
                    SessionNotice::Finished { session_id: id }
                } else {
                    SessionNotice::Stopped { session_id: id }
                }
            }
            "session.compaction.ended" | "session.compaction.failed" => {
                let Some(id) = valid_identifier(data.get("sessionID")).map(str::to_owned) else { return };
                self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                SessionNotice::Stopped { session_id: id }
            }
            "session.deleted" => {
                let Some(id) =
                    valid_identifier(data.get("sessionID").or_else(|| data["info"].get("id"))).map(str::to_owned)
                else {
                    return;
                };
                self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                SessionNotice::Stopped { session_id: id }
            }
            "permission.asked" => {
                let Some(session_id) = valid_identifier(data.get("sessionID")).map(str::to_owned) else { return };
                let Some(request_id) =
                    valid_identifier(data.get("id").or_else(|| data.get("permissionID"))).map(str::to_owned)
                else {
                    return;
                };
                let summary = short_summary(&[&data["permission"], &data["title"], &data["type"]]);
                SessionNotice::PermissionAsked { session_id, request_id, summary }
            }
            "permission.replied" => {
                let Some(request_id) =
                    valid_identifier(data.get("requestID").or_else(|| data.get("id"))).map(str::to_owned)
                else {
                    return;
                };
                SessionNotice::PermissionReplied { request_id }
            }
            "form.created" => {
                let form = &data["form"];
                if form["metadata"]["kind"] != "question" {
                    return;
                }
                let Some(form_id) = valid_identifier(form.get("id")).map(str::to_owned) else { return };
                let Some(session_id) =
                    valid_identifier(form.get("sessionID")).filter(|id| *id != "global").map(str::to_owned)
                else {
                    return;
                };
                let summary = short_summary(&[&form["title"]]);
                SessionNotice::QuestionAsked { session_id, form_id, summary }
            }
            "form.replied" | "form.cancelled" => {
                let Some(form_id) = valid_identifier(data.get("id")).map(str::to_owned) else { return };
                SessionNotice::QuestionSettled { form_id }
            }
            _ => return,
        };
        let _ = self.tx.send(notice);
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<SessionNotice> {
        self.tx.subscribe()
    }

    pub(super) fn is_running(&self, session_id: &str) -> bool {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).contains(session_id)
    }
}

pub(super) struct News {
    scope: Scope,
    arrivals: Option<broadcast::Receiver<String>>,
    session_events: Option<broadcast::Receiver<SessionNotice>>,
    /// Threads to announce, oldest first.
    waiting: Vec<String>,
    /// Conversation notices waiting to be checked for ownership, oldest first.
    pending_notices: Vec<PendingNotice>,
    /// In-flight ownership lookup so `run_session` never blocks on OpenCode HTTP calls.
    resolving: Option<ResolveFuture>,
    in_flight: Option<PendingNotice>,
    /// Verified notices waiting for a silence, oldest first.
    resolved: Vec<ResolvedNotice>,
    /// Tracked sessions currently working.
    working: HashSet<String>,
    /// Recent announcements keyed by `(root_session_id, kind, summary)`.
    recent: HashMap<(String, NoticeKind, String), Instant>,
    /// When the last voice ends, in the future while the assistant's audio still plays.
    last_voice: Instant,
}

impl News {
    pub(super) fn none() -> Self {
        Self {
            scope: Scope::None,
            arrivals: None,
            session_events: None,
            waiting: Vec::new(),
            pending_notices: Vec::new(),
            resolving: None,
            in_flight: None,
            resolved: Vec::new(),
            working: HashSet::new(),
            recent: HashMap::new(),
            last_voice: Instant::now(),
        }
    }

    /// Follows Direct threads and, when enabled, ordinary conversations for a Direct call.
    pub(super) fn follow_direct(app: &Shared, conversation: &Option<Option<String>>, resumed: bool) -> Self {
        let arrivals = app.direct.arrivals();
        let waiting = if resumed { Vec::new() } else { voice::waiting_threads(app) };
        let follow_conversations = conversation.is_some();
        let open = conversation.clone().flatten();
        let mut news = Self {
            scope: Scope::Direct { follow_conversations, open: open.clone(), touched: HashSet::new() },
            arrivals: Some(arrivals),
            session_events: follow_conversations.then(|| app.live_voice.subscribe_sessions()),
            waiting,
            pending_notices: Vec::new(),
            resolving: None,
            in_flight: None,
            resolved: Vec::new(),
            working: HashSet::new(),
            recent: HashMap::new(),
            last_voice: Instant::now(),
        };
        if follow_conversations {
            if let Some(sid) = open.filter(|id| app.live_voice.is_running(id)) {
                news.working.insert(sid);
            }
            for summary in app.direct.list_summaries().unwrap_or_default() {
                if app.live_voice.is_running(&summary.target.session_id) {
                    news.working.insert(summary.target.session_id);
                }
            }
        }
        news
    }

    /// Follows one conversation's completion, error, permission and question events.
    pub(super) fn follow_session(app: &Shared, session_id: Option<String>, initially_running: bool) -> Self {
        let Some(session_id) = session_id else {
            return Self::none();
        };
        let mut working = HashSet::new();
        if initially_running || app.live_voice.is_running(&session_id) {
            working.insert(session_id.clone());
        }
        Self {
            scope: Scope::Session { session_id },
            arrivals: None,
            session_events: Some(app.live_voice.subscribe_sessions()),
            waiting: Vec::new(),
            pending_notices: Vec::new(),
            resolving: None,
            in_flight: None,
            resolved: Vec::new(),
            working,
            recent: HashMap::new(),
            last_voice: Instant::now(),
        }
    }

    pub(super) fn has_working_agent(&self) -> bool {
        !self.working.is_empty()
    }

    pub(super) fn session_id(&self) -> Option<&str> {
        match &self.scope {
            Scope::Session { session_id } => Some(session_id.as_str()),
            _ => None,
        }
    }

    fn tracks_session(&self, app: &Shared, session_id: &str) -> bool {
        match &self.scope {
            Scope::None => false,
            Scope::Session { session_id: tracked } => tracked == session_id,
            Scope::Direct { follow_conversations: false, .. } => false,
            Scope::Direct { follow_conversations: true, open, touched } => {
                open.as_deref() == Some(session_id)
                    || touched.contains(session_id)
                    || app.direct.list_for_session(session_id, None).is_ok_and(|rows| !rows.is_empty())
            }
        }
    }

    fn may_ask_permission(&self) -> bool {
        matches!(self.scope, Scope::Session { .. } | Scope::Direct { follow_conversations: true, .. })
    }

    pub(super) fn track_session(&mut self, app: &Shared, session_id: String) {
        let Scope::Direct { follow_conversations: true, touched, .. } = &mut self.scope else {
            return;
        };
        touched.insert(session_id.clone());
        if app.live_voice.is_running(&session_id) {
            self.working.insert(session_id);
        }
    }

    pub(super) fn set_open_session(&mut self, app: &Shared, next_open: Option<String>) {
        let Scope::Direct { follow_conversations: true, open, touched } = &mut self.scope else {
            return;
        };
        if let Some(prev) = open.take()
            && next_open.as_deref() != Some(prev.as_str())
            && !touched.contains(&prev)
            && !app.direct.list_for_session(&prev, None).is_ok_and(|rows| !rows.is_empty())
        {
            self.working.remove(&prev);
        }
        if let Some(sid) = next_open.as_deref()
            && app.live_voice.is_running(sid)
        {
            self.working.insert(sid.to_owned());
        }
        *open = next_open;
    }

    /// The user was just heard.
    pub(super) fn heard(&mut self) {
        self.last_voice = self.last_voice.max(Instant::now());
    }

    /// The application just received this event. Providers send audio faster than it plays.
    pub(super) fn sent(&mut self, event: &Value) {
        self.heard();
        if event["type"] == "interrupted" {
            self.last_voice = Instant::now();
        } else if event["type"] == "audio" {
            let samples = (pcm_bytes(event.get("pcm")) / 2) as f64;
            self.last_voice += Duration::from_secs_f64(samples / f64::from(LIVE_VOICE_OUTPUT_RATE));
        }
    }

    fn queue_notice(&mut self, notice: PendingNotice) {
        if let Some(event_id) = &notice.event_id {
            self.pending_notices
                .retain(|existing| existing.kind != notice.kind || existing.event_id.as_deref() != Some(event_id));
        } else {
            self.pending_notices
                .retain(|existing| !(existing.session_id == notice.session_id && existing.kind == notice.kind));
        }
        self.pending_notices.push(notice);
        if self.pending_notices.len() > MAX_PENDING_NOTICES {
            self.pending_notices.remove(0);
        }
    }

    fn cancel_matching(&mut self, mut matches: impl FnMut(&PendingNotice) -> bool) {
        self.pending_notices.retain(|existing| !matches(existing));
        self.resolved.retain(|item| !matches(&item.notice));
        if self.in_flight.as_ref().is_some_and(&mut matches) {
            self.resolving = None;
            self.in_flight = None;
        }
    }

    fn start_next_resolve(&mut self, app: &Shared) {
        if self.resolving.is_none() && !self.pending_notices.is_empty() {
            let next = self.pending_notices.remove(0);
            self.in_flight = Some(next.clone());
            self.resolving = Some(Box::pin(resolve_notice(app.clone(), next)));
        }
    }

    fn apply_session_notice(&mut self, app: &Shared, notice: SessionNotice) -> bool {
        let before = !self.working.is_empty();
        match notice {
            SessionNotice::Reset => {
                self.working.clear();
            }
            SessionNotice::Started { session_id } => {
                self.cancel_matching(|existing| {
                    existing.session_id == session_id
                        && matches!(existing.kind, NoticeKind::Finished | NoticeKind::Failed)
                });
                if self.tracks_session(app, &session_id) {
                    self.working.insert(session_id);
                }
            }
            SessionNotice::Stopped { session_id } => {
                self.working.remove(&session_id);
            }
            SessionNotice::Finished { session_id } => {
                self.working.remove(&session_id);
                if self.tracks_session(app, &session_id) {
                    self.queue_notice(PendingNotice {
                        session_id,
                        kind: NoticeKind::Finished,
                        event_id: None,
                        summary: String::new(),
                        walk_parent: false,
                    });
                }
            }
            SessionNotice::Failed { session_id, summary } => {
                self.working.remove(&session_id);
                if self.tracks_session(app, &session_id) {
                    self.queue_notice(PendingNotice {
                        session_id,
                        kind: NoticeKind::Failed,
                        event_id: None,
                        summary,
                        walk_parent: false,
                    });
                }
            }
            SessionNotice::PermissionAsked { session_id, request_id, summary } => {
                if self.may_ask_permission() {
                    self.queue_notice(PendingNotice {
                        session_id,
                        kind: NoticeKind::Permission,
                        event_id: Some(request_id),
                        summary,
                        walk_parent: true,
                    });
                }
            }
            SessionNotice::PermissionReplied { request_id } => {
                self.cancel_matching(|existing| {
                    existing.kind == NoticeKind::Permission && existing.event_id.as_deref() == Some(request_id.as_str())
                });
            }
            SessionNotice::QuestionAsked { session_id, form_id, summary } => {
                // Direct calls already receive question forms as Direct thread cards.
                if matches!(&self.scope, Scope::Session { session_id: tracked } if tracked == &session_id) {
                    self.queue_notice(PendingNotice {
                        session_id,
                        kind: NoticeKind::Question,
                        event_id: Some(form_id),
                        summary,
                        walk_parent: false,
                    });
                }
            }
            SessionNotice::QuestionSettled { form_id } => {
                self.cancel_matching(|existing| {
                    existing.kind == NoticeKind::Question && existing.event_id.as_deref() == Some(form_id.as_str())
                });
            }
        }
        before != !self.working.is_empty()
    }

    /// Resolves when working state changes or once there is news and the silence lasted `pause`.
    pub(super) async fn due(&mut self, app: &Shared, pause: Option<Duration>) -> NewsEvent {
        loop {
            self.start_next_resolve(app);
            let silence = self.last_voice + pause.unwrap_or_default();
            let has_news = !self.waiting.is_empty() || !self.resolved.is_empty();
            let arrival = async {
                match self.arrivals.as_mut() {
                    Some(arrivals) => arrivals.recv().await,
                    None => pending().await,
                }
            };
            let session_event = async {
                match self.session_events.as_mut() {
                    Some(events) => events.recv().await,
                    None => pending().await,
                }
            };
            let resolving = async {
                match self.resolving.as_mut() {
                    Some(fut) => fut.await,
                    None => pending().await,
                }
            };
            tokio::select! {
                arrived = arrival => match arrived {
                    Ok(thread) => {
                        self.waiting.retain(|known| *known != thread);
                        self.waiting.push(thread);
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => self.arrivals = None,
                },
                event = session_event => match event {
                    Ok(notice) => {
                        if self.apply_session_notice(app, notice) {
                            return NewsEvent::WorkingChanged;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => self.session_events = None,
                },
                done = resolving => {
                    self.resolving = None;
                    self.in_flight = None;
                    if let Some(item) = done {
                        self.resolved.push(item);
                        if self.resolved.len() > MAX_PENDING_NOTICES {
                            self.resolved.remove(0);
                        }
                    }
                }
                () = sleep_until(silence), if pause.is_some() && has_news => return NewsEvent::Announce,
            }
        }
    }

    /// The model read this with a tool, so announcing it again would only make it repeat itself.
    pub(super) fn told(&mut self, app: &Shared, tool: &DirectTool, open: Option<&str>) {
        while let Some(arrivals) = &mut self.arrivals {
            match arrivals.try_recv() {
                Ok(thread) => {
                    self.waiting.retain(|known| *known != thread);
                    self.waiting.push(thread);
                }
                Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        match tool {
            DirectTool::List => self.waiting.clear(),
            DirectTool::Read { thread_id } => self.waiting.retain(|known| known != thread_id),
            DirectTool::Reply { thread_id, .. } | DirectTool::AnswerForm { thread_id, .. } => {
                if let Ok(thread) = app.direct.get_thread(thread_id) {
                    self.track_session(app, thread.target.session_id);
                }
            }
            DirectTool::Conversation(ConversationTool::Read { session_id }) => {
                let target = if session_id.is_empty() { open } else { Some(session_id.as_str()) };
                if let Some(id) = target {
                    self.told_session_read(id);
                    self.track_session(app, id.to_owned());
                }
            }
            DirectTool::Conversation(ConversationTool::Send { session_id, .. }) => {
                let target = if session_id.is_empty() { open } else { Some(session_id.as_str()) };
                if let Some(id) = target {
                    self.track_session(app, id.to_owned());
                }
            }
            DirectTool::Conversation(ConversationTool::List { .. }) => {}
        }
    }

    pub(super) fn told_session_read(&mut self, session_id: &str) {
        self.cancel_matching(|notice| {
            notice.session_id == session_id && matches!(notice.kind, NoticeKind::Finished | NoticeKind::Failed)
        });
    }

    fn record_sent(&mut self, key: (String, NoticeKind, String)) -> bool {
        let now = Instant::now();
        self.recent.retain(|_, at| now.saturating_duration_since(*at) < DEDUP_WINDOW);
        if self.recent.contains_key(&key) {
            return false;
        }
        if self.recent.len() >= MAX_DEDUP_ENTRIES
            && let Some(oldest) = self.recent.iter().min_by_key(|(_, at)| **at).map(|(k, _)| k.clone())
        {
            self.recent.remove(&oldest);
        }
        self.recent.insert(key, now);
        true
    }

    /// What to say now, without items the user has dealt with or duplicates inside 30 s.
    pub(super) fn take(&mut self, app: &Shared) -> Option<String> {
        if !self.waiting.is_empty()
            && let Some(text) = voice::news(app, &std::mem::take(&mut self.waiting))
        {
            return Some(text);
        }
        while !self.resolved.is_empty() {
            let item = self.resolved.remove(0);
            if !self.tracks_session(app, &item.root_id) {
                continue;
            }
            let key = (item.root_id, item.notice.kind, item.notice.summary.clone());
            if !self.record_sent(key) {
                continue;
            }
            let text = match item.notice.kind {
                NoticeKind::Finished => {
                    format!("[CodeNomad] Conversation finished: {}.", json!({ "title": item.title }))
                }
                NoticeKind::Failed => format!(
                    "[CodeNomad] Conversation failed: {}.",
                    json!({ "title": item.title, "error": item.notice.summary })
                ),
                NoticeKind::Permission => format!(
                    "[CodeNomad] Permission requested in conversation: {}.",
                    json!({ "title": item.title, "permission": item.notice.summary })
                ),
                NoticeKind::Question => format!(
                    "[CodeNomad] Question waiting in conversation: {}.",
                    json!({ "title": item.title, "question": item.notice.summary })
                ),
            };
            return Some(text);
        }
        None
    }
}
