//! Native SSE event dispatch for permissions, forms, session lifecycle, inbox deltas, and tail catch-up.
use super::super::reader::{reader_event, reader_inbox_delta};
use super::{Step, TransportLoop, settle::close_and_reject_queued, wake::inbox_delta};
use crate::{
    backend::Backend,
    content, history,
    runtime::Instant,
    stream,
    transport::{Event, publish},
};
use std::{sync::Arc, time::Duration};

pub(super) fn agent_control_lane(kind: &str) -> Option<crate::transport::AgentLane> {
    if kind.starts_with("permission.") {
        Some(crate::transport::AgentLane::Permissions)
    } else if kind.starts_with("form.") {
        Some(crate::transport::AgentLane::Forms)
    } else if kind.contains("model") || kind == "session.agent.selected" {
        Some(crate::transport::AgentLane::Session)
    } else {
        None
    }
}

impl TransportLoop<'_> {
    pub(super) async fn handle_native_event(
        &mut self,
        v: u64,
        mark: u64,
        native: serde_json::Value,
    ) -> Step {
        struct AdvanceApplied(Arc<stream::State>, u64);
        impl Drop for AdvanceApplied {
            fn drop(&mut self) {
                self.0.inbox.advance_applied(self.1);
            }
        }
        let _applied = AdvanceApplied(self.wire.clone(), mark);
        let kind = native["type"].as_str().unwrap_or_default();
        if matches!(kind, "session.shell.started" | "session.shell.ended")
            && native["data"]["sessionID"] == self.backend.session
            && (!self.reader.active_reader
                || self.reader.historical
                || self.reader.latest_snapshot_pending())
        {
            // Shell lifecycle events carry a shell ID, not the submitted message ID.
            self.shell_check_owed = true;
        }
        if native["data"]["sessionID"] != self.backend.session
            && let Some(change) = content::FamilyChange::decode(&native)
        {
            publish(&self.out, &self.wake, Event::FamilyUsage(change)).await;
            return Step::Continue;
        }
        let foreign_pending_session = if kind == "form.created" {
            native["data"]["form"]["sessionID"].as_str()
        } else {
            native["data"]["sessionID"].as_str()
        };
        if matches!(
            kind,
            "permission.asked"
                | "permission.replied"
                | "form.created"
                | "form.replied"
                | "form.cancelled"
        ) && let Some(sid) = foreign_pending_session.filter(|sid| *sid != self.backend.session)
        {
            let event = match crate::stream::session_attention(&native, sid) {
                Some(crate::transport::WorkspaceEvent::SessionRequestResolved { form, id }) => {
                    Event::ExternalRequestResolved { form, id }
                }
                _ => Event::AgentControl(crate::transport::AgentLane::ExternalRequests),
            };
            publish(&self.out, &self.wake, event).await;
            return Step::Continue;
        }
        if kind == "session.moved" {
            if !crate::stream::session_moved_away(&self.backend, &native) {
                return Step::Continue;
            }
            self.wire.cancel();
            close_and_reject_queued(
                &self.pending_commands,
                &self.rx,
                &self.forward_done,
                &self.out,
                &self.wake,
                (&self.backend.session, self.epoch),
                std::mem::take(&mut self.pending_shells),
            )
            .await;
            publish(
                &self.out,
                &self.wake,
                Event::Workspace(crate::transport::WorkspaceEvent::SessionMoved {
                    workspace_id: self.backend.workspace.clone(),
                    session_id: self.backend.session.clone(),
                }),
            )
            .await;
            return Step::Return(Err("session scope changed".into()));
        }
        let attention_handled = crate::history::valid_id(&self.backend.session)
            && matches!(
                crate::stream::session_attention(&native, &self.backend.session),
                Some(
                    crate::transport::WorkspaceEvent::SessionRequest { .. }
                        | crate::transport::WorkspaceEvent::SessionRequestResolved { .. }
                )
            );
        if !attention_handled && let Some(lane) = agent_control_lane(kind) {
            publish(&self.out, &self.wake, Event::AgentControl(lane)).await;
        }
        if matches!(kind, "session.model.selected" | "session.agent.selected") {
            return Step::Continue;
        }
        if kind == "session.usage.updated" {
            if let Some(usage) = content::Usage::decode(&native["data"]) {
                publish(&self.out, &self.wake, Event::SessionUsage(usage)).await;
            }
            return Step::Continue;
        }
        if matches!(kind, "session.revert.staged" | "session.revert.cleared") {
            publish(&self.out, &self.wake, Event::RevertChanged).await;
            self.reader.clear_window_on_revert();
            self.reader.unpark();
            self.reader.dirty = self.reader.active_reader;
            self.reader.quiet = Instant::now();
            return Step::Continue;
        }
        if kind == "session.deleted" {
            self.backend.clear_session_errors();
            self.wire.cancel();
            close_and_reject_queued(
                &self.pending_commands,
                &self.rx,
                &self.forward_done,
                &self.out,
                &self.wake,
                (&self.backend.session, self.epoch),
                std::mem::take(&mut self.pending_shells),
            )
            .await;
            publish(&self.out, &self.wake, Event::SessionDeleted).await;
            return Step::Return(Err("session scope changed".into()));
        }
        if matches!(
            kind,
            "session.revert.committed" | "rpc.codenomad.session-pruning.pruned"
        ) {
            publish(&self.out, &self.wake, Event::HistoryInvalidated).await;
            self.reader.clear_window_on_revert();
            self.reader.unpark();
            self.reader.dirty = self.reader.active_reader;
            self.reader.quiet = Instant::now();
            return Step::Continue;
        }
        if kind.starts_with("session.inbox.") {
            if self.reader.active_reader {
                self.reader.inbox_supported = true;
                self.reader.inbox_retries = 0;
                match kind {
                    "session.inbox.enqueued" => {
                        if let Some(item) = crate::inbox::decode_enqueued(&native) {
                            if let Some(created) = item.created.filter(|ms| *ms > 0) {
                                self.backend
                                    .record_message_created_if_absent(&item.id, created);
                            }
                            let collides = self.reader.known.contains(&item.id);
                            if !collides {
                                if let Some(existing) =
                                    self.reader.inbox.iter_mut().find(|row| row.id == item.id)
                                {
                                    *existing = item.clone();
                                } else if self.reader.inbox.len() < crate::inbox::MAX_ITEMS {
                                    self.reader.inbox.push(item.clone());
                                }
                                reader_inbox_delta(
                                    self.reading,
                                    self.reader.generation,
                                    &self.out,
                                    &self.wake,
                                    crate::inbox::InboxDelta::Upsert(item),
                                )
                                .await;
                            } else if !self.reader.historical
                                && self.reader.inbox_overlap_repairs < 2
                            {
                                self.reader.inbox_overlap_repairs += 1;
                                self.reader.dirty = true;
                                self.reader.quiet = Instant::now();
                            }
                            self.reader.schedule_inbox_sync(Duration::from_millis(100));
                        } else {
                            self.reader.schedule_inbox_sync(Duration::from_millis(100));
                            if !self.reader.historical {
                                self.reader.dirty = true;
                                self.reader.quiet = Instant::now() + Duration::from_millis(100);
                            }
                        }
                    }
                    "session.inbox.delivery.changed" => {
                        if let Some((inbox_id, delivery)) =
                            crate::inbox::decode_delivery_changed(&native)
                        {
                            if let Some(existing) =
                                self.reader.inbox.iter_mut().find(|row| row.id == inbox_id)
                            {
                                existing.delivery = delivery;
                            }
                            reader_inbox_delta(
                                self.reading,
                                self.reader.generation,
                                &self.out,
                                &self.wake,
                                crate::inbox::InboxDelta::Delivery {
                                    id: inbox_id,
                                    delivery,
                                },
                            )
                            .await;
                        }
                        self.reader.schedule_inbox_sync(Duration::from_millis(100));
                    }
                    "session.inbox.delivered" => {
                        let delivered = crate::inbox::decode_inbox_id(&native).map(|inbox_id| {
                            let item = self
                                .reader
                                .inbox
                                .iter()
                                .position(|row| row.id == inbox_id)
                                .map(|index| self.reader.inbox.remove(index));
                            (inbox_id.to_owned(), item)
                        });
                        if let Some((inbox_id, item)) = delivered {
                            reader_inbox_delta(
                                self.reading,
                                self.reader.generation,
                                &self.out,
                                &self.wake,
                                crate::inbox::InboxDelta::Removed(inbox_id),
                            )
                            .await;
                            if let Some(item) = item
                                && !self.reader.historical
                                && self.reader.resident.len() < history::MAX_ROWS
                                && self.reader.known.insert(item.id.clone())
                            {
                                if let Some(created) = item
                                    .created
                                    .or_else(|| native["created"].as_u64())
                                    .filter(|ms| *ms > 0)
                                {
                                    self.backend
                                        .record_message_created_if_absent(&item.id, created);
                                }
                                let row = item.into_message();
                                if !self.reader.push_resident_checked(row.clone().into()) {
                                    self.reader.known.remove(&row.id);
                                } else {
                                    self.reader.note_live_row_appended(&row.id);
                                    self.reader.applied_version =
                                        self.reader.applied_version.max(v);
                                    self.reader.trim_unread();
                                    reader_event(
                                        self.reading,
                                        self.reader.generation,
                                        &self.out,
                                        &self.wake,
                                        Event::Message(row),
                                    )
                                    .await;
                                }
                            }
                        }
                        self.reader.schedule_inbox_sync(Duration::from_millis(100));
                        if !self.reader.parked {
                            self.reader.dirty = true;
                            self.reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                    }
                    "session.inbox.cancelled" => {
                        let inbox_id = crate::inbox::decode_inbox_id(&native);
                        let was_known = inbox_id.is_some_and(|id| self.reader.known.contains(id));
                        if let Some(inbox_id) = inbox_id {
                            self.reader.inbox.retain(|row| row.id != inbox_id);
                            reader_inbox_delta(
                                self.reading,
                                self.reader.generation,
                                &self.out,
                                &self.wake,
                                crate::inbox::InboxDelta::Removed(inbox_id.to_owned()),
                            )
                            .await;
                        }
                        self.reader.schedule_inbox_sync(Duration::from_millis(100));
                        if !self.reader.parked && (was_known || !self.reader.historical) {
                            self.reader.dirty = true;
                            self.reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                    }
                    _ => {
                        self.reader.schedule_inbox_sync(Duration::from_millis(100));
                    }
                }
            } else if let Some(delta) = inbox_delta(kind, &native) {
                publish(&self.out, &self.wake, Event::InboxDelta(delta)).await;
            }
            return Step::Continue;
        }
        if kind == "server.connected" {
            if self.reader.active_reader {
                self.reader.schedule_inbox_sync(Duration::from_millis(100));
                if !self.reader.historical && !self.reader.parked && self.reader.missed_since(v) {
                    self.reader.read_after(Duration::ZERO);
                }
            }
            return Step::Continue;
        }
        match kind {
            "session.retry.scheduled" => {
                if let Some(err) = Backend::extract_error(&native["data"]["error"]) {
                    self.backend.set_session_retry_detail(Some(err));
                }
            }
            "session.execution.failed" => {
                self.backend.set_session_retry(None);
                if let Some(err) = Backend::extract_error(&native["data"]["error"]) {
                    if let Some(msg_id) = native["data"]["assistantMessageID"]
                        .as_str()
                        .or_else(|| native["id"].as_str())
                        .filter(|id| history::valid_id(id))
                    {
                        self.backend
                            .record_message_error_detail(msg_id, err.clone());
                    }
                    self.backend.set_pending_execution_error_detail(Some(err));
                }
            }
            "session.execution.started"
            | "session.step.started"
            | "session.step.streamed"
            | "session.execution.succeeded"
            | "session.execution.interrupted" => {
                self.backend.set_session_retry(None);
            }
            _ if kind.starts_with("session.text.")
                || kind.starts_with("session.reasoning.")
                || kind.starts_with("session.tool.") =>
            {
                self.backend.set_session_retry(None);
            }
            _ => {}
        }
        let waiting_for_tail = self.reading.is_some() && self.reader.latest_snapshot_pending();
        // A read the screen waits for, of the end or over an older page, is tried again when the
        // turn ends.
        let read_owed = waiting_for_tail || self.reading.is_some() && self.reader.owes_older_page();
        if !self.reader.active_reader
            || self.reading.is_some() && self.reader.historical
            || waiting_for_tail
        {
            match kind {
                "session.step.started" => {
                    self.reader.execution_settlement = 0;
                    self.reader.execution_ended_at = None;
                    self.reader.busy = true;
                    self.reader.observed_activity_version =
                        self.reader.observed_activity_version.max(v);
                    publish(
                        &self.out,
                        &self.wake,
                        Event::ObservedRunning {
                            running: true,
                            version: v,
                        },
                    )
                    .await;
                }
                "session.execution.succeeded"
                | "session.execution.failed"
                | "session.execution.interrupted" => {
                    self.reader.execution_settlement =
                        super::super::reader::EXECUTION_SETTLEMENT_ATTEMPTS;
                    self.reader.execution_ended_at =
                        native["created"].as_u64().filter(|&at| at > 0);
                    self.reader.last_repair_at = None;
                    self.reader.busy = false;
                    if read_owed {
                        self.reader.unpark();
                        self.reader.dirty = true;
                        self.reader.quiet = Instant::now();
                    }
                    self.reader.observed_activity_version =
                        self.reader.observed_activity_version.max(v);
                    publish(
                        &self.out,
                        &self.wake,
                        Event::ObservedRunning {
                            running: false,
                            version: v,
                        },
                    )
                    .await;
                }
                "session.tool.success" | "session.tool.failed" if waiting_for_tail => {
                    if let Some((id, call)) = native["data"]["assistantMessageID"]
                        .as_str()
                        .filter(|id| history::valid_id(id))
                        .zip(
                            native["data"]["id"]
                                .as_str()
                                .filter(|id| !id.is_empty() && id.len() <= 256),
                        )
                        && self.reader.owed_tools.len() < 64
                    {
                        self.reader
                            .owed_tools
                            .entry((id.into(), call.into()))
                            .or_insert(0);
                    }
                }
                "session.shell.started" | "session.shell.ended" | "session.compaction.started"
                    if waiting_for_tail =>
                {
                    self.reader.dirty = true;
                    self.reader.quiet = Instant::now() + Duration::from_millis(100);
                }
                "session.compaction.ended"
                | "session.compaction.failed"
                | "session.step.failed"
                    if read_owed =>
                {
                    self.reader.unpark();
                    self.reader.dirty = true;
                    self.reader.quiet = Instant::now() + Duration::from_millis(100);
                }
                _ => {}
            }
            if !waiting_for_tail {
                return Step::Continue;
            }
        } else if v <= self.reader.fence || !self.reader.seen.insert(&native) {
            return Step::Continue;
        } else if kind == "session.synthetic" {
            self.reader.dirty = true;
            self.reader.quiet = Instant::now() + Duration::from_millis(100);
            if !self.reader.historical
                && let Some(Event::Message(row)) = crate::wire::decode_native(&native)
                && self.reader.resident.len() < history::MAX_ROWS
                && self.reader.known.insert(row.id.clone())
            {
                let prior_matches = self
                    .reader
                    .resident
                    .iter()
                    .filter(|existing| super::super::reader::same_synthetic_report(existing, &row))
                    .count();
                if !self.reader.push_resident_checked(row.clone().into()) {
                    self.reader.known.remove(&row.id);
                } else {
                    self.reader.applied_version = self.reader.applied_version.max(v);
                    self.reader.trim_unread();
                    if !crate::http::filter_hides_task(self.backend.window_filter().as_deref())
                        && self.reader.owed_synthetics.len() < 16
                    {
                        self.reader
                            .owed_synthetics
                            .entry(row.id.clone())
                            .or_insert((0, prior_matches));
                    }
                    reader_event(
                        self.reading,
                        self.reader.generation,
                        &self.out,
                        &self.wake,
                        Event::Message(row),
                    )
                    .await;
                }
            }
            return Step::Continue;
        } else if self.reader.historical {
            return Step::Continue;
        } else {
            self.reader.applied_version = self.reader.applied_version.max(v);
            return self.handle_native_stream_event(v, kind, &native).await;
        }
        Step::Proceed
    }
}
