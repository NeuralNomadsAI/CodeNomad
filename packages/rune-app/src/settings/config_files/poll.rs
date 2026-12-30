use super::{Editor, Read, ReadKind, Uncertainty, WriteOutcome};
use crate::settings::{Preferences, ServerOwner, opencode::remote::ServersSupport};
use codenomad_client::TryRecvError;
use rune::{TextEdit, Waker};

impl Editor {
    pub(in crate::settings) fn poll_with_servers(
        &mut self,
        prefs: &Preferences,
        servers_support: ServersSupport,
        wake: &Waker,
        visible: bool,
    ) -> bool {
        let mut changed = if visible {
            self.server.sync(prefs, servers_support, wake)
        } else {
            false
        };
        let target_backend = self.active_backend(prefs).cloned();
        if let Some(backend) = target_backend.as_ref() {
            changed |= self.sync_server_owner(backend);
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
                    if let Some(file) = self.active.and_then(|i| self.files.as_mut()?.get_mut(i)) {
                        file.exists = Some(true);
                    }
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
                Err(TryRecvError::Closed) => {
                    self.write = None;
                    self.unconfirmed_writes.insert(file_id, payload);
                    self.unconfirmed_baseline = true;
                    self.saved_notice = false;
                    self.notice = Some("settings.configFiles.errors.save");
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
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
                                    self.goal = self.default_index(&files, prefs);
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
                                    if let Some(file) =
                                        self.files.as_mut().and_then(|files| files.get_mut(index))
                                    {
                                        file.exists = Some(content.exists);
                                        if let Some(path) = content.path {
                                            file.path = path;
                                        }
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
                    Err(TryRecvError::Closed) => {
                        self.read = None;
                        self.goal = None;
                        self.notice = Some(if self.files.is_none() {
                            "settings.configFiles.errors.loadList"
                        } else {
                            "settings.configFiles.errors.loadContent"
                        });
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => {}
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
            } else if let Some(index) = self.goal.or_else(|| {
                self.active.is_none().then(|| {
                    self.files
                        .as_deref()
                        .and_then(|files| self.default_index(files, prefs))
                })?
            }) && let Some(id) = self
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
}
