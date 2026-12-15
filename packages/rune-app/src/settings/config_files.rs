use super::{Preferences, ServerOwner};
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{Receiver, Sender, bounded, settings::config_files as api};
use rune::{El, TextEdit, Waker, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings as chrome,
};
mod syntax;

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

enum WriteOutcome {
    Saved(String, Option<String>),
    Conflict,
    Refused,
    Uncertain(Uncertainty),
}

enum Uncertainty {
    Unknown,
    Conflict,
    PartialWrite,
}

#[derive(Clone)]
struct PendingDraft {
    path: Option<String>,
    contents: String,
}

impl PendingDraft {
    fn same_file(&self, content: &api::Content) -> bool {
        self.path
            .as_deref()
            .is_some_and(|path| content.path.as_deref() == Some(path))
    }

    fn confirmed_by(&self, content: &api::Content) -> bool {
        self.same_file(content) && content.has_exact_contents(self.contents.as_bytes())
    }
}

#[derive(Default)]
pub(super) struct Editor {
    authority: Arc<AtomicU64>,
    owner: Option<ServerOwner>,
    files: Option<Vec<api::File>>,
    active: Option<usize>,
    original: Option<String>,
    version: Option<String>,
    resolved_path: Option<String>,
    draft: TextEdit,
    exists: bool,
    crlf: bool,
    syntax_line: Option<usize>,
    read: Option<(Stamp, Sender<()>, Receiver<Read>)>,
    write: Option<(String, PendingDraft, Receiver<WriteOutcome>)>,
    unconfirmed_writes: std::collections::BTreeMap<String, PendingDraft>,
    unconfirmed_baseline: bool,
    goal: Option<usize>,
    confirm: Option<usize>,
    notice: Option<&'static str>,
    saved_notice: bool,
    last_stamp: Option<Stamp>,
    verified_stamp: Option<Stamp>,
    reverify: bool,
    conflict: bool,
    picker_open: bool,
    server: super::opencode::remote::State,
}

type Stamp = (u64, u64, u64);

enum Read {
    List(Option<Vec<api::File>>),
    Content(usize, Option<api::Content>),
    Verify(usize, Option<api::Content>),
    Unverified,
}

enum ReadKind {
    List,
    Content(usize, String),
    Verify(usize, String),
}

impl Editor {
    pub fn dirty(&self) -> bool {
        self.original
            .as_ref()
            .is_some_and(|saved| saved != &self.draft.text)
    }

    pub fn busy(&self) -> bool {
        self.write.is_some()
    }

    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub fn has_unconfirmed_write(&self) -> bool {
        self.busy() || !self.unconfirmed_writes.is_empty()
    }

    #[cfg(any(mobile, test))]
    pub fn acknowledge_unconfirmed_write(&mut self) {
        self.unconfirmed_writes.clear();
        self.unconfirmed_baseline = false;
    }

    #[cfg(test)]
    pub(crate) fn seed_dirty_unconfirmed_for_test(
        &mut self,
        file_id: &str,
        original: &str,
        submitted: &str,
    ) {
        self.original = Some(original.to_owned());
        self.draft = TextEdit::new(submitted);
        self.unconfirmed_writes.insert(
            file_id.to_owned(),
            PendingDraft {
                path: None,
                contents: submitted.to_owned(),
            },
        );
    }

    pub fn discard_draft(&mut self) {
        if let Some(original) = &self.original {
            self.draft = TextEdit::new(original);
        } else {
            self.active = None;
            self.draft = TextEdit::new("");
        }
        self.confirm = None;
        self.notice = None;
        self.saved_notice = false;
        self.diagnose();
    }

    pub fn suspend(&mut self) {
        self.read = None;
        self.goal = None;
        self.confirm = None;
        self.picker_open = false;
        self.server.dismiss_picker();
    }

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub fn dismiss_picker(&mut self) -> bool {
        self.server.dismiss_picker()
    }

    fn active_backend<'a>(&'a self, prefs: &'a Preferences) -> Option<&'a Backend> {
        if self.server.is_local() {
            prefs.backend.as_ref()
        } else {
            self.server.backend()
        }
    }

    pub fn has_editor(&self) -> bool {
        self.active.is_some() || self.dirty()
    }

    fn current_stamp(prefs: &Preferences, backend: &Backend) -> Stamp {
        (
            prefs.authority_handle().load(Ordering::SeqCst),
            backend.client.drop_generation(),
            backend.client.stream_drop_epoch(),
        )
    }

    pub fn can_write(&self, prefs: &Preferences) -> bool {
        !self.reverify
            && !self.conflict
            && prefs.can_retry()
            && !prefs.transport_lost()
            && self.active_backend(prefs).is_some_and(|backend| {
                self.owner
                    .as_ref()
                    .is_some_and(|owner| owner.verified_for_write(backend))
                    && (self.active.is_none()
                        || self.verified_stamp == Some(Self::current_stamp(prefs, backend)))
            })
    }

    fn preserve_draft_on_reconnect(&self) -> bool {
        self.dirty() || self.busy() || self.unconfirmed_baseline
    }

    #[cfg(any(test, target_arch = "wasm32", mobile))]
    pub fn poll(&mut self, prefs: &Preferences, wake: &Waker, visible: bool) -> bool {
        self.poll_with_servers(
            prefs,
            super::opencode::remote::ServersSupport::Unsupported,
            wake,
            visible,
        )
    }

    pub(super) fn poll_with_servers(
        &mut self,
        prefs: &Preferences,
        servers_support: super::opencode::remote::ServersSupport,
        wake: &Waker,
        visible: bool,
    ) -> bool {
        let mut changed = if visible {
            self.server.sync(prefs, servers_support, wake)
        } else {
            false
        };
        let target_backend = self.active_backend(prefs).cloned();
        if let Some(backend) = target_backend.as_ref()
            && let Some(owner) = self.owner.as_mut()
        {
            if owner.same_backend_server(backend) {
                if owner.adopt_same_server(backend) {
                    // Re-authenticated to the same server: preserve loaded files and unsaved edits,
                    // cancelling reads and invalidating the baseline stamp so clean files reload
                    // and dirty drafts run a non-destructive baseline check before any PUT.
                    self.authority.fetch_add(1, Ordering::SeqCst);
                    self.read = None;
                    self.verified_stamp = None;
                    self.last_stamp = None;
                    self.saved_notice = false;
                    if let Some(index) = self.active {
                        self.conflict = false;
                        self.notice = None;
                        if self.preserve_draft_on_reconnect() {
                            self.goal = None;
                            self.reverify = true;
                        } else {
                            self.reverify = false;
                            self.goal = Some(index);
                        }
                    }
                    changed = true;
                }
            } else {
                self.authority.fetch_add(1, Ordering::SeqCst);
                let authority = self.authority.clone();
                let server = std::mem::take(&mut self.server);
                *self = Self {
                    authority,
                    server,
                    owner: Some(ServerOwner::from_backend(backend)),
                    ..Self::default()
                };
                changed = true;
            }
        }
        // Drain in-flight saves even while authentication/transport is down so busy() never
        // locks Preferences open; a foreign owner adoption above already dropped stale writes.
        if let Some((file_id, payload, inbox)) = self.write.as_ref() {
            let file_id = file_id.clone();
            let payload = payload.clone();
            match inbox.try_recv() {
                Ok(WriteOutcome::Saved(draft, version)) => {
                    self.write = None;
                    self.unconfirmed_writes.remove(&file_id);
                    self.unconfirmed_baseline = false;
                    self.original = Some(draft);
                    self.version = version;
                    self.exists = true;
                    self.notice = None;
                    self.saved_notice = true;
                    changed = true;
                }
                Ok(WriteOutcome::Conflict) => {
                    self.write = None;
                    self.show_conflict();
                    changed = true;
                }
                Ok(WriteOutcome::Refused) => {
                    self.write = None;
                    self.saved_notice = false;
                    self.notice = Some("settings.configFiles.errors.save");
                    changed = true;
                }
                Ok(WriteOutcome::Uncertain(reason)) => {
                    self.write = None;
                    self.unconfirmed_writes.insert(file_id, payload);
                    self.unconfirmed_baseline = true;
                    self.saved_notice = false;
                    match reason {
                        Uncertainty::Conflict => self.show_conflict(),
                        Uncertainty::Unknown => {
                            self.notice = Some("settings.configFiles.errors.save")
                        }
                        Uncertainty::PartialWrite => {
                            self.notice = Some("settings.configFiles.errors.partialWrite")
                        }
                    }
                    changed = true;
                }
                Err(_) if inbox.is_closed() => {
                    self.write = None;
                    self.unconfirmed_writes.insert(file_id, payload);
                    self.unconfirmed_baseline = true;
                    self.saved_notice = false;
                    self.notice = Some("settings.configFiles.errors.save");
                    changed = true;
                }
                Err(_) => {}
            }
        }
        let Some(backend) = target_backend.as_ref().filter(|_| prefs.can_retry()) else {
            self.suspend();
            return changed;
        };
        if !visible {
            self.suspend();
            return changed;
        }
        self.owner
            .get_or_insert_with(|| ServerOwner::from_backend(backend));
        if prefs.transport_lost() || !ServerOwner::backend_verified(backend) {
            if self.read.take().is_some() || self.goal.take().is_some() {
                changed = true;
            }
            return changed;
        }
        let stamp = Self::current_stamp(prefs, backend);
        let stamp_changed = self.last_stamp != Some(stamp);
        if stamp_changed {
            self.last_stamp = Some(stamp);
            self.saved_notice = false;
            if let Some(index) = self.active
                && self.verified_stamp != Some(stamp)
                && !self.busy()
            {
                self.notice = None;
                if self.preserve_draft_on_reconnect() {
                    self.goal = None;
                    self.reverify = true;
                    self.conflict = false;
                } else {
                    self.reverify = false;
                    self.conflict = false;
                    self.goal = Some(index);
                }
                changed = true;
            }
        } else if let Some(index) = self.active
            && self.verified_stamp != Some(stamp)
            && !self.busy()
        {
            if self.preserve_draft_on_reconnect() {
                if !self.reverify && !self.conflict {
                    self.goal = None;
                    self.reverify = true;
                    self.notice = None;
                    changed = true;
                }
            } else if self.goal.is_none() && self.read.is_none() && self.notice.is_none() {
                self.reverify = false;
                self.conflict = false;
                self.goal = Some(index);
                changed = true;
            }
        }
        if let Some((read_stamp, _, inbox)) = self.read.as_ref() {
            if *read_stamp != stamp {
                self.read = None;
                changed = true;
            } else {
                match inbox.try_recv() {
                    Ok(result) => {
                        self.read = None;
                        let still_verified = !prefs.transport_lost()
                            && ServerOwner::backend_verified(backend)
                            && self
                                .owner
                                .as_ref()
                                .is_some_and(|owner| owner.same_backend_server(backend));
                        if !still_verified || matches!(result, Read::Unverified) {
                            self.goal = None;
                        } else {
                            match result {
                                Read::List(Some(files)) => {
                                    self.goal = (!files.is_empty()).then_some(0);
                                    self.files = Some(files);
                                }
                                Read::List(None) => {
                                    self.notice = Some("settings.configFiles.errors.loadList");
                                }
                                Read::Content(index, Some(content)) => {
                                    if self.goal == Some(index) {
                                        self.goal = None;
                                    }
                                    if let Some(file) =
                                        self.files.as_ref().and_then(|files| files.get(index))
                                        && self.unconfirmed_writes.get(&file.id).is_some_and(
                                            |submitted| submitted.confirmed_by(&content),
                                        )
                                    {
                                        self.unconfirmed_writes.remove(&file.id);
                                    }
                                    self.active = Some(index);
                                    self.resolved_path = content.path.clone();
                                    if let Some(path) = content.path
                                        && let Some(file) = self
                                            .files
                                            .as_mut()
                                            .and_then(|files| files.get_mut(index))
                                    {
                                        file.path = path;
                                    }
                                    self.exists = content.exists;
                                    self.crlf = content.contents.contains("\r\n")
                                        && !content.contents.replace("\r\n", "").contains('\n');
                                    let input = content.contents.replace("\r\n", "\n");
                                    self.draft = TextEdit::new(&input);
                                    self.original = Some(input);
                                    self.version = content.version;
                                    // An explicit reload can replace the editor baseline without
                                    // acknowledging any older write to this file.
                                    self.unconfirmed_baseline = false;
                                    self.verified_stamp = Some(stamp);
                                    self.reverify = false;
                                    self.conflict = false;
                                    self.diagnose();
                                }
                                Read::Content(_, None) => {
                                    self.goal = None;
                                    self.notice = Some("settings.configFiles.errors.loadContent");
                                }
                                Read::Verify(index, Some(content)) => {
                                    let confirmed = self
                                        .files
                                        .as_ref()
                                        .and_then(|files| files.get(index))
                                        .is_some_and(|file| {
                                            self.unconfirmed_writes.get(&file.id).is_some_and(
                                                |submitted| submitted.confirmed_by(&content),
                                            ) && self.unconfirmed_writes.remove(&file.id).is_some()
                                        });
                                    if self.active == Some(index) {
                                        let disk_crlf = content.contents.contains("\r\n")
                                            && !content.contents.replace("\r\n", "").contains('\n');
                                        let disk = content.contents.replace("\r\n", "\n");
                                        let unchanged = self.version == content.version
                                            && self.resolved_path == content.path
                                            && content.exists == self.exists
                                            && self.original.as_deref() == Some(disk.as_str());
                                        self.reverify = false;
                                        let recovered = confirmed && self.unconfirmed_baseline;
                                        if recovered || unchanged {
                                            if recovered {
                                                self.original = Some(disk);
                                                self.version = content.version;
                                                self.exists = true;
                                                self.unconfirmed_baseline = false;
                                                self.saved_notice = !self.dirty();
                                            }
                                            self.crlf = disk_crlf;
                                            self.verified_stamp = Some(stamp);
                                            self.conflict = false;
                                            self.notice = None;
                                        } else {
                                            self.verified_stamp = None;
                                            self.show_conflict();
                                        }
                                    } else {
                                        self.reverify = false;
                                    }
                                }
                                Read::Verify(_, None) => {
                                    self.notice = Some("settings.configFiles.errors.loadContent");
                                }
                                Read::Unverified => {}
                            }
                        }
                        changed = true;
                    }
                    Err(_) if inbox.is_closed() => {
                        self.read = None;
                        self.goal = None;
                        self.notice = Some(if self.files.is_none() {
                            "settings.configFiles.errors.loadList"
                        } else {
                            "settings.configFiles.errors.loadContent"
                        });
                        changed = true;
                    }
                    Err(_) => {}
                }
            }
        }
        if self.read.is_none()
            && !self.busy()
            && self.notice.is_none()
            && !prefs.transport_lost()
            && ServerOwner::backend_verified(backend)
        {
            if self.files.is_none() {
                self.start_read(prefs, backend, stamp, wake, ReadKind::List);
                changed = true;
            } else if let Some(index) = self.goal.or_else(|| self.active.is_none().then_some(0))
                && let Some(id) = self
                    .files
                    .as_ref()
                    .and_then(|files| files.get(index))
                    .map(|file| file.id.clone())
            {
                self.goal = Some(index);
                self.start_read(prefs, backend, stamp, wake, ReadKind::Content(index, id));
                changed = true;
            } else if self.reverify
                && let Some(index) = self.active
                && let Some(id) = self
                    .files
                    .as_ref()
                    .and_then(|files| files.get(index))
                    .map(|file| file.id.clone())
            {
                self.start_read(prefs, backend, stamp, wake, ReadKind::Verify(index, id));
                changed = true;
            }
        }
        changed
    }

    fn start_read(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        stamp: Stamp,
        wake: &Waker,
        kind: ReadKind,
    ) {
        let (cancel, cancelled) = bounded(1);
        let (out, reply) = bounded(1);
        self.read = Some((stamp, cancel, reply));
        let (backend, wake) = (backend.clone(), wake.clone());
        let expected_server = self
            .owner
            .as_ref()
            .and_then(|o| o.server().map(str::to_owned));
        let prefs_auth = prefs.authority_handle();
        let (prefs_gen, prepared_gen, prepared_stream_epoch) = stamp;
        let editor_auth = self.authority.clone();
        let editor_gen = editor_auth.load(Ordering::SeqCst);
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && editor_auth.load(Ordering::SeqCst) == editor_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let read = async {
                if !still_ok() {
                    return Read::Unverified;
                }
                let failed = |kind: &ReadKind| match kind {
                    ReadKind::List => Read::List(None),
                    ReadKind::Content(index, _) => Read::Content(*index, None),
                    ReadKind::Verify(index, _) => Read::Verify(*index, None),
                };
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return if still_ok() {
                        failed(&kind)
                    } else {
                        Read::Unverified
                    };
                }
                if !still_ok() {
                    return Read::Unverified;
                }
                let result = match &kind {
                    ReadKind::List => Read::List(api::list(&backend).await.ok()),
                    ReadKind::Content(index, id) => {
                        Read::Content(*index, api::read(&backend, id).await.ok())
                    }
                    ReadKind::Verify(index, id) => {
                        Read::Verify(*index, api::read(&backend, id).await.ok())
                    }
                };
                if !still_ok() {
                    return Read::Unverified;
                }
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return if still_ok() {
                        failed(&kind)
                    } else {
                        Read::Unverified
                    };
                }
                if !still_ok() {
                    Read::Unverified
                } else {
                    result
                }
            };
            if let Some(result) = platform::reads::cancellable(&cancelled, read).await
                && out.try_send(result).is_ok()
            {
                wake();
            }
        });
    }

    fn choose(&mut self, index: usize) {
        if self.busy() || self.read.is_some() {
            return;
        }
        if self.dirty() {
            self.confirm = Some(index);
        } else {
            self.reload(index);
        }
    }

    fn reload(&mut self, index: usize) {
        self.notice = None;
        self.saved_notice = false;
        self.goal = Some(index);
    }

    fn diagnose(&mut self) {
        let language = self
            .active
            .and_then(|index| self.files.as_ref()?.get(index))
            .map(|file| file.language.as_str());
        self.syntax_line = match language {
            Some("json") => syntax::error_line(&self.draft.text, false),
            Some("jsonc") => syntax::error_line(&self.draft.text, true),
            _ => None,
        };
    }

    fn too_large_to_save(&self) -> bool {
        let text = &self.draft.text;
        text.len() > api::MAX_CONTENT
            || (self.crlf
                && text.len() > api::MAX_CONTENT / 2
                && text.len() + text.bytes().filter(|&b| b == b'\n').count() > api::MAX_CONTENT)
    }

    fn save(&mut self, prefs: &Preferences) {
        if !self.can_write(prefs) {
            return;
        }
        let Some(backend) = self.active_backend(prefs) else {
            return;
        };
        let version = self.version.clone();
        let Some(file) = self
            .active
            .and_then(|index| self.files.as_ref()?.get(index))
        else {
            return;
        };
        let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref()) else {
            return;
        };
        if self.busy() || self.read.is_some() || !self.dirty() || self.too_large_to_save() {
            return;
        }
        let (out, inbox) = bounded(1);
        let (backend, wake, id, draft) = (
            backend.clone(),
            wake.clone(),
            file.id.clone(),
            self.draft.text.clone(),
        );
        let expected_server = self
            .owner
            .as_ref()
            .and_then(|o| o.server().map(str::to_owned));
        let prepared_gen = backend.client.drop_generation();
        let prepared_stream_epoch = backend.client.stream_drop_epoch();
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = prefs_auth.load(Ordering::SeqCst);
        let editor_auth = self.authority.clone();
        let editor_gen = editor_auth.load(Ordering::SeqCst);
        let payload = if self.crlf {
            draft.replace('\n', "\r\n")
        } else {
            draft.clone()
        };
        let payload = PendingDraft {
            path: self.resolved_path.clone(),
            contents: payload,
        };
        self.write = Some((id.clone(), payload.clone(), inbox));
        self.notice = None;
        self.saved_notice = false;
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let same_server = || {
                backend.client.drop_generation() == prepared_gen
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let still_authorized = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && editor_auth.load(Ordering::SeqCst) == editor_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && same_server()
            };
            #[cfg(mobile)]
            let marker_ok = if still_authorized() {
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok()
            } else {
                false
            };
            #[cfg(not(mobile))]
            let marker_ok = true;
            // Re-attest live HTTP routing right before sending the draft when attestation is
            // tracked; the server HTTP route has no server-id precondition header, so a fresh
            // /api/meta check on the same client prevents sending to a foreign profile even if
            // SSE remained attached to the old host.
            let verified = if !marker_ok || !still_authorized() {
                false
            } else if backend.client.tracks_server_attestation() {
                backend.attest_server().await.is_ok() && still_authorized()
            } else {
                true
            };
            let outcome = if !verified || !still_authorized() {
                WriteOutcome::Refused
            } else {
                match api::save(&backend, &id, &payload.contents, version.as_deref()).await {
                    Ok(version) => {
                        let attested = same_server()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && same_server();
                        if attested {
                            WriteOutcome::Saved(draft, version)
                        } else {
                            WriteOutcome::Uncertain(Uncertainty::Unknown)
                        }
                    }
                    Err(err) => {
                        if api::is_conflict(err.as_ref()) {
                            WriteOutcome::Conflict
                        } else if err.is::<api::PartialWrite>() {
                            WriteOutcome::Uncertain(Uncertainty::PartialWrite)
                        } else if api::is_definitive_refusal(err.as_ref()) {
                            WriteOutcome::Refused
                        } else if still_authorized()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && still_authorized()
                        {
                            match api::read(&backend, &id).await {
                                Ok(content) => {
                                    let post_ok = still_authorized()
                                        && (!backend.client.tracks_server_attestation()
                                            || backend.attest_server().await.is_ok())
                                        && still_authorized();
                                    if post_ok && !payload.same_file(&content) {
                                        WriteOutcome::Uncertain(Uncertainty::Conflict)
                                    } else if post_ok && payload.confirmed_by(&content) {
                                        WriteOutcome::Saved(draft, content.version)
                                    } else {
                                        WriteOutcome::Uncertain(Uncertainty::Unknown)
                                    }
                                }
                                Err(_) => WriteOutcome::Uncertain(Uncertainty::Unknown),
                            }
                        } else {
                            WriteOutcome::Uncertain(Uncertainty::Unknown)
                        }
                    }
                }
            };
            if out.try_send(outcome).is_ok() {
                wake();
            }
        });
    }

    fn show_conflict(&mut self) {
        self.saved_notice = false;
        self.conflict = true;
        self.notice = Some("filesPanel.draftConflict");
    }

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub(super) fn view_with_servers<S: 'static>(
        &self,
        servers_support: super::opencode::remote::ServersSupport,
        layers: &mut Vec<El>,
        shared: &std::rc::Rc<std::cell::RefCell<Preferences>>,
        edit: fn(&mut S) -> &mut Editor,
    ) -> El {
        let prefs = shared.borrow();
        let selector = self
            .server
            .selector_view(&prefs, servers_support, shared, layers, edit);
        let body = if !self.server.is_local() && !self.server.ready() {
            self.server.status_card_view(&prefs, edit)
        } else {
            drop(prefs);
            self.view(layers, shared, edit)
        };
        if let Some(selector) = selector {
            col()
                .full_width()
                .separate(Space::Md)
                .child(selector)
                .child(body)
        } else {
            body
        }
    }

    pub fn view<S: 'static>(
        &self,
        layers: &mut Vec<El>,
        shared: &std::rc::Rc<std::cell::RefCell<Preferences>>,
        edit: fn(&mut S) -> &mut Editor,
    ) -> El {
        let prefs = shared.borrow();
        let readable = prefs.can_retry()
            && !prefs.transport_lost()
            && self.active_backend(&prefs).is_some_and(|backend| {
                self.owner
                    .as_ref()
                    .is_some_and(|owner| owner.verified_for_write(backend))
            });
        let writable = self.can_write(&prefs);
        drop(prefs);
        let waiting =
            self.busy() || self.read.is_some() || (self.goal.is_some() && self.notice.is_none());
        let files = self.files.as_deref().unwrap_or_default();
        let file_labels: Vec<String> = files
            .iter()
            .map(|file| format!("{} — {}", file.label, file.path))
            .collect();
        let file_refs: Vec<&str> = file_labels.iter().map(String::as_str).collect();
        let mut view = col().full_width().separate(Space::Sm);
        if files.is_empty() && !waiting && self.notice.is_none() {
            view = view.child(text(t("settings.configFiles.empty")).text_role(TextRole::Small));
        }
        if !files.is_empty() {
            let current_label = self.active.and_then(|i| file_refs.get(i).copied());
            let labels_for_choose = file_labels.clone();
            let picker_open = self.picker_open && !(waiting || !readable);
            let file_picker = chrome::build_picker(
                chrome::full_picker(
                    "config-files-selector",
                    t("settings.configFiles.selector.label"),
                    &file_refs,
                )
                .current(current_label)
                .disabled(waiting || !readable)
                .open(picker_open)
                .on_toggle(move |s: &mut S| {
                    let editor = edit(s);
                    editor.picker_open = !editor.picker_open;
                })
                .on_close(move |s: &mut S| {
                    edit(s).picker_open = false;
                })
                .on_choose(move |s: &mut S, chosen, _| {
                    let editor = edit(s);
                    editor.picker_open = false;
                    if let Some(index) = labels_for_choose.iter().position(|lbl| lbl == chosen)
                        && editor.active != Some(index)
                    {
                        editor.choose(index);
                    }
                }),
                layers,
            );
            let shared_save = shared.clone();
            let too_large = self.too_large_to_save();
            let save_disabled =
                self.active.is_none() || waiting || !writable || !self.dirty() || too_large;
            let active_index = self.active;
            let save_btn = chrome::tool_icon_button(
                "save",
                t("settings.configFiles.actions.save"),
                save_disabled,
                move |s: &mut S, _| edit(s).save(&shared_save.borrow()),
            )
            .key("config-files-save");
            let reload_btn = chrome::tool_icon_button(
                "reload",
                t("settings.configFiles.actions.reload"),
                active_index.is_none() || waiting || !readable,
                move |s: &mut S, _| {
                    if let Some(index) = active_index {
                        edit(s).choose(index);
                    }
                },
            )
            .key("config-files-reload");
            let status_el = self.active.and_then(|_| {
                if too_large {
                    return Some(rune_theme_codenomad::feedback::inline_error(t(
                        "filesPanel.saveTooLarge",
                    )));
                }
                (self.dirty() || !self.exists).then(|| {
                    text(t(if self.dirty() {
                        "settings.configFiles.state.unsaved"
                    } else {
                        "settings.configFiles.state.notCreated"
                    }))
                    .text_role(TextRole::Small)
                    .role("status")
                })
            });
            view = view.child(chrome::config_files_toolbar(
                file_picker,
                status_el,
                save_btn,
                reload_btn,
            ));
        }
        if self.active.is_some() {
            view = view
                .child(
                    chrome::code_editor(
                        &self.draft,
                        t("settings.configFiles.title"),
                        "",
                        waiting
                            || !(writable || self.conflict && readable)
                            || self.confirm.is_some(),
                        move |s| &mut edit(s).draft,
                        move |s, _| {
                            let editor = edit(s);
                            editor.saved_notice = false;
                            editor.diagnose();
                        },
                    )
                    .key("config-files-editor"),
                )
                .children(self.syntax_line.map(|line| {
                    text(t("settings.configFiles.syntaxLine").replace("{line}", &line.to_string()))
                        .text_role(TextRole::Small)
                        .role("status")
                }));
        }
        if let Some(key) = self.notice {
            let notice = if self.conflict || key.contains(".errors.") {
                rune_theme_codenomad::feedback::inline_error(t(key))
            } else {
                text(t(key)).text_role(TextRole::Small).role("status")
            };
            let retry = if self.reverify {
                Some(layout::button(
                    t("sessionList.loadError.retry"),
                    waiting || !readable,
                    move |s| {
                        edit(s).notice = None;
                    },
                ))
            } else if key == "settings.configFiles.errors.loadList" || self.active.is_none() {
                Some(layout::button(
                    t("sessionList.loadError.retry"),
                    waiting,
                    move |s| {
                        let editor = edit(s);
                        editor.notice = None;
                        editor.goal = editor
                            .files
                            .as_ref()
                            .and_then(|list| (!list.is_empty()).then_some(0));
                    },
                ))
            } else {
                None
            };
            view = view.child(if let Some(retry) = retry {
                layout::action_row().child(notice).child(retry)
            } else {
                notice
            });
        } else if self.saved_notice {
            view = view.child(
                text(t("settings.configFiles.toast.saveSuccess"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        }
        if let Some(index) = self.confirm {
            layers.push(confirm_discard(move |s, accept, _| {
                let editor = edit(s);
                if editor.confirm.take() == Some(index) && accept {
                    editor.reload(index);
                }
            }));
        }
        chrome::card(view)
    }
}

impl super::opencode::remote::ServerPicker for Editor {
    const KEY: &'static str = "config-files-server";

    fn picker(&mut self) -> &mut super::opencode::remote::State {
        &mut self.server
    }

    fn choose(&mut self, prefs: &mut Preferences, target: super::opencode::remote::Target) {
        if self.dirty() || self.busy() || !self.unconfirmed_writes.is_empty() {
            self.server.dismiss_picker();
            return;
        }
        if self.server.preselect(prefs, target) {
            self.authority.fetch_add(1, Ordering::SeqCst);
            let authority = self.authority.clone();
            let server = std::mem::take(&mut self.server);
            *self = Self {
                authority,
                server,
                ..Self::default()
            };
        }
    }

    fn retry(&mut self) {
        self.notice = None;
        self.server.retry();
    }
}

pub(super) fn confirm_discard<S: 'static>(
    decide: impl Fn(&mut S, bool, &mut rune::Tx) + 'static,
) -> El {
    layout::confirmation_danger(
        t("settings.configFiles.confirmDiscard.message"),
        t("settings.configFiles.confirmDiscard.cancelLabel"),
        t("settings.configFiles.confirmDiscard.confirmLabel"),
        decide,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    async fn loaded_editor() -> (Editor, Preferences, tokio::net::TcpListener) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut prefs = Preferences::default();
        prefs.fixture_config(
            &format!("http://{}/", listener.local_addr().unwrap()),
            serde_json::json!({}),
        );
        prefs.main_wake = Some(Arc::new(|| {}));
        let backend = prefs.backend.as_ref().unwrap();
        let stamp = Editor::current_stamp(&prefs, backend);
        let editor = Editor {
            owner: Some(ServerOwner::from_backend(backend)),
            files: Some(
                ["json", "jsonc"]
                    .map(|ext| api::File {
                        id: ext.into(),
                        label: ext.into(),
                        path: format!("/opencode.{ext}"),
                        language: ext.into(),
                    })
                    .into(),
            ),
            active: Some(0),
            original: Some("{}\n".into()),
            draft: TextEdit::new("{}\n"),
            crlf: true,
            exists: true,
            last_stamp: Some(stamp),
            verified_stamp: Some(stamp),
            ..Editor::default()
        };
        assert!(editor.can_write(&prefs));
        (editor, prefs, listener)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audit_prefs_reconnect_failure_allows_selecting_another_config() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        platform::block_on(async {
            let (mut editor, prefs, listener) = loaded_editor().await;
            let wake = prefs.main_wake.as_ref().unwrap();
            prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                editor.poll(&prefs, wake, true);
                let (mut stream, _) = listener.accept().await.unwrap();
                let first = BufReader::new(&mut stream).lines().next_line().await.unwrap().unwrap();
                assert!(first.starts_with("GET /api/config-files/json/content "), "{first}");
                stream
                    .write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                while editor.read.is_some() {
                    editor.poll(&prefs, wake, true);
                    platform::sleep(std::time::Duration::from_millis(5)).await;
                }
                assert!(editor.notice.is_some());
                editor.choose(1);
                editor.poll(&prefs, wake, true);
                let (stream, _) = listener.accept().await.unwrap();
                let line = BufReader::new(stream).lines().next_line().await.unwrap().unwrap();
                assert!(line.starts_with("GET /api/config-files/jsonc/content "), "{line}");
            })
            .await
            .unwrap();
        });
    }

    #[cfg(all(not(mobile), not(target_arch = "wasm32")))]
    #[test]
    fn audit_prefs_crlf_size_refusal_never_marks_a_write_uncertain() {
        platform::block_on(async {
            let (mut editor, prefs, listener) = loaded_editor().await;
            editor.draft = TextEdit::new(&format!("{{}}{}\n", " ".repeat(api::MAX_CONTENT - 3)));
            assert_eq!(editor.draft.text.len(), api::MAX_CONTENT);
            editor.save(&prefs);
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while editor.busy() {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(5),
                        listener.accept(),
                    )
                    .await;
                    editor.poll(&prefs, prefs.main_wake.as_ref().unwrap(), true);
                }
            })
            .await
            .unwrap();
            assert!(editor.dirty());
            assert!(
                !editor.has_unconfirmed_write(),
                "the oversized CRLF payload never left the client"
            );
        });
    }

    #[test]
    fn multiline_json_renders_as_full_multiline_code_editor_not_single_line() {
        use std::{cell::RefCell, rc::Rc};

        let sample_json = "{\n  \"theme\": \"dark\",\n  \"model\": \"claude-opus\",\n  \"mcp\": {\n    \"enabled\": true\n  }\n}";
        let mut editor = Editor {
            files: Some(vec![api::File {
                id: "codenomad".into(),
                label: "CodeNomad".into(),
                path: "/home/user/.config/codenomad/config.json".into(),
                language: "json".into(),
            }]),
            active: Some(0),
            exists: true,
            original: Some(sample_json.into()),
            draft: TextEdit::new(sample_json),
            ..Editor::default()
        };
        editor.diagnose();
        let shared = Rc::new(RefCell::new(Preferences::default()));
        let mut rt = rune::Runtime::new(
            (editor, shared),
            |(editor, shared), cx| {
                chrome::render(cx, true, None, |_| {
                    crate::strings::with_locale("en", || {
                        let mut layers = Vec::new();
                        let body = editor.view(
                            &mut layers,
                            shared,
                            |s: &mut (Editor, Rc<RefCell<Preferences>>)| &mut s.0,
                        );
                        layout::with_overlays(body, layers)
                    })
                })
            },
            (720.0, 900.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        let elements = rt.elements();
        let box_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("config-files-editor"))
            .expect("config-files-editor rendered");
        assert!(
            box_el.rect[3] >= 200.0,
            "config-files-editor must be a tall multiline editor, not a single line (height={})",
            box_el.rect[3]
        );
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("config-files-selector-trigger"));
        assert!(a11y.contains("config-files-save"));
        assert!(a11y.contains("config-files-reload"));
        assert!(a11y.contains("claude-opus"));
    }

    #[test]
    fn switching_and_reloading_a_dirty_config_require_consent() {
        let mut editor = Editor {
            active: Some(0),
            original: Some("{}".into()),
            draft: TextEdit::new("{/* draft */}"),
            ..Editor::default()
        };
        editor.choose(1);
        assert_eq!(editor.confirm.take(), Some(1));
        assert_eq!(editor.goal, None);
        assert!(editor.dirty());
        editor.choose(0);
        assert_eq!(editor.confirm.take(), Some(0));
        assert_eq!(editor.goal, None);
        editor.suspend();
        assert_eq!(editor.draft.text, "{/* draft */}");
    }

    #[test]
    fn reauthentication_on_same_server_preserves_dirty_draft_and_different_profile_resets() {
        const VERSION: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        use serde_json::{Value, json};
        use std::{
            sync::{Arc, Mutex},
            time::Duration,
        };
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        platform::block_on(async {
            let saved_payload = Arc::new(Mutex::new(None::<String>));
            let saved_srv = saved_payload.clone();
            let server_id = Arc::new(Mutex::new("server-profile-a".to_owned()));
            let server_id_srv = server_id.clone();
            let swap_after_read_meta = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let swap_after_read_meta_srv = swap_after_read_meta.clone();
            let fail_put_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let fail_put_once_srv = fail_put_once.clone();
            let fail_read_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let fail_read_once_srv = fail_read_once.clone();
            let alternate_path = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let alternate_path_srv = alternate_path.clone();
            let swap_on_put_ok = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let swap_on_put_ok_srv = swap_on_put_ok.clone();
            let swap_readback_match = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let swap_readback_match_srv = swap_readback_match.clone();
            let hold_put = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let hold_put_srv = hold_put.clone();
            let put_arrived = Arc::new(tokio::sync::Notify::new());
            let put_arrived_srv = put_arrived.clone();
            let put_release = Arc::new(tokio::sync::Notify::new());
            let put_release_srv = put_release.clone();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let saved_srv = saved_srv.clone();
                    let server_id_srv = server_id_srv.clone();
                    let swap_after_read_meta_srv = swap_after_read_meta_srv.clone();
                    let fail_put_once_srv = fail_put_once_srv.clone();
                    let fail_read_once_srv = fail_read_once_srv.clone();
                    let alternate_path_srv = alternate_path_srv.clone();
                    let swap_on_put_ok_srv = swap_on_put_ok_srv.clone();
                    let swap_readback_match_srv = swap_readback_match_srv.clone();
                    let hold_put_srv = hold_put_srv.clone();
                    let put_arrived_srv = put_arrived_srv.clone();
                    let put_release_srv = put_release_srv.clone();
                    tokio::spawn(async move {
                        let mut raw = Vec::new();
                        let mut tmp = [0u8; 4096];
                        let header_end = loop {
                            let Ok(n) = stream.read(&mut tmp).await else {
                                return;
                            };
                            if n == 0 {
                                return;
                            }
                            raw.extend_from_slice(&tmp[..n]);
                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                break pos + 4;
                            }
                        };
                        let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                        let content_len = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        while raw.len() < header_end + content_len {
                            let Ok(n) = stream.read(&mut tmp).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&tmp[..n]);
                        }
                        let first = head.lines().next().unwrap_or_default();
                        let mut parts = first.split_whitespace();
                        let method = parts.next().unwrap_or_default();
                        let path = parts.next().unwrap_or_default();
                        let body = String::from_utf8_lossy(
                            &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                        );
                        let mut etag = format!("ETag: \"{VERSION}\"\r\n");
                        let (status, reply) = match (method, path) {
                            ("GET", "/api/meta") => (
                                "200 OK",
                                json!({
                                    "apiContract": 1,
                                    "serverId": server_id_srv.lock().unwrap().clone(),
                                })
                                .to_string(),
                            ),
                            ("GET", "/api/storage/config/ui")
                            | ("GET", "/api/storage/config/ui?authoritative=1") => {
                                ("200 OK", json!({"settings": {"locale": "en"}}).to_string())
                            }
                            ("GET", "/api/storage/state/ui")
                            | ("GET", "/api/storage/state/ui?authoritative=1") => {
                                ("200 OK", json!({}).to_string())
                            }
                            ("GET", "/api/config-files") => (
                                "200 OK",
                                json!([{
                                    "id": "codenomad",
                                    "label": "CodeNomad",
                                    "path": "/tmp/config.yaml",
                                    "language": "yaml"
                                }])
                                .to_string(),
                            ),
                            ("GET", "/api/config-files/codenomad/content")
                                if fail_read_once_srv.swap(false, Ordering::SeqCst) =>
                            {
                                ("500 Internal Server Error", String::new())
                            }
                            ("GET", "/api/config-files/codenomad/content") => {
                                let contents = if swap_readback_match_srv
                                    .swap(false, Ordering::SeqCst)
                                {
                                    *server_id_srv.lock().unwrap() = "server-profile-b".to_owned();
                                    "locale: uncertain\n".to_owned()
                                } else {
                                    if swap_after_read_meta_srv.swap(false, Ordering::SeqCst) {
                                        *server_id_srv.lock().unwrap() =
                                            "server-profile-b".to_owned();
                                    }
                                    if *server_id_srv.lock().unwrap() == "server-profile-a" {
                                        saved_srv
                                            .lock()
                                            .unwrap()
                                            .clone()
                                            .unwrap_or_else(|| "locale: en\n".to_owned())
                                    } else {
                                        "locale: foreign-b\n".to_owned()
                                    }
                                };
                                let resolved_path =
                                    if alternate_path_srv.swap(false, Ordering::SeqCst) {
                                        "/other/config.yaml"
                                    } else {
                                        "/tmp/config.yaml"
                                    };
                                let versioned = !contents.starts_with("locale: legacy");
                                let content_hash = versioned.then(|| {
                                    codenomad_client::speech::sha256_bytes_hex(contents.as_bytes())
                                });
                                (
                                    "200 OK",
                                    json!({
                                         "id": "codenomad",
                                         "exists": true,
                                          "contents": contents,
                                          "version": versioned.then_some(VERSION),
                                          "path": resolved_path,
                                          "contentHash": content_hash,
                                    })
                                    .to_string(),
                                )
                            }
                            ("PUT", "/api/config-files/codenomad/content")
                                if body.contains("locale: partial-failure") =>
                            {
                                *saved_srv.lock().unwrap() = Some("locale: ".to_owned());
                                ("500 Internal Server Error", json!({
                                    "code": "config_file_partial_write",
                                    "error": "Save failed. The configuration file may be partially written.",
                                }).to_string())
                            }
                            ("PUT", "/api/config-files/codenomad/content") => {
                                if fail_put_once_srv.swap(false, Ordering::SeqCst) {
                                    (
                                        "500 Internal Server Error",
                                        json!({"error": "uncertain"}).to_string(),
                                    )
                                } else {
                                    if swap_on_put_ok_srv.swap(false, Ordering::SeqCst) {
                                        *server_id_srv.lock().unwrap() =
                                            "server-profile-b".to_owned();
                                    }
                                    let parsed: Value = serde_json::from_str(&body).unwrap();
                                    if parsed["contents"] == "locale: legacy-edited\n" {
                                        assert!(parsed.get("expectedVersion").is_none());
                                        etag.clear();
                                    } else {
                                        assert_eq!(parsed["expectedVersion"], VERSION);
                                    }
                                    if saved_srv.lock().unwrap().as_deref()
                                        == Some("locale: external online\n")
                                    {
                                        let reply = "HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                        let _ = stream.write_all(reply.as_bytes()).await;
                                        return;
                                    }
                                    *saved_srv.lock().unwrap() =
                                        parsed["contents"].as_str().map(str::to_owned);
                                    if hold_put_srv.swap(false, Ordering::SeqCst) {
                                        put_arrived_srv.notify_one();
                                        put_release_srv.notified().await;
                                    }
                                    ("204 No Content", String::new())
                                }
                            }
                            _ => ("404 Not Found", json!({"error": "not found"}).to_string()),
                        };
                        let response = format!(
                            "HTTP/1.1 {status}\r\n{etag}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                            reply.len()
                        );
                        let _ = stream.write_all(response.as_bytes()).await;
                    });
                }
            });

            let wake: Waker = Arc::new(|| {});
            let backend_a = Backend::connect(&base, "").await.unwrap();
            backend_a.attest_server().await.unwrap();
            assert_eq!(backend_a.client.server_identity(), Some("server-profile-a"));

            let mut prefs = Preferences::default();
            prefs.main_wake = Some(wake.clone());
            prefs.bind(Some(backend_a));
            for _ in 0..100 {
                prefs.poll();
                if !prefs.transport_lost()
                    && prefs
                        .saved(codenomad_client::settings::Owner::Config)
                        .is_some()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());

            let mut editor = Editor::default();
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if editor.active == Some(0) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(editor.active, Some(0));
            editor.draft = TextEdit::new("locale: fr\n");
            assert!(editor.dirty());

            // Re-authenticate on the same server through full bind() + poll() revalidation:
            // draft stays read-only while transport_lost, then becomes saveable again.
            let backend_b = Backend::connect(&base, "").await.unwrap();
            backend_b.attest_server().await.unwrap();
            assert_ne!(
                backend_b.client_id,
                prefs.backend.as_ref().unwrap().client_id
            );
            prefs.bind(Some(backend_b));
            assert!(prefs.transport_lost());
            assert!(editor.poll(&prefs, &wake, true));
            assert!(!editor.can_write(&prefs));
            assert!(editor.dirty());
            assert_eq!(editor.draft.text, "locale: fr\n");
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if !prefs.transport_lost() && editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());
            assert!(editor.can_write(&prefs));
            assert!(editor.dirty());
            assert_eq!(editor.draft.text, "locale: fr\n");

            editor.save(&prefs);
            assert!(editor.busy());
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!editor.dirty());
            assert!(editor.saved_notice);
            assert_eq!(editor.notice, None);
            assert_eq!(
                saved_payload.lock().unwrap().as_deref(),
                Some("locale: fr\n")
            );

            // Advancing the authority stamp right after a save (while saved_notice is set) must
            // clear the toast and automatically reload a clean file rather than staying locked.
            *saved_payload.lock().unwrap() = Some("locale: it\n".to_owned());
            prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
            assert!(!editor.can_write(&prefs));
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.can_write(&prefs));
            assert!(!editor.saved_notice);
            assert_eq!(editor.draft.text, "locale: it\n");

            // An in-flight save whose PUT already arrived before authentication expires must
            // still drain when its reply arrives so busy() does not lock Preferences open.
            editor.draft = TextEdit::new("locale: es\n");
            assert!(editor.dirty());
            hold_put.store(true, Ordering::SeqCst);
            editor.save(&prefs);
            assert!(editor.busy());
            tokio::time::timeout(Duration::from_secs(2), put_arrived.notified())
                .await
                .expect("PUT should reach mock server before auth expires");
            prefs.require_authentication();
            assert!(!prefs.can_retry());
            put_release.notify_one();
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!editor.busy());
            assert!(!editor.dirty());
            assert_eq!(
                saved_payload.lock().unwrap().as_deref(),
                Some("locale: es\n")
            );

            // Re-bind on the same server through full revalidation, then swap HTTP routing to
            // profile B without dropping SSE: a reload read must re-attest, revoke attestation,
            // and never overwrite profile A's editor with profile B's file contents.
            let backend_read_swap = Backend::connect(&base, "").await.unwrap();
            backend_read_swap.attest_server().await.unwrap();
            prefs.bind(Some(backend_read_swap.clone()));
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if !prefs.transport_lost() && editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());
            assert!(editor.can_write(&prefs));
            *server_id.lock().unwrap() = "server-profile-b".to_owned();
            editor.reload(0);
            editor.poll(&prefs, &wake, true);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(backend_read_swap.client.attestation_revoked());
            assert!(!editor.can_write(&prefs));
            assert_ne!(editor.draft.text, "locale: foreign-b\n");
            assert_eq!(editor.draft.text, "locale: es\n");

            // Also test switching HTTP routing AFTER the pre-read /api/meta returns profile A
            // and before content is served: post-read re-attestation must reject profile B's
            // content before publication.
            *server_id.lock().unwrap() = "server-profile-a".to_owned();
            let backend_post_swap = Backend::connect(&base, "").await.unwrap();
            backend_post_swap.attest_server().await.unwrap();
            prefs.bind(Some(backend_post_swap.clone()));
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if !prefs.transport_lost() && editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());
            assert!(editor.can_write(&prefs));
            swap_after_read_meta.store(true, Ordering::SeqCst);
            editor.reload(0);
            editor.poll(&prefs, &wake, true);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(backend_post_swap.client.attestation_revoked());
            assert!(!editor.can_write(&prefs));
            assert_ne!(editor.draft.text, "locale: foreign-b\n");
            assert_eq!(editor.draft.text, "locale: es\n");

            // Restore profile A, re-bind through full revalidation, then swap HTTP routing to
            // profile B without dropping SSE before save(): save() must re-attest live HTTP
            // routing, revoke attestation, and never send the PUT to profile B.
            *server_id.lock().unwrap() = "server-profile-a".to_owned();
            let backend_reauth = Backend::connect(&base, "").await.unwrap();
            backend_reauth.attest_server().await.unwrap();
            prefs.bind(Some(backend_reauth.clone()));
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if !prefs.transport_lost() && editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());
            assert!(editor.can_write(&prefs));
            editor.draft = TextEdit::new("locale: it\n");
            assert!(editor.dirty());
            *saved_payload.lock().unwrap() = None;
            *server_id.lock().unwrap() = "server-profile-b".to_owned();
            editor.save(&prefs);
            assert!(editor.busy());
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(backend_reauth.client.attestation_revoked());
            assert!(!editor.can_write(&prefs));
            assert_eq!(saved_payload.lock().unwrap().as_deref(), None);
            assert!(editor.dirty());
            assert_eq!(editor.draft.text, "locale: it\n");
            // Subsequent save attempts while revoked are refused synchronously.
            editor.save(&prefs);
            assert!(!editor.busy());
            assert_eq!(saved_payload.lock().unwrap().as_deref(), None);

            // Uncertain PUT followed by HTTP swap to profile B between readback /api/meta and
            // GET content: even when profile B serves identical content, post-readback
            // re-attestation must reject confirmation and keep the draft dirty.
            *server_id.lock().unwrap() = "server-profile-a".to_owned();
            *saved_payload.lock().unwrap() = Some("locale: es\n".to_owned());
            let backend_readback_swap = Backend::connect(&base, "").await.unwrap();
            backend_readback_swap.attest_server().await.unwrap();
            prefs.bind(Some(backend_readback_swap.clone()));
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if !prefs.transport_lost() && editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());
            assert!(editor.can_write(&prefs));
            editor.draft = TextEdit::new("locale: uncertain\n");
            assert!(editor.dirty());
            fail_put_once.store(true, Ordering::SeqCst);
            swap_readback_match.store(true, Ordering::SeqCst);
            editor.save(&prefs);
            assert!(editor.busy());
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(backend_readback_swap.client.attestation_revoked());
            assert!(!editor.can_write(&prefs));
            assert!(editor.dirty());
            assert_eq!(editor.draft.text, "locale: uncertain\n");

            // Swap to profile B AFTER pre-write /api/meta and BEFORE PUT completes with 204:
            // post-write re-attestation must revoke attestation and keep the draft dirty so
            // profile B's 204 cannot confirm the draft as saved on profile A.
            *server_id.lock().unwrap() = "server-profile-a".to_owned();
            let backend_put_swap = Backend::connect(&base, "").await.unwrap();
            backend_put_swap.attest_server().await.unwrap();
            prefs.bind(Some(backend_put_swap.clone()));
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if !prefs.transport_lost() && editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());
            assert!(editor.can_write(&prefs));
            editor.draft = TextEdit::new("locale: post-put-swap\n");
            assert!(editor.dirty());
            swap_on_put_ok.store(true, Ordering::SeqCst);
            editor.save(&prefs);
            assert!(editor.busy());
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(backend_put_swap.client.attestation_revoked());
            assert!(!editor.can_write(&prefs));
            assert!(editor.dirty());
            assert_eq!(editor.draft.text, "locale: post-put-swap\n");

            // External disk change during disconnect on same server: re-authentication must
            // re-read without discarding the dirty draft, report conflict, block PUT, and allow
            // explicit reload to recover.
            *server_id.lock().unwrap() = "server-profile-a".to_owned();
            *saved_payload.lock().unwrap() = Some("locale: external\n".to_owned());
            let backend_conflict = Backend::connect(&base, "").await.unwrap();
            backend_conflict.attest_server().await.unwrap();
            prefs.bind(Some(backend_conflict));
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if !prefs.transport_lost() && !editor.reverify && editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!prefs.transport_lost());
            assert!(editor.conflict);
            assert!(!editor.can_write(&prefs));
            assert!(editor.dirty());
            assert_eq!(editor.draft.text, "locale: post-put-swap\n");
            editor.save(&prefs);
            assert!(!editor.busy());
            assert_eq!(
                saved_payload.lock().unwrap().as_deref(),
                Some("locale: external\n")
            );
            editor.reload(0);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.conflict && editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!editor.conflict);
            assert!(editor.can_write(&prefs));
            assert_eq!(editor.draft.text, "locale: external\n");

            // Same-client authority generation advance on a clean file: can_write must turn false
            // immediately and polling must reload the updated disk baseline before any edit/save.
            *saved_payload.lock().unwrap() = Some("locale: after-drop\n".to_owned());
            prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
            assert!(!editor.can_write(&prefs));
            for _ in 0..100 {
                prefs.poll();
                editor.poll(&prefs, &wake, true);
                if editor.can_write(&prefs) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.can_write(&prefs));
            assert_eq!(editor.draft.text, "locale: after-drop\n");

            // A confirmed read after reconnect advances the baseline and keeps a newer draft.
            editor.draft = TextEdit::new("locale: saved-before-reconnect\n");
            *saved_payload.lock().unwrap() = Some(editor.draft.text.clone());
            fail_put_once.store(true, Ordering::SeqCst);
            fail_read_once.store(true, Ordering::SeqCst);
            editor.save(&prefs);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.has_unconfirmed_write());
            editor.draft = TextEdit::new("locale: after-drop\n");
            assert!(!editor.dirty());
            prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.reverify && editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!editor.has_unconfirmed_write());
            assert!(editor.can_write(&prefs) && editor.dirty());
            assert_eq!(
                editor.original.as_deref(),
                Some("locale: saved-before-reconnect\n")
            );
            assert_eq!(editor.draft.text, "locale: after-drop\n");

            // Matching bytes at a different directory cannot confirm an uncertain save.
            editor.draft = TextEdit::new("locale: elsewhere\n");
            *saved_payload.lock().unwrap() = Some(editor.draft.text.clone());
            fail_put_once.store(true, Ordering::SeqCst);
            alternate_path.store(true, Ordering::SeqCst);
            editor.save(&prefs);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.conflict && editor.dirty());
            assert_eq!(editor.draft.text, "locale: elsewhere\n");
            assert!(editor.has_unconfirmed_write());
            prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.reverify && editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!editor.has_unconfirmed_write() && !editor.conflict);
            assert!(!editor.dirty() && editor.saved_notice);
            *saved_payload.lock().unwrap() = Some("locale: after-drop\n".to_owned());
            editor.reload(0);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if editor.can_write(&prefs) && editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.can_write(&prefs));

            *saved_payload.lock().unwrap() = Some("locale: external online\n".to_owned());
            editor.draft = TextEdit::new("locale: dirty online\n");
            editor.save(&prefs);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.conflict && editor.dirty());
            assert!(!editor.can_write(&prefs));
            assert_eq!(editor.draft.text, "locale: dirty online\n");
            assert_eq!(
                saved_payload.lock().unwrap().as_deref(),
                Some("locale: external online\n")
            );

            editor.reload(0);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if editor.can_write(&prefs) && editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.can_write(&prefs));
            editor.draft = TextEdit::new("locale: partial-failure\n");
            editor.save(&prefs);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.has_unconfirmed_write() && editor.dirty());
            assert_eq!(
                editor.notice,
                Some("settings.configFiles.errors.partialWrite")
            );
            assert_eq!(editor.draft.text, "locale: partial-failure\n");
            assert_eq!(saved_payload.lock().unwrap().as_deref(), Some("locale: "));

            *saved_payload.lock().unwrap() = Some("locale: legacy\n".to_owned());
            editor.reload(0);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if editor.can_write(&prefs) && editor.read.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(editor.version, None);
            assert!(editor.can_write(&prefs));
            editor.draft = TextEdit::new("locale: legacy-edited\n");
            editor.save(&prefs);
            for _ in 0..100 {
                editor.poll(&prefs, &wake, true);
                if !editor.busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(editor.saved_notice && !editor.dirty());
            assert_eq!(
                saved_payload.lock().unwrap().as_deref(),
                Some("locale: legacy-edited\n")
            );

            editor.draft = TextEdit::new("locale: dirty-before-profile-b\n");
            assert!(editor.dirty());

            // Connecting to a different server profile on the same address must reset the draft.
            *server_id.lock().unwrap() = "server-profile-b".to_owned();
            let backend_c = Backend::connect(&base, "").await.unwrap();
            backend_c.attest_server().await.unwrap();
            prefs.bind(Some(backend_c));
            assert!(editor.poll(&prefs, &wake, true));
            assert!(!editor.dirty());
            assert!(editor.draft.text.is_empty());
        });
    }
}
