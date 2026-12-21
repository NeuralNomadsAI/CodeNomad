use super::{KINDS, Kind, Panel, PassiveRefresh, Read};

impl Panel {
    pub(crate) fn refresh(&mut self) {
        self.selected_task_lookup_failed = None;
        self.passive_refresh = PassiveRefresh::None;
        if self.visible {
            self.detail.refresh();
            self.observation.refresh();
            self.row_activity_epoch = self.row_activity_epoch.wrapping_add(1).max(1);
            self.cancel_row_activities();
            self.row_activity_dirty.clear();
            self.row_activity_deferred.clear();
            self.row_flag_deferred.clear();
            if !self.summaries.is_empty() {
                self.row_activity_due = Some(self.now + 0.25);
            }
            self.calendars
                .refresh(&self.backend, &self.reads, &self.wake);
            for kind in KINDS {
                if self.busy(kind) {
                    self.lanes[kind as usize].owed = true;
                } else {
                    self.start(kind, Read::Refresh);
                }
            }
        } else if self.reader.is_open() {
            self.detail.refresh();
            self.observation.refresh();
        }
    }

    fn refresh_targeted(&mut self, target_detail: bool) {
        if self.visible {
            if target_detail {
                self.selected_task_lookup_failed = None;
                self.detail.refresh();
                self.observation.refresh();
            }
            self.calendars
                .refresh(&self.backend, &self.reads, &self.wake);
            let needs_cleanups = !self.cleanups.is_empty()
                || self.failed(Kind::Cleanups)
                || self.one_time.deleting().is_some()
                || self.one_time.delete_dialog().is_some();
            for kind in KINDS {
                if kind == Kind::Cleanups && !needs_cleanups {
                    continue;
                }
                if self.busy(kind) {
                    self.lanes[kind as usize].owed = true;
                } else {
                    self.start(kind, Read::Refresh);
                }
            }
        } else if self.reader.is_open() && target_detail {
            self.selected_task_lookup_failed = None;
            self.detail.refresh();
            self.observation.refresh();
        }
    }

    fn schedule_passive_refresh(&mut self, next: PassiveRefresh, now: f64) {
        self.passive_refresh = match (self.passive_refresh, next) {
            (PassiveRefresh::Full, _) | (_, PassiveRefresh::Full) => PassiveRefresh::Full,
            (
                PassiveRefresh::Targeted { target_detail: a },
                PassiveRefresh::Targeted { target_detail: b },
            ) => PassiveRefresh::Targeted {
                target_detail: a || b,
            },
            (PassiveRefresh::None, other) | (other, PassiveRefresh::None) => other,
        };
        if self.refresh_due.is_none() {
            self.refresh_due = Some(self.last_passive.map_or(now, |last| now.max(last + 1.5)));
            (self.wake)();
        }
    }

    pub(crate) fn invalidate(&mut self, change: Option<(&str, u64)>, now: f64) {
        if let Some((id, revision)) = change {
            let matches_selected = self.visible && self.selected.as_deref() == Some(id);
            let matches_reader = self.reader.is_open()
                && self.reader.target().and_then(|t| t.mission_id()) == Some(id);
            let target_matches = matches_selected || matches_reader;
            if target_matches {
                self.detail.observe(id, revision);
                self.observation.observe(revision);
            }
            if !self.visible {
                if matches_reader {
                    self.schedule_passive_refresh(
                        PassiveRefresh::Targeted {
                            target_detail: true,
                        },
                        now,
                    );
                }
                return;
            }
            self.schedule_passive_refresh(
                PassiveRefresh::Targeted {
                    target_detail: target_matches,
                },
                now,
            );
            return;
        }
        // A reconnect retires publication authority while keeping the display.
        self.selected_task_lookup_failed = None;
        self.mark_panel_flights(true, false, false);
        self.detail.cancel();
        self.observation.cancel();
        self.cancel_row_activities();
        self.calendars.on_reconnect();
        self.reader.invalidate();
        for lane in &mut self.lanes {
            if let Some((_, cancel)) = lane.active.take() {
                cancel.cancel();
            }
        }
        if self.visible || self.reader.is_open() {
            self.schedule_passive_refresh(PassiveRefresh::Full, now);
        }
    }

    pub(crate) fn refresh_when_due(&mut self, now: f64, tx: &mut rune::Tx) {
        self.now = now;
        self.observation.schedule(now, tx);
        if let Some(due) = self.row_activity_due {
            if due > now {
                tx.wake_at(due);
            } else {
                self.row_activity_due = None;
                self.sync_row_activities();
            }
        }
        if let Some(due) = self.refresh_due {
            if due > now {
                tx.wake_at(due);
            } else {
                self.refresh_due = None;
                let passive = std::mem::replace(&mut self.passive_refresh, PassiveRefresh::None);
                self.last_passive = Some(now);
                match passive {
                    PassiveRefresh::Targeted { target_detail } => {
                        self.refresh_targeted(target_detail);
                    }
                    PassiveRefresh::None | PassiveRefresh::Full => self.refresh(),
                }
            }
        }
    }
}
