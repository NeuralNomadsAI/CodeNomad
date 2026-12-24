//! Bounded persisted storage and in-flight singleflight locks for Direct threads.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::sync::{Mutex as AsyncMutex, broadcast};

use super::model::{
    Choice, DeliveryState, DeliveryStatus, DirectMessage, DirectThread, DirectThreadSummary, FormCard, FormStatus,
    MAX_MESSAGES_PER_THREAD, MAX_STORE_BYTES, MAX_THREADS, MessageFile, MessageKind, PersistedStore, Sender, SourceRef,
    ThreadTarget, new_id, new_opencode_message_id,
};
use crate::{fs_util::private_io, shared::panic_guard::Lock};

const STORE_VERSION: u32 = 1;
const STORE_FILENAME: &str = "direct-threads.json";
/// Reserve headroom below `MAX_STORE_BYTES` for subsequent `record_delivery_attempt`,
/// `finish_delivery`, and `mark_read` metadata updates without tripping the ceiling.
const WRITE_BUDGET_BYTES: usize = MAX_STORE_BYTES - 256 * 1024;

pub struct DirectState {
    file: PathBuf,
    max_store_bytes: usize,
    write_budget_bytes: usize,
    store: Lock<Option<StoreInner>>,
    /// Per-(thread_id, client_message_id) async mutex so concurrent retries of the same reply
    /// serialize and execute at most one OpenCode session delivery.
    reply_locks: Lock<HashMap<(String, String), Arc<AsyncMutex<()>>>>,
    pub(super) form_drafts: super::form_drafts::Drafts,
    /// Threads that just received an agent message, for voice calls in progress.
    arrivals: broadcast::Sender<String>,
}

#[derive(Default)]
struct StoreInner {
    threads: Vec<DirectThread>,
}

pub struct PublishInput {
    pub thread_id: Option<String>,
    pub target: ThreadTarget,
    pub title: Option<String>,
    pub label: Option<String>,
    pub kind: MessageKind,
    pub text: String,
    pub choices: Vec<Choice>,
    pub source_ref: Option<SourceRef>,
    pub client_message_id: Option<String>,
    pub form: Option<FormCard>,
}

pub struct PublishOutcome {
    pub thread: DirectThread,
    pub message: DirectMessage,
    pub deduplicated: bool,
}

pub struct ReplyInput {
    pub thread_id: String,
    pub text: String,
    pub in_reply_to: Option<String>,
    pub choice_id: Option<String>,
    pub source_ref: Option<SourceRef>,
    pub client_message_id: String,
    pub device_id: Option<String>,
}

pub struct PreparedReply {
    pub thread: DirectThread,
    pub message: DirectMessage,
    pub choice_label: Option<String>,
    pub already_delivered: bool,
    pub needs_reconcile: bool,
}

#[derive(Debug)]
pub enum StoreError {
    NotFound(&'static str),
    Forbidden(&'static str),
    Invalid(&'static str),
    Conflict(&'static str),
    Io(String),
}

impl DirectState {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: data_dir.join(STORE_FILENAME),
            max_store_bytes: MAX_STORE_BYTES,
            write_budget_bytes: WRITE_BUDGET_BYTES,
            store: Lock::new(None),
            reply_locks: Lock::new(HashMap::new()),
            form_drafts: super::form_drafts::Drafts::new(data_dir),
            arrivals: broadcast::channel(MAX_THREADS).0,
        }
    }

    #[cfg(test)]
    pub fn with_budgets(data_dir: &Path, max_store_bytes: usize, write_budget_bytes: usize) -> Self {
        Self {
            file: data_dir.join(STORE_FILENAME),
            max_store_bytes,
            write_budget_bytes,
            store: Lock::new(None),
            reply_locks: Lock::new(HashMap::new()),
            form_drafts: super::form_drafts::Drafts::new(data_dir),
            arrivals: broadcast::channel(MAX_THREADS).0,
        }
    }

    pub fn arrivals(&self) -> broadcast::Receiver<String> {
        self.arrivals.subscribe()
    }

    pub fn arrived(&self, thread_id: &str) {
        let _ = self.arrivals.send(thread_id.to_owned());
    }

    pub fn reply_lock(&self, thread_id: &str, client_message_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.reply_locks.lock().unwrap();
        if locks.len() > 512 {
            locks.retain(|_, v| Arc::strong_count(v) > 1);
        }
        locks
            .entry((thread_id.to_owned(), client_message_id.to_owned()))
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn load_locked<'a>(&self, slot: &'a mut Option<StoreInner>) -> Result<&'a mut StoreInner, StoreError> {
        if slot.is_none() {
            let inner = match fs::metadata(&self.file) {
                Ok(meta) if meta.len() > self.max_store_bytes as u64 => {
                    return Err(StoreError::Io("direct threads store exceeds size bound".into()));
                }
                Ok(_) => {
                    let bytes = fs::read(&self.file).map_err(|e| StoreError::Io(e.to_string()))?;
                    let parsed: PersistedStore =
                        serde_json::from_slice(&bytes).map_err(|e| StoreError::Io(e.to_string()))?;
                    if parsed.version != STORE_VERSION {
                        return Err(StoreError::Io("unsupported direct threads store version".into()));
                    }
                    StoreInner { threads: parsed.threads }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => StoreInner::default(),
                Err(e) => return Err(StoreError::Io(e.to_string())),
            };
            *slot = Some(inner);
        }
        Ok(slot.as_mut().expect("loaded store"))
    }

    fn persist(&self, threads: &[DirectThread]) -> Result<(), StoreError> {
        let bytes = serialize_store(threads)?;
        self.persist_bytes(&bytes)
    }

    fn persist_bytes(&self, bytes: &[u8]) -> Result<(), StoreError> {
        if bytes.len() > self.max_store_bytes {
            return Err(StoreError::Io("direct threads store exceeds size bound".into()));
        }
        if let Some(parent) = self.file.parent() {
            private_io::private_directory(parent).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        private_io::write_private(&self.file, bytes).map_err(|e| StoreError::Io(e.to_string()))
    }

    pub fn list_summaries(&self) -> Result<Vec<DirectThreadSummary>, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let mut out: Vec<DirectThreadSummary> = inner.threads.iter().map(DirectThread::summary).collect();
        out.sort_by(|a, b| {
            b.needs_reply
                .cmp(&a.needs_reply)
                .then_with(|| (b.unread_count > 0).cmp(&(a.unread_count > 0)))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(out)
    }

    pub fn get_thread(&self, id: &str) -> Result<DirectThread, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        inner.threads.iter().find(|t| t.id == id).cloned().ok_or(StoreError::NotFound("Direct thread not found"))
    }

    pub fn list_for_session(&self, session_id: &str, thread_id: Option<&str>) -> Result<Vec<DirectThread>, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        if let Some(tid) = thread_id {
            let thread =
                inner.threads.iter().find(|t| t.id == tid).ok_or(StoreError::NotFound("Direct thread not found"))?;
            if thread.target.session_id != session_id {
                return Err(StoreError::Forbidden("Direct thread is owned by another session"));
            }
            return Ok(vec![thread.clone()]);
        }
        let mut out: Vec<DirectThread> =
            inner.threads.iter().filter(|t| t.target.session_id == session_id).cloned().collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    pub fn publish_agent_message(&self, input: PublishInput, now_ms: u64) -> Result<PublishOutcome, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;

        let mut next_threads = inner.threads.clone();
        let idx = if let Some(tid) = input.thread_id.as_deref() {
            let pos =
                next_threads.iter().position(|t| t.id == tid).ok_or(StoreError::NotFound("Direct thread not found"))?;
            if next_threads[pos].target.session_id != input.target.session_id {
                return Err(StoreError::Forbidden("Direct thread is owned by another session"));
            }
            pos
        } else if let Some(pos) = next_threads.iter().position(|t| t.target.session_id == input.target.session_id) {
            pos
        } else {
            let thread_id = new_id("dth_").map_err(|e| StoreError::Io(e.into()))?;
            let title =
                input.title.clone().or_else(|| input.label.clone()).unwrap_or_else(|| input.target.session_id.clone());
            let thread = DirectThread {
                id: thread_id,
                target: input.target.clone(),
                title,
                label: input.label.clone(),
                unread_count: 0,
                needs_reply: false,
                last_read_message_id: None,
                created_at: now_ms,
                updated_at: now_ms,
                messages: Vec::new(),
            };
            while next_threads.len() >= MAX_THREADS {
                evict_oldest_thread(&mut next_threads, None);
            }
            next_threads.push(thread);
            next_threads.len() - 1
        };

        // Check agent-side idempotency before mutating.
        if let Some(cid) = input.client_message_id.as_deref()
            && let Some(existing) = next_threads[idx]
                .messages
                .iter()
                .find(|m| {
                    m.sender == Sender::Agent
                        && m.client_message_id.as_deref() == Some(cid)
                        && m.form.is_some() == input.form.is_some()
                })
                .cloned()
        {
            return Ok(PublishOutcome { thread: next_threads[idx].clone(), message: existing, deduplicated: true });
        }

        let target_thread_id = next_threads[idx].id.clone();
        let thread = &mut next_threads[idx];
        // Refresh canonical directory/mission link (session_id remains immutable).
        thread.target.directory = input.target.directory;
        if input.target.mission_id.is_some() {
            thread.target.mission_id = input.target.mission_id;
        }
        if let Some(title) = input.title {
            thread.title = title;
        }
        if let Some(label) = input.label {
            thread.label = Some(label);
        }

        let msg_id = new_id("dmsg_").map_err(|e| StoreError::Io(e.into()))?;
        let message = DirectMessage {
            id: msg_id,
            thread_id: thread.id.clone(),
            sender: Sender::Agent,
            kind: input.kind,
            text: input.text,
            files: Vec::new(),
            choices: input.choices,
            in_reply_to: None,
            choice_id: None,
            source_ref: input.source_ref,
            client_message_id: input.client_message_id,
            device_id: None,
            created_at: now_ms,
            delivery: None,
            form: input.form,
        };
        thread.messages.push(message.clone());
        trim_messages(&mut thread.messages);
        thread.unread_count = recompute_unread_count(thread);
        thread.needs_reply = recompute_needs_reply(&thread.messages);
        thread.updated_at = now_ms;

        let bytes = compact_to_budget(&mut next_threads, &target_thread_id, self.write_budget_bytes)?;
        self.persist_bytes(&bytes)?;
        let result_thread = next_threads
            .iter()
            .find(|t| t.id == target_thread_id)
            .cloned()
            .ok_or(StoreError::NotFound("Direct thread not found"))?;
        inner.threads = next_threads;
        Ok(PublishOutcome { thread: result_thread, message, deduplicated: false })
    }

    /// Records (or looks up) a human reply under its `client_message_id` and persists it as
    /// `Pending` with a stable OpenCode `msg_...` ID BEFORE any upstream POST is attempted.
    pub fn prepare_user_reply(
        &self,
        input: ReplyInput,
        files: Vec<MessageFile>,
        now_ms: u64,
    ) -> Result<PreparedReply, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let idx = inner
            .threads
            .iter()
            .position(|t| t.id == input.thread_id)
            .ok_or(StoreError::NotFound("Direct thread not found"))?;

        // Idempotency lookup: if this (thread_id, client_message_id) already exists, reuse it only
        // for a matching reply payload; refuse conflicting reuse so a new reply is never swallowed.
        if let Some(existing) = inner.threads[idx]
            .messages
            .iter()
            .find(|m| m.sender == Sender::User && m.client_message_id.as_deref() == Some(&input.client_message_id))
            .cloned()
        {
            if existing.text != input.text
                || existing.files != files
                || existing.in_reply_to != input.in_reply_to
                || existing.choice_id != input.choice_id
                || existing.source_ref != input.source_ref
            {
                return Err(StoreError::Conflict("clientMessageId was already used for a different reply"));
            }
            let choice_label = resolve_choice_label(
                &inner.threads[idx],
                existing.in_reply_to.as_deref(),
                existing.choice_id.as_deref(),
            );
            let already_delivered = existing.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered);
            let needs_reconcile =
                existing.delivery.as_ref().is_some_and(|d| d.attempts > 0 && d.status != DeliveryStatus::Delivered);
            return Ok(PreparedReply {
                thread: inner.threads[idx].clone(),
                message: existing,
                choice_label,
                already_delivered,
                needs_reconcile,
            });
        }

        // Validate in_reply_to & choice_id against thread messages.
        let mut choice_label: Option<String> = None;
        if let Some(ref target_msg_id) = input.in_reply_to {
            let target_msg = inner.threads[idx]
                .messages
                .iter()
                .find(|m| m.id == *target_msg_id && m.sender == Sender::Agent)
                .ok_or(StoreError::Invalid("inReplyTo does not match an agent message in this thread"))?;
            if let Some(ref cid) = input.choice_id {
                let choice = target_msg
                    .choices
                    .iter()
                    .find(|c| c.id == *cid)
                    .ok_or(StoreError::Invalid("choiceId does not match any choice on inReplyTo"))?;
                choice_label = Some(choice.label.clone());
            }
        } else if input.choice_id.is_some() {
            return Err(StoreError::Invalid("choiceId requires inReplyTo"));
        }

        let mut next_threads = inner.threads.clone();
        let target_thread_id = next_threads[idx].id.clone();
        let thread = &mut next_threads[idx];
        let msg_id = new_id("dmsg_").map_err(|e| StoreError::Io(e.into()))?;
        let opencode_message_id = new_opencode_message_id(now_ms).map_err(|e| StoreError::Io(e.into()))?;
        let message = DirectMessage {
            id: msg_id.clone(),
            thread_id: thread.id.clone(),
            sender: Sender::User,
            kind: MessageKind::Reply,
            text: input.text,
            files,
            choices: Vec::new(),
            in_reply_to: input.in_reply_to,
            choice_id: input.choice_id,
            source_ref: input.source_ref,
            client_message_id: Some(input.client_message_id),
            device_id: input.device_id,
            created_at: now_ms,
            delivery: Some(DeliveryState {
                status: DeliveryStatus::Pending,
                opencode_message_id,
                delivered_at: None,
                error: None,
                attempts: 0,
            }),
            form: None,
        };
        thread.messages.push(message.clone());
        trim_messages(&mut thread.messages);
        thread.last_read_message_id = Some(msg_id);
        thread.unread_count = recompute_unread_count(thread);
        thread.needs_reply = recompute_needs_reply(&thread.messages);
        thread.updated_at = now_ms;

        let bytes = compact_to_budget(&mut next_threads, &target_thread_id, self.write_budget_bytes)?;
        self.persist_bytes(&bytes)?;
        let result_thread = next_threads
            .iter()
            .find(|t| t.id == target_thread_id)
            .cloned()
            .ok_or(StoreError::NotFound("Direct thread not found"))?;
        inner.threads = next_threads;
        Ok(PreparedReply {
            thread: result_thread,
            message,
            choice_label,
            already_delivered: false,
            needs_reconcile: false,
        })
    }

    /// Marks a delivery attempt BEFORE dispatching the upstream HTTP POST so a crash mid-flight
    /// forces reconciliation on retry.
    pub fn record_delivery_attempt(&self, thread_id: &str, message_id: &str) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let mut next_threads = inner.threads.clone();
        let Some(thread) = next_threads.iter_mut().find(|t| t.id == thread_id) else {
            return Err(StoreError::NotFound("Direct thread not found"));
        };
        let Some(msg) = thread.messages.iter_mut().find(|m| m.id == message_id) else {
            return Err(StoreError::NotFound("Direct message not found"));
        };
        if let Some(delivery) = msg.delivery.as_mut() {
            delivery.attempts = delivery.attempts.saturating_add(1);
            delivery.status = DeliveryStatus::Pending;
            delivery.error = None;
        }
        self.persist(&next_threads)?;
        inner.threads = next_threads;
        Ok(())
    }

    pub fn finish_delivery(
        &self,
        thread_id: &str,
        message_id: &str,
        outcome: Result<u64, String>,
    ) -> Result<(DirectThread, DirectMessage), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let mut next_threads = inner.threads.clone();
        let idx = next_threads
            .iter()
            .position(|t| t.id == thread_id)
            .ok_or(StoreError::NotFound("Direct thread not found"))?;
        let msg = next_threads[idx]
            .messages
            .iter_mut()
            .find(|m| m.id == message_id)
            .ok_or(StoreError::NotFound("Direct message not found"))?;
        if let Some(delivery) = msg.delivery.as_mut() {
            match outcome {
                Ok(delivered_at) => {
                    delivery.status = DeliveryStatus::Delivered;
                    delivery.delivered_at = Some(delivered_at);
                    delivery.error = None;
                }
                Err(err) => {
                    delivery.status = DeliveryStatus::Failed;
                    delivery.error = Some(err);
                }
            }
        }
        let updated_msg = msg.clone();
        next_threads[idx].needs_reply = recompute_needs_reply(&next_threads[idx].messages);
        self.persist(&next_threads)?;
        let updated_thread = next_threads[idx].clone();
        inner.threads = next_threads;
        Ok((updated_thread, updated_msg))
    }

    pub fn mark_read(&self, thread_id: &str, message_id: Option<&str>) -> Result<(DirectThread, bool), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let mut next_threads = inner.threads.clone();
        let idx = next_threads
            .iter()
            .position(|t| t.id == thread_id)
            .ok_or(StoreError::NotFound("Direct thread not found"))?;
        let thread = &mut next_threads[idx];
        let target_pos = match message_id {
            Some(mid) => thread
                .messages
                .iter()
                .position(|m| m.id == mid)
                .ok_or(StoreError::Invalid("messageId not found in thread"))?,
            None => match thread.messages.len().checked_sub(1) {
                Some(last) => last,
                None => {
                    if thread.unread_count == 0 {
                        return Ok((thread.clone(), false));
                    }
                    thread.unread_count = 0;
                    self.persist(&next_threads)?;
                    let out = next_threads[idx].clone();
                    inner.threads = next_threads;
                    return Ok((out, true));
                }
            },
        };
        if let Some(current_pos) =
            thread.last_read_message_id.as_deref().and_then(|cur| thread.messages.iter().position(|m| m.id == cur))
            && current_pos >= target_pos
        {
            return Ok((thread.clone(), false));
        }
        let resolved_id = thread.messages[target_pos].id.clone();
        let remaining_unread = thread.messages[target_pos + 1..].iter().filter(|m| m.counts_as_unread()).count() as u32;
        thread.last_read_message_id = Some(resolved_id);
        thread.unread_count = remaining_unread;
        self.persist(&next_threads)?;
        let out = next_threads[idx].clone();
        inner.threads = next_threads;
        Ok((out, true))
    }

    /// `(session, form)` of every card still waiting for an answer.
    pub fn pending_forms(&self) -> Vec<(String, String)> {
        let mut slot = self.store.lock().unwrap();
        let Ok(inner) = self.load_locked(&mut slot) else { return Vec::new() };
        let messages = inner.threads.iter().flat_map(|thread| &thread.messages);
        messages
            .filter(|message| message.has_pending_form())
            .filter_map(|message| message.form.as_ref())
            .map(|form| (form.session_id.clone(), form.id.clone()))
            .collect()
    }

    pub fn form_card(&self, thread_id: &str, form_id: &str) -> Result<FormCard, StoreError> {
        let thread = self.get_thread(thread_id)?;
        let mut cards = thread.messages.into_iter().filter_map(|message| message.form);
        cards.find(|form| form.id == form_id).ok_or(StoreError::NotFound("Question not found"))
    }

    /// Records the end of a form; `None` when no card was waiting for it.
    pub fn settle_form(
        &self,
        form_id: &str,
        status: FormStatus,
        answer: Option<serde_json::Value>,
    ) -> Result<Option<DirectThread>, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let inner = self.load_locked(&mut slot)?;
        let waits = |message: &DirectMessage| {
            message.has_pending_form() && message.form.as_ref().is_some_and(|form| form.id == form_id)
        };
        let Some(idx) = inner.threads.iter().position(|thread| thread.messages.iter().any(waits)) else {
            return Ok(None);
        };
        let mut next_threads = inner.threads.clone();
        let thread = &mut next_threads[idx];
        if let Some(form) = thread.messages.iter_mut().find(|m| waits(m)).and_then(|m| m.form.as_mut()) {
            form.status = status;
            form.answer = answer;
        }
        thread.needs_reply = recompute_needs_reply(&thread.messages);
        thread.unread_count = recompute_unread_count(thread);
        let id = thread.id.clone();
        let bytes = compact_to_budget(&mut next_threads, &id, self.write_budget_bytes)?;
        self.persist_bytes(&bytes)?;
        let out = next_threads.iter().find(|thread| thread.id == id).cloned();
        inner.threads = next_threads;
        Ok(out)
    }

    /// Returns true if `message_id` in `thread_id` is still unread or awaiting a human reply
    /// (used by Web Push dispatch to suppress stale alerts after another device handled the thread).
    pub fn has_unhandled_message(&self, thread_id: &str, message_id: &str) -> bool {
        let mut slot = self.store.lock().unwrap();
        let Ok(inner) = self.load_locked(&mut slot) else { return false };
        let Some(thread) = inner.threads.iter().find(|t| t.id == thread_id) else { return false };
        let Some(msg_pos) = thread.messages.iter().position(|m| m.id == message_id && m.sender == Sender::Agent) else {
            return false;
        };
        let unread = match thread
            .last_read_message_id
            .as_deref()
            .and_then(|cur| thread.messages.iter().position(|m| m.id == cur))
        {
            Some(read_pos) => msg_pos > read_pos,
            None => true,
        };
        if !unread {
            return false;
        }
        if thread.messages[msg_pos].form.is_some() {
            return thread.messages[msg_pos].has_pending_form();
        }
        // If any delivered user reply arrived after `msg_pos`, treat as already handled.
        !thread.messages[msg_pos + 1..].iter().any(|m| {
            m.sender == Sender::User && m.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered)
        })
    }
}

fn recompute_needs_reply(messages: &[DirectMessage]) -> bool {
    // A form waits for its own answer; a message never settles it.
    if messages.iter().any(DirectMessage::has_pending_form) {
        return true;
    }
    let Some(last_ask_pos) =
        messages.iter().rposition(|m| m.sender == Sender::Agent && m.kind.expects_reply() && m.form.is_none())
    else {
        return false;
    };
    !messages[last_ask_pos + 1..]
        .iter()
        .any(|m| m.sender == Sender::User && m.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered))
}

fn resolve_choice_label(thread: &DirectThread, in_reply_to: Option<&str>, choice_id: Option<&str>) -> Option<String> {
    let (Some(msg_id), Some(cid)) = (in_reply_to, choice_id) else { return None };
    thread
        .messages
        .iter()
        .find(|m| m.id == msg_id)
        .and_then(|m| m.choices.iter().find(|c| c.id == cid))
        .map(|c| c.label.clone())
}

fn recompute_unread_count(thread: &DirectThread) -> u32 {
    let start = thread
        .last_read_message_id
        .as_deref()
        .and_then(|cur| thread.messages.iter().position(|m| m.id == cur))
        .map_or(0, |pos| pos + 1);
    thread.messages[start..].iter().filter(|m| m.counts_as_unread()).count() as u32
}

fn trim_messages(messages: &mut Vec<DirectMessage>) {
    if messages.len() > MAX_MESSAGES_PER_THREAD {
        let drop_count = messages.len() - MAX_MESSAGES_PER_THREAD;
        messages.drain(0..drop_count);
    }
}

fn evict_oldest_thread(threads: &mut Vec<DirectThread>, keep_id: Option<&str>) -> bool {
    let candidate = threads
        .iter()
        .enumerate()
        .filter(|(_, t)| keep_id.is_none_or(|id| t.id != id))
        .min_by_key(|(_, t)| (t.needs_reply, t.unread_count > 0, t.updated_at))
        .map(|(idx, _)| idx);
    if let Some(idx) = candidate {
        threads.remove(idx);
        true
    } else {
        false
    }
}

fn serialize_store(threads: &[DirectThread]) -> Result<Vec<u8>, StoreError> {
    #[derive(serde::Serialize)]
    struct StoreView<'a> {
        version: u32,
        threads: &'a [DirectThread],
    }
    serde_json::to_vec(&StoreView { version: STORE_VERSION, threads }).map_err(|e| StoreError::Io(e.to_string()))
}

fn compact_to_budget(threads: &mut Vec<DirectThread>, keep_id: &str, budget: usize) -> Result<Vec<u8>, StoreError> {
    loop {
        let bytes = serialize_store(threads)?;
        if bytes.len() <= budget {
            return Ok(bytes);
        }
        if evict_oldest_thread(threads, Some(keep_id)) {
            continue;
        }
        let Some(active) = threads.iter_mut().find(|t| t.id == keep_id) else {
            return Err(StoreError::Io("direct thread storage exceeds byte budget".into()));
        };
        if active.messages.len() <= 1 {
            return Err(StoreError::Io("direct thread exceeds storage budget".into()));
        }
        let drop_count = (active.messages.len() / 4).max(1).min(active.messages.len() - 1);
        active.messages.drain(0..drop_count);
        active.unread_count = recompute_unread_count(active);
        active.needs_reply = recompute_needs_reply(&active.messages);
    }
}
