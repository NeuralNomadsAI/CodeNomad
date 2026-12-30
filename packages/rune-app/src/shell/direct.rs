//! Direct channel ("Fil direct") state, SSE/HTTP synchronization, and actions.
mod alerts;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod alerts_tests;
pub(crate) mod call;
#[cfg(test)]
mod call_tests;
mod card;
#[cfg(test)]
mod chat_tests;
mod files;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod files_tests;
pub(crate) mod forms;
#[cfg(test)]
mod forms_tests;
mod images;
mod listen;
#[cfg(test)]
mod mobile_tests;
mod prompt;
mod push_conversation;
#[cfg(test)]
mod push_tests;
mod read;
mod reply;
mod sync;
#[cfg(test)]
mod sync_tests;
mod talk;
mod talk_engine;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod talk_tests;
#[cfg(test)]
mod tests;
mod view;
mod window;
#[cfg(test)]
mod window_tests;

use crate::{State, backend::Backend};
use codenomad_client::{
    Receiver,
    direct::{
        DeliveryStatus, DirectThread, DirectThreadSummary, Error, ReplyResponse, Sender, SourceRef,
    },
    push::{self, PushAlertKind, PushRouteTarget},
};
#[cfg(test)]
use codenomad_client::{
    bounded,
    direct::{DirectMessage, ReplyRequest},
};
use reply::{
    clear_sent, dispatch_reply, reply_target, retry_failed_message, submit_choice_reply,
    submit_draft_reply,
};
use rune::{Tx, edit::TextEdit};
use rune_theme_codenomad::{floating_window::FloatingWindow, shell::direct as theme};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

pub(crate) use images::poll_zoom;
pub(crate) use sync::poll;
use sync::{
    latest_unanswered_agent_message, needs_read_up_to, now_epoch_ms, sort_summaries,
    summary_from_thread,
};
pub(crate) use view::{direct_entry, entry, layers, open_inbox};
pub(crate) use window::shutdown;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum View {
    Inbox,
    Thread(String),
}

pub(super) struct InFlightList {
    pub(super) generation: u64,
    pub(super) rx: Receiver<Result<Vec<DirectThreadSummary>, Error>>,
    pub(super) _cancel: codenomad_client::Sender<()>,
}

pub(super) struct InFlightThread {
    pub(super) generation: u64,
    pub(super) thread_id: String,
    pub(super) rx: Receiver<Result<DirectThread, Error>>,
    pub(super) _cancel: codenomad_client::Sender<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingDraftRetry {
    pub(super) text: String,
    pub(super) in_reply_to: Option<String>,
    pub(super) source_ref: Option<SourceRef>,
    pub(super) client_message_id: String,
    /// The talk wrote words beside this text in the field.
    pub(super) followed: bool,
}

pub(super) struct InFlightSend {
    pub(super) generation: u64,
    pub(super) client_message_id: String,
    pub(super) draft_text: Option<String>,
    /// A spoken reply, for the field if its request fails.
    pub(super) spoken: Option<PendingDraftRetry>,
    pub(super) choice_key: Option<(String, String, String)>,
    pub(super) rx: Receiver<Result<ReplyResponse, Error>>,
}

pub(super) struct InFlightRead {
    pub(super) generation: u64,
    pub(super) thread_id: String,
    pub(super) revision: u64,
    pub(super) rx: Receiver<Result<DirectThread, Error>>,
}

pub(crate) struct Host {
    pub(super) opened: bool,
    pub(super) view: View,
    pub(super) filter: theme::Filter,
    pub(super) query: TextEdit,
    pub(super) viewport: (f32, f32),
    pub(super) floating: FloatingWindow,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    native: window::NativeWindow,
    pub(super) bound: Option<Backend>,
    pub(super) generation: u64,
    pub(super) threads: Vec<DirectThreadSummary>,
    pub(super) details: HashMap<String, DirectThread>,
    /// Threads kept from a former connection and not read since.
    pub(super) unread: HashSet<String>,
    pub(super) thread_revisions: HashMap<String, u64>,
    pub(super) drafts: HashMap<String, TextEdit>,
    /// Replies being written for a server which is away, by its identity.
    kept: HashMap<String, HashMap<String, TextEdit>>,
    kept_files: HashMap<String, HashMap<String, crate::composer::draft::Draft>>,
    files: files::Files,
    images: images::Images,
    pub(crate) forms: forms::Forms,
    pub(super) call: call::Call,
    /// The microphone of the open thread, while it is on.
    pub(super) talk: Option<Box<talk::Talk>>,
    /// Tracks the last message ID actually rendered in Thread view so `mark_read` never marks
    /// messages that were not yet shown to the user.
    pub(super) rendered_last_message: RefCell<Option<(String, String)>>,
    pub(super) read_wake_sent: RefCell<Option<(String, String)>>,
    pub(super) last_read_sent: HashMap<String, String>,
    pub(super) list_dirty: bool,
    pub(super) list_loaded: bool,
    pub(super) list_error: bool,
    pub(super) list_in_flight: Option<InFlightList>,
    pub(super) thread_dirty: Option<String>,
    pub(super) thread_error: Option<String>,
    pub(super) thread_in_flight: Option<InFlightThread>,
    pub(super) send_in_flight: HashMap<String, InFlightSend>,
    pub(super) send_error: Option<(String, &'static str)>,
    pub(super) pending_retry_client_id: HashMap<String, PendingDraftRetry>,
    pub(super) pending_choice_client_id: HashMap<(String, String, String), String>,
    pub(super) read_in_flight: Option<InFlightRead>,
    pub(super) alerts: alerts::Alerts,
    pub(super) pending_push_route: Option<String>,
    pub(super) push_route_in_flight:
        Option<(u64, Receiver<Result<Option<PushRouteTarget>, push::Error>>)>,
    push_conversation: Option<push_conversation::Goal>,
    /// When the alert being followed was tapped.
    push_tapped: Option<codenomad_client::runtime::Instant>,
    reply_seq: u64,
    pub(super) empty_draft: TextEdit,
    #[cfg(test)]
    pub(super) test_read_requests: Vec<(String, Option<String>)>,
    #[cfg(test)]
    pub(super) test_reply_requests: Vec<(String, ReplyRequest)>,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            opened: false,
            view: View::Inbox,
            filter: theme::Filter::All,
            query: TextEdit::new(""),
            viewport: (0.0, 0.0),
            floating: FloatingWindow::default(),
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            native: window::NativeWindow::default(),
            bound: None,
            generation: 0,
            threads: Vec::new(),
            details: HashMap::new(),
            unread: HashSet::new(),
            thread_revisions: HashMap::new(),
            kept: HashMap::new(),
            kept_files: HashMap::new(),
            drafts: HashMap::new(),
            files: files::Files::default(),
            images: images::Images::default(),
            forms: forms::Forms::default(),
            call: call::Call::default(),
            talk: None,
            rendered_last_message: RefCell::new(None),
            read_wake_sent: RefCell::new(None),
            last_read_sent: HashMap::new(),
            list_dirty: false,
            list_loaded: false,
            list_error: false,
            list_in_flight: None,
            thread_dirty: None,
            thread_error: None,
            thread_in_flight: None,
            send_in_flight: HashMap::new(),
            send_error: None,
            pending_retry_client_id: HashMap::new(),
            pending_choice_client_id: HashMap::new(),
            read_in_flight: None,
            alerts: Default::default(),
            pending_push_route: None,
            push_route_in_flight: None,
            push_conversation: None,
            push_tapped: None,
            reply_seq: 0,
            empty_draft: TextEdit::new(""),
            #[cfg(test)]
            test_read_requests: Vec::new(),
            #[cfg(test)]
            test_reply_requests: Vec::new(),
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture_loading(s: &State) -> bool {
    s.shell.direct.list_dirty || s.shell.direct.list_in_flight.is_some()
}

pub(crate) fn is_open(s: &State) -> bool {
    s.shell.direct.opened
}

pub(crate) fn stop_talking(s: &mut State) {
    talk::end(s);
}

pub(crate) fn is_talking(s: &State) -> bool {
    s.shell.direct.talk.is_some()
}

pub(crate) fn blocks_shell_shortcuts(s: &State) -> bool {
    s.shell.direct.opened && !window::is_hosting(s)
}

pub(crate) fn is_composing(s: &State) -> bool {
    if !blocks_shell_shortcuts(s) {
        return false;
    }
    match s.shell.direct.view {
        View::Inbox => s.shell.direct.query.is_composing(),
        View::Thread(_) => {
            s.shell.direct.forms.is_composing()
                || s.shell
                    .direct
                    .active_draft()
                    .is_some_and(TextEdit::is_composing)
        }
    }
}

pub(crate) fn unread_count(s: &State) -> usize {
    s.shell
        .direct
        .threads
        .iter()
        .map(|t| t.unread_count as usize)
        .sum()
}

pub(crate) fn measure(s: &mut State, bounds: [f32; 4], _tx: &mut Tx) -> bool {
    let host_changed = s.shell.direct.floating.set_host_bounds(bounds);
    let next = (bounds[2], bounds[3]);
    let size_changed = (s.shell.direct.viewport.0 - next.0).abs() >= 0.5
        || (s.shell.direct.viewport.1 - next.1).abs() >= 0.5;
    if size_changed {
        s.shell.direct.viewport = next;
    }
    (host_changed || size_changed) && s.shell.direct.opened
}

pub(crate) fn invalidate(s: &mut State, thread_id: Option<&str>) {
    s.shell.direct.list_dirty = active_backend(s).is_some();
    if let Some(tid) = thread_id {
        s.shell.direct.bump_thread_revision(tid);
        s.shell.direct.last_read_sent.remove(tid);
    } else {
        let keys: Vec<String> = s.shell.direct.thread_revisions.keys().cloned().collect();
        for key in keys {
            s.shell.direct.bump_thread_revision(&key);
        }
        s.shell.direct.last_read_sent.clear();
    }
    if active_backend(s).is_some()
        && let View::Thread(active) = &s.shell.direct.view
        && thread_id.is_none_or(|id| id == active)
    {
        s.shell.direct.thread_dirty = Some(active.clone());
    }
}

#[cfg(test)]
pub(crate) fn draft_text(s: &State) -> String {
    let draft = s.shell.direct.active_draft();
    draft.map_or_else(String::new, |d| d.text.clone())
}

pub(crate) fn active_backend(s: &State) -> Option<Backend> {
    s.screen
        .launcher()
        .and_then(|l| l.connection.clone())
        .or_else(|| crate::settings::bound_backend(s))
}

pub(super) fn bound_active_backend(s: &State) -> Option<Backend> {
    let bound = s.shell.direct.bound.as_ref()?;
    let active = active_backend(s)?;
    bound
        .client
        .same_connection(&active.client)
        .then_some(active)
}

impl Host {
    #[cfg(test)]
    pub(crate) fn kept_reply(&self, thread_id: &str) -> Option<&str> {
        self.drafts.get(thread_id).map(|draft| draft.text.as_str())
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn kept_files_count(&self, thread_id: &str) -> usize {
        self.files.field(thread_id).len()
    }

    pub(super) fn active_draft(&self) -> Option<&TextEdit> {
        let View::Thread(id) = &self.view else {
            return None;
        };
        self.drafts.get(id)
    }

    pub(super) fn active_draft_mut(&mut self) -> &mut TextEdit {
        let View::Thread(id) = &self.view else {
            return &mut self.empty_draft;
        };
        let key = id.clone();
        self.drafts.entry(key).or_insert_with(|| TextEdit::new(""))
    }

    pub(super) fn is_loading_list(&self) -> bool {
        self.bound.is_some()
            && !self.list_loaded
            && (self.list_in_flight.is_some() || self.list_dirty)
    }

    pub(super) fn is_sending(&self, thread_id: &str) -> bool {
        self.send_in_flight.contains_key(thread_id)
    }

    /// Wakes the runtime once after `view()` renders an unread message tail so `poll()` can
    /// dispatch `POST /api/direct/threads/{id}/read` on the immediately following tick.
    pub(super) fn maybe_wake_for_read(
        &self,
        thread: &DirectThread,
        displayed_mid: &str,
        wake: &codenomad_client::Wake,
    ) {
        if self.read_in_flight.is_some()
            || !needs_read_up_to(thread, displayed_mid)
            || self
                .last_read_sent
                .get(&thread.id)
                .is_some_and(|sent| sent == displayed_mid)
        {
            return;
        }
        let target = (thread.id.clone(), displayed_mid.to_owned());
        let mut wake_slot = self.read_wake_sent.borrow_mut();
        if wake_slot.as_ref() != Some(&target) {
            *wake_slot = Some(target);
            drop(wake_slot);
            wake();
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn clear_pending_push_route(&mut self) {
        self.pending_push_route = None;
        self.push_route_in_flight = None;
        self.push_conversation = None;
        #[cfg(target_arch = "wasm32")]
        crate::platform::push_web::clear_route_queue();
    }

    fn reset_for_backend(&mut self, next: Option<Backend>) {
        let leaving_backend = self.bound.is_some();
        self.generation = self.generation.wrapping_add(1);
        // A reply being written waits for its server, and is never offered to another one.
        let mut drafts = std::mem::take(&mut self.drafts);
        drafts.retain(|_, draft| !draft.text.is_empty());
        let files = self.files.take_fields();
        // A connection keeps the identity it first proved, even once another server answers it.
        if let Some(server) = self.bound.as_ref().and_then(|b| b.client.server_identity()) {
            if !drafts.is_empty() {
                self.kept
                    .entry(server.to_owned())
                    .or_default()
                    .extend(drafts);
            }
            if !files.is_empty() {
                self.kept_files
                    .entry(server.to_owned())
                    .or_default()
                    .extend(files);
            }
        }
        self.bound = next;
        self.files = files::Files::default();
        self.restore_kept();
        self.query = TextEdit::new("");
        self.view = View::Inbox;
        self.threads.clear();
        self.details.clear();
        self.thread_revisions.clear();
        self.images.clear();
        self.forms = forms::Forms::default();
        self.call = call::Call::default();
        self.talk = None;
        self.last_read_sent.clear();
        self.rendered_last_message.borrow_mut().take();
        self.read_wake_sent.borrow_mut().take();
        self.list_loaded = false;
        self.list_error = false;
        self.list_in_flight = None;
        self.thread_dirty = None;
        self.thread_error = None;
        self.thread_in_flight = None;
        self.send_in_flight.clear();
        self.send_error = None;
        self.pending_retry_client_id.clear();
        self.pending_choice_client_id.clear();
        self.read_in_flight = None;
        self.push_route_in_flight = None;
        if leaving_backend {
            self.pending_push_route = None;
            self.push_conversation = None;
        }
        self.list_dirty = self.bound.is_some();
    }

    /// The replies kept for the bound server come back once it is trusted.
    fn restore_kept(&mut self) {
        if let Some(bound) = self.bound.as_ref().filter(|b| b.same_server(b))
            && let Some(server) = bound.client.server_identity()
        {
            if let Some(kept) = self.kept.remove(server) {
                self.drafts.extend(kept);
            }
            if let Some(kept_files) = self.kept_files.remove(server) {
                self.files.restore_fields(kept_files);
            }
        }
    }

    /// The same local server under a renewed sign-in: the view and the replies being written stay,
    /// and lists are read again. A reply still in flight keeps its ID for its retry.
    fn renew_backend(&mut self, next: Option<Backend>) {
        self.generation = self.generation.wrapping_add(1);
        self.bound = next;
        self.restore_kept();
        self.list_in_flight = None;
        self.list_error = false;
        self.thread_in_flight = None;
        self.thread_error = None;
        // A read mark which never arrived is sent again.
        if let Some(read) = self.read_in_flight.take() {
            self.last_read_sent.remove(&read.thread_id);
        }
        self.call = call::Call::default();
        self.push_route_in_flight = None;
        self.forms.drop_flights();
        self.images.drop_flights();
        // Nothing answers a question before its thread is read again.
        self.unread = self.details.keys().cloned().collect();
        self.list_dirty = true;
        if let View::Thread(id) = &self.view {
            self.thread_dirty = Some(id.clone());
        }
    }

    fn bump_thread_revision(&mut self, thread_id: &str) {
        let rev = self
            .thread_revisions
            .entry(thread_id.to_owned())
            .or_insert(0);
        *rev = rev.wrapping_add(1);
    }

    fn apply_thread(&mut self, mut thread: DirectThread) {
        if let Some(known) = self.details.get(&thread.id) {
            forms::keep_settled(&mut thread, known);
        }
        let summary = summary_from_thread(&thread);
        if let Some(slot) = self.threads.iter_mut().find(|t| t.id == summary.id) {
            *slot = summary;
        } else {
            self.threads.push(summary);
        }
        sort_summaries(&mut self.threads);
        let tid = thread.id.clone();
        self.unread.remove(&tid);
        self.forms.sync(&thread);
        self.details.insert(tid.clone(), thread);
        self.bump_thread_revision(&tid);
        self.list_loaded = true;
        self.list_error = false;
        self.reconcile_pending_with_cached_thread(&tid);
    }

    pub(super) fn reconcile_pending_with_cached_thread(&mut self, thread_id: &str) {
        // Delivered is not yet readable while OpenCode queues the message: keep its images.
        for message in self
            .details
            .get(thread_id)
            .into_iter()
            .flat_map(|t| &t.messages)
        {
            let (Some(id), Some(delivery)) = (&message.client_message_id, &message.delivery) else {
                continue;
            };
            let sent = self.files.sent(id);
            if !sent.is_empty() {
                self.images
                    .hold(thread_id, &delivery.opencode_message_id, sent);
            }
        }
        if self.is_sending(thread_id) {
            return;
        }
        let Some(thread) = self.details.get(thread_id) else {
            return;
        };
        if let Some(pending) = self.pending_retry_client_id.get(thread_id)
            && let Some(recorded) = thread.messages.iter().find(|m| {
                m.sender == Sender::User
                    && m.client_message_id.as_deref() == Some(pending.client_message_id.as_str())
            })
        {
            let status = recorded.delivery.as_ref().map(|d| d.status);
            if status != Some(DeliveryStatus::Pending) {
                let delivered = status != Some(DeliveryStatus::Failed);
                if let Some(pending) = self.pending_retry_client_id.remove(thread_id) {
                    if let Some(draft) = self.drafts.get_mut(thread_id) {
                        clear_sent(draft, &pending);
                    }
                    self.files.clear_sent(thread_id, &pending.client_message_id);
                }
                if delivered
                    && self
                        .send_error
                        .as_ref()
                        .is_some_and(|(id, _)| id == thread_id)
                {
                    self.send_error = None;
                }
            }
        }
        self.pending_choice_client_id.retain(|(tid, _, _), cid| {
            if tid != thread_id {
                return true;
            }
            !thread.messages.iter().any(|m| {
                m.sender == Sender::User
                    && m.client_message_id.as_deref() == Some(cid.as_str())
                    && m.delivery
                        .as_ref()
                        .is_none_or(|d| d.status == DeliveryStatus::Delivered)
            })
        });
        // A sent reply's files serve the field's retry, or its undelivered message's.
        let pending = self
            .pending_retry_client_id
            .get(thread_id)
            .map(|pending| pending.client_message_id.as_str());
        self.files.retain_sent(thread_id, |id| {
            pending == Some(id)
                || thread.messages.iter().any(|m| {
                    m.client_message_id.as_deref() == Some(id)
                        && m.delivery
                            .as_ref()
                            .is_some_and(|d| d.status != DeliveryStatus::Delivered)
                })
        });
    }

    fn prune_to_live_threads(&mut self) {
        let live: HashSet<&str> = self.threads.iter().map(|t| t.id.as_str()).collect();
        let active_tid = match &self.view {
            View::Thread(id) => Some(id.as_str()),
            View::Inbox => None,
        };
        let keep = |id: &str| live.contains(id) || active_tid == Some(id);
        self.details.retain(|id, _| keep(id));
        self.thread_revisions.retain(|id, _| keep(id));
        self.last_read_sent.retain(|id, _| keep(id));
        self.pending_retry_client_id.retain(|id, _| keep(id));
        self.pending_choice_client_id
            .retain(|(id, _, _), _| keep(id));
        self.drafts
            .retain(|id, edit| keep(id) && (!edit.text.is_empty() || active_tid == Some(id)));
        self.files.retain_threads(keep);
        self.images.retain_threads(keep);
    }

    fn next_client_message_id(&mut self, backend: &Backend) -> String {
        self.reply_seq = self.reply_seq.wrapping_add(1);
        let prefix: String = backend
            .client_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .take(24)
            .collect();
        let prefix = if prefix.is_empty() { "ui" } else { &prefix };
        format!("cn-{prefix}-{}-{}", now_epoch_ms(), self.reply_seq)
    }
}

pub(super) fn open_from_push(s: &mut State, target: PushRouteTarget, tx: &mut Tx) {
    crate::shell::Panels::dismiss_outside(s, tx);
    s.command_palette.dismiss();
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    crate::settings::close_web(s);
    match target.kind {
        PushAlertKind::DirectMessage => {
            s.shell.direct.opened = true;
            if active_backend(s).is_some() {
                s.shell.direct.list_dirty = true;
            }
            window::open_or_focus(s, tx);
            if let Some(tid) = target.thread_id {
                open_thread_with_focus(s, tid, !window::is_hosting(s), tx);
            } else {
                s.shell.direct.view = View::Inbox;
                if !window::is_hosting(s) {
                    tx.focus_when_shown(theme::CLOSE_KEY, tx.focus_visible());
                }
                tx.instant();
            }
        }
        PushAlertKind::NeedsInput | PushAlertKind::SessionDone => {
            if let Some(tid) = target.thread_id {
                s.shell.direct.opened = true;
                if active_backend(s).is_some() {
                    s.shell.direct.list_dirty = true;
                }
                window::open_or_focus(s, tx);
                open_thread_with_focus(s, tid, !window::is_hosting(s), tx);
            } else {
                s.shell.direct.opened = false;
                window::hide(s);
                match (target.directory, target.session_id) {
                    (Some(directory), Some(session)) => {
                        push_conversation::start(s, directory, session, None);
                    }
                    _ => crate::shell::notifications::open_history(s, tx),
                }
            }
        }
    }
}

fn link_kind(s: &State, href: &str) -> Option<crate::links::Kind> {
    let direct = &s.shell.direct;
    let has_thread = matches!(&direct.view, View::Thread(id) if direct.details.contains_key(id));
    if let Some(url) = crate::links::openable_http(href) {
        // The thread supplies its conversation even from the launcher.
        return Some(crate::links::Kind::Web {
            preview: has_thread && crate::links::previewable(s, &url),
        });
    }
    if !has_thread {
        return None;
    }
    let local = s
        .screen
        .launcher()
        .is_some_and(|l| l.local_connection() && !l.authentication_required);
    crate::chat::links::file_kind(href, local)
}

fn follow_link(s: &mut State, href: &str, external: bool, tx: &mut Tx) {
    let needs_conversation = match link_kind(s, href) {
        Some(crate::links::Kind::Web { preview }) => preview && !external,
        Some(_) => true,
        None => false,
    };
    if !needs_conversation {
        crate::links::open_external(href, tx);
        return;
    }
    let direct = &s.shell.direct;
    let View::Thread(id) = &direct.view else {
        return;
    };
    let Some(thread) = direct.details.get(id) else {
        return;
    };
    let target = thread.target.clone();
    view::close(s, tx);
    push_conversation::start(
        s,
        target.directory,
        target.session_id,
        Some((href.into(), external)),
    );
}

pub(super) fn open_thread(s: &mut State, thread_id: String, tx: &mut Tx) {
    open_thread_with_focus(s, thread_id, true, tx);
}

fn open_thread_with_focus(s: &mut State, thread_id: String, focus_back: bool, tx: &mut Tx) {
    if s.shell
        .direct
        .thread_in_flight
        .as_ref()
        .is_some_and(|flight| flight.thread_id != thread_id)
    {
        s.shell.direct.thread_in_flight = None;
    }
    s.shell.direct.view = View::Thread(thread_id.clone());
    s.shell.direct.images.reopen();
    s.shell.direct.thread_error = None;
    s.shell.direct.send_error = None;
    s.shell.direct.last_read_sent.remove(&thread_id);
    s.shell.direct.rendered_last_message.borrow_mut().take();
    s.shell.direct.read_wake_sent.borrow_mut().take();
    if active_backend(s).is_some() {
        s.shell.direct.thread_dirty = Some(thread_id);
    }
    if focus_back {
        tx.focus_when_shown(theme::BACK_KEY, tx.focus_visible());
    }
    tx.instant();
}

pub(super) fn back_to_inbox(s: &mut State, tx: &mut Tx) {
    let prev = match std::mem::replace(&mut s.shell.direct.view, View::Inbox) {
        View::Thread(id) => Some(id),
        View::Inbox => None,
    };
    s.shell.direct.thread_dirty = None;
    s.shell.direct.thread_in_flight = None;
    s.shell.direct.thread_error = None;
    s.shell.direct.rendered_last_message.borrow_mut().take();
    s.shell.direct.read_wake_sent.borrow_mut().take();
    if let Some(id) = prev {
        tx.focus_when_shown(format!("direct-thread-row-{id}"), tx.focus_visible());
    } else if !window::is_hosting(s) {
        tx.focus_when_shown(theme::CLOSE_KEY, tx.focus_visible());
    }
    tx.instant();
}

pub(super) fn request_reload(s: &mut State, tx: &mut Tx) {
    s.shell.direct.list_error = false;
    s.shell.direct.last_read_sent.clear();
    let has_backend = active_backend(s).is_some();
    s.shell.direct.list_dirty = has_backend;
    if let View::Thread(id) = &s.shell.direct.view {
        s.shell.direct.thread_error = None;
        if has_backend {
            s.shell.direct.thread_dirty = Some(id.clone());
        }
    }
    tx.instant();
}
