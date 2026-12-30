//! Resident-window streaming native event handlers (steps, text, reasoning, tools, shells, compaction).
use super::super::reader::{OverlapKind, can_restart, reader_event};
use super::{Step, TransportLoop, wake::emit_reader_event};
use crate::{
    backend::Backend,
    content::{self, Part, TextFit},
    history,
    runtime::Instant,
    transport::{Event, publish},
};
use std::{sync::Arc, time::Duration};

impl TransportLoop<'_> {
    pub(super) async fn handle_native_stream_event(
        &mut self,
        v: u64,
        kind: &str,
        native: &serde_json::Value,
    ) -> Step {
        let id = native["data"]["assistantMessageID"]
            .as_str()
            .unwrap_or_default();
        let in_overlap = match self.reader.overlap_fence {
            Some(cap) if v <= cap => true,
            Some(_) => {
                self.reader.overlap_fence = None;
                false
            }
            None => false,
        };
        let mut unseen = None;
        if let Some(text) = self.unseen_delta(kind, id, native) {
            if text.is_empty() {
                return Step::Continue;
            }
            let mut rest = native.clone();
            rest["data"]["delta"] = text.into();
            unseen = Some(rest);
        }
        let native = unseen.as_ref().unwrap_or(native);
        if self.reader.streaming_reconcile
            && self.reader.dirty
            && self.reader.owed_tools.is_empty()
            && self.reader.owed_synthetics.is_empty()
            && self.reader.owed.is_empty()
            && self.reader.execution_settlement == 0
            && (kind.starts_with("session.text.")
                || kind.starts_with("session.reasoning.")
                || kind.starts_with("session.tool.")
                || kind.starts_with("session.step."))
        {
            self.reader.quiet = Instant::now() + Duration::from_millis(1500);
        }
        match kind {
            "session.step.started" => {
                self.reader.execution_settlement = 0;
                if !self.reader.inbox.is_empty() || self.reader.has_inbox_flight() {
                    self.reader.schedule_inbox_sync(Duration::from_millis(100));
                }
                let mut reconciled = false;
                let turn_start = self
                    .reader
                    .resident
                    .iter()
                    .rposition(|r| r.role == "user")
                    .map_or(0, |idx| idx + 1);
                for row in &self.reader.resident[turn_start..] {
                    if row.id == id {
                        continue;
                    }
                    for part in &row.parts {
                        if let content::Part::Tool(tool) = part
                            && matches!(tool.status.as_str(), "pending" | "streaming" | "running")
                            && self.reader.owed_tools.len() < 64
                        {
                            self.reader
                                .owed_tools
                                .entry((row.id.clone(), tool.id.clone()))
                                .or_insert(0);
                            reconciled = true;
                        }
                    }
                }
                if reconciled && !self.reader.dirty {
                    self.reader.dirty = true;
                    self.reader.quiet = Instant::now() + Duration::from_millis(100);
                }
                if let Some(prior) = self.reader.resident.iter().find(|row| row.id == id) {
                    if !can_restart(prior) {
                        if !in_overlap {
                            self.reader.schedule_repair();
                        }
                        return Step::Continue;
                    }
                }
                if !self.reader.busy {
                    self.reader.last_repair_at = None;
                    self.reader.settlement_reads = 0;
                }
                self.reader.busy = true;
                if self.reading.is_some() {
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
                if let Some(Event::Message(row)) = crate::wire::decode_native(native) {
                    if let Some(created) = native["time"]["created"]
                        .as_u64()
                        .or_else(|| native["created"].as_u64())
                        .filter(|ms| *ms > 0)
                    {
                        self.backend
                            .record_message_created_if_absent(&row.id, created);
                    }
                    if row.role != "user"
                        && let Some(meta) = Backend::extract_message_meta(&native["data"])
                            .or_else(|| Backend::extract_message_meta(native))
                    {
                        self.backend.record_message_meta_if_absent(&row.id, meta);
                    }
                    if self.reader.known.insert(row.id.clone()) {
                        if self.reader.resident.len() >= history::MAX_ROWS {
                            return Step::Return(Err("resident row budget reached".into()));
                        }
                        let row_arc: history::Row = row.clone().into();
                        self.reader
                            .totals
                            .add_assign(history::RowTotals::of_row(&row_arc));
                        self.reader.resident.push(row_arc);
                        self.reader.note_live_row_appended(&row.id);
                        debug_assert_eq!(
                            self.reader.totals,
                            history::RowTotals::of_rows(&self.reader.resident)
                        );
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
            "session.step.ended" => {
                if !self.reader.inbox.is_empty() || self.reader.has_inbox_flight() {
                    self.reader.schedule_inbox_sync(Duration::from_millis(100));
                }
                if let Some(usage) = content::Usage::decode(&native["data"])
                    && let Some(row) = self
                        .reader
                        .resident
                        .iter_mut()
                        .find(|row| row.id == id && !row.completed)
                {
                    Arc::make_mut(row).usage = Some(usage);
                    reader_event(
                        self.reading,
                        self.reader.generation,
                        &self.out,
                        &self.wake,
                        Event::StepUsage(id.into(), usage),
                    )
                    .await;
                }
                self.reader.settle_unread(Some(id));
            }
            "session.text.started" | "session.text.delta" | "session.text.ended" => {
                let Some(Event::Text(_, event)) = crate::wire::decode_native(native) else {
                    return Step::Continue;
                };
                let row_idx = self.reader.resident.iter().rposition(|r| r.id == id);
                let ordinal = event.ordinal().or_else(|| {
                    row_idx.and_then(|idx| {
                        self.reader.resident[idx]
                            .parts
                            .iter()
                            .filter(|p| matches!(p, Part::Text(_)))
                            .count()
                            .checked_sub(1)
                    })
                });
                let (fit, ok) = match row_idx {
                    Some(idx) => match content::apply_text_checked_with_totals(
                        &mut self.reader.resident,
                        &mut self.reader.totals,
                        idx,
                        &event,
                    ) {
                        Ok(result) => result,
                        Err(err) => return Step::Return(Err(err)),
                    },
                    None => (TextFit::Repair, true),
                };
                if ok && event.is_end() {
                    debug_assert_eq!(
                        self.reader.totals,
                        history::RowTotals::of_rows(&self.reader.resident)
                    );
                }
                if !ok {
                    if let Some(ordinal) = ordinal {
                        self.reader.owe_text(id, ordinal);
                    }
                    self.reader.request_latest_resync();
                } else {
                    if event.is_end() && fit == TextFit::Applied {
                        if let Some(ordinal) = ordinal {
                            self.reader.owed.remove(&(id.into(), ordinal));
                        }
                    }
                    if matches!(fit, TextFit::Repair | TextFit::Settlement)
                        && let Some(ordinal) = ordinal
                        && !self.reader.owe_text(id, ordinal)
                    {
                        return Step::Return(Err("text repair target limit reached".into()));
                    }
                    if fit == TextFit::Repair {
                        self.reader.schedule_repair();
                    }
                    if matches!(fit, TextFit::Applied | TextFit::Settlement) {
                        let coalesce_delta = matches!(&event, content::TextEvent::Delta { .. });
                        emit_reader_event(
                            self.reading,
                            self.reader.generation,
                            &self.out,
                            &self.wake,
                            &mut self.wake_coalescer,
                            coalesce_delta,
                            Event::Text(id.into(), event),
                        )
                        .await;
                    }
                }
            }
            "session.reasoning.started" | "session.reasoning.delta" | "session.reasoning.ended" => {
                let Some(Event::Reasoning(id, event)) = crate::wire::decode_native(native) else {
                    return Step::Continue;
                };
                let row_idx = self.reader.resident.iter().rposition(|row| row.id == id);
                let outcome = row_idx.map_or((TextFit::Repair, true), |idx| {
                    content::apply_reasoning_checked_with_totals(
                        &mut self.reader.resident,
                        &mut self.reader.totals,
                        idx,
                        &event,
                    )
                });
                if outcome.1 && matches!(event, content::ReasoningEvent::End { .. }) {
                    debug_assert_eq!(
                        self.reader.totals,
                        history::RowTotals::of_rows(&self.reader.resident)
                    );
                }
                match outcome {
                    (TextFit::Applied, false) => {
                        self.reader.request_latest_resync();
                    }
                    (TextFit::Applied, true) => {
                        let coalesce_delta =
                            matches!(&event, content::ReasoningEvent::Delta { .. });
                        emit_reader_event(
                            self.reading,
                            self.reader.generation,
                            &self.out,
                            &self.wake,
                            &mut self.wake_coalescer,
                            coalesce_delta,
                            Event::Reasoning(id, event),
                        )
                        .await;
                    }
                    (TextFit::Repair, _) => {
                        self.reader.schedule_repair();
                    }
                    _ => {}
                }
            }
            "session.tool.durable" => {}
            kind if kind.starts_with("session.tool.") => {
                let row_idx = self.reader.resident.iter().rposition(|row| row.id == id);
                let (fit, ok) = row_idx.map_or((content::ToolFit::Repair, true), |i| {
                    content::apply_tool_checked_with_totals(
                        &mut self.reader.resident,
                        &mut self.reader.totals,
                        i,
                        kind,
                        &native["data"],
                        native["created"].as_u64(),
                    )
                });
                if ok
                    && matches!(
                        kind,
                        "session.tool.called" | "session.tool.success" | "session.tool.failed"
                    )
                {
                    debug_assert_eq!(
                        self.reader.totals,
                        history::RowTotals::of_rows(&self.reader.resident)
                    );
                }
                match fit {
                    content::ToolFit::Applied(tool) => {
                        if kind == "session.tool.called" {
                            self.reader.execution_settlement = 0;
                        }
                        if !ok {
                            if matches!(kind, "session.tool.success" | "session.tool.failed")
                                && !crate::http::filter_hides_tool(
                                    self.backend.window_filter().as_deref(),
                                    &tool.name,
                                )
                                && history::valid_id(id)
                                && self.reader.owed_tools.len() < 64
                            {
                                self.reader
                                    .owed_tools
                                    .entry((id.into(), tool.id.clone()))
                                    .or_insert(0);
                            }
                            if !self.reader.dirty {
                                self.reader.dirty = true;
                                self.reader.quiet = Instant::now() + Duration::from_millis(100);
                            }
                        } else {
                            let coalesce_delta = matches!(
                                kind,
                                "session.tool.input.delta" | "session.tool.progress"
                            );
                            emit_reader_event(
                                self.reading,
                                self.reader.generation,
                                &self.out,
                                &self.wake,
                                &mut self.wake_coalescer,
                                coalesce_delta,
                                Event::Tool(id.into(), tool),
                            )
                            .await;
                        }
                    }
                    content::ToolFit::Settled(tool) => {
                        let hidden = crate::http::filter_hides_tool(
                            self.backend.window_filter().as_deref(),
                            &tool.name,
                        );
                        if !hidden && history::valid_id(id) && self.reader.owed_tools.len() < 64 {
                            self.reader
                                .owed_tools
                                .entry((id.into(), tool.id.clone()))
                                .or_insert(0);
                        }
                        if ok {
                            reader_event(
                                self.reading,
                                self.reader.generation,
                                &self.out,
                                &self.wake,
                                Event::Tool(id.into(), tool),
                            )
                            .await;
                        }
                        if !hidden && !self.reader.dirty {
                            self.reader.dirty = true;
                            self.reader.quiet = Instant::now() + Duration::from_millis(100);
                        }
                    }
                    content::ToolFit::Drop => {}
                    content::ToolFit::Repair => {
                        if matches!(kind, "session.tool.success" | "session.tool.failed") {
                            let known_call = native["data"]["id"]
                                .as_str()
                                .filter(|c| !c.is_empty() && c.len() <= 256)
                                .filter(|call| {
                                    self.reader.resident.iter().any(|row| {
                                        row.id == id
                                            && row.parts.iter().any(|part| {
                                                matches!(
                                                    part,
                                                    crate::content::Part::Tool(t)
                                                        if t.id == *call
                                                )
                                            })
                                    })
                                });
                            if let Some(call) = known_call
                                && self.reader.owed_tools.len() < 64
                            {
                                self.reader
                                    .owed_tools
                                    .entry((id.into(), call.into()))
                                    .or_insert(0);
                                if !self.reader.dirty {
                                    self.reader.dirty = true;
                                    self.reader.quiet = Instant::now() + Duration::from_millis(100);
                                }
                            } else {
                                self.reader.schedule_repair();
                            }
                        } else {
                            self.reader.schedule_repair();
                        }
                    }
                }
            }
            "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted" => {
                self.reader.terminal = self.reader.busy;
                self.reader.execution_settlement =
                    super::super::reader::EXECUTION_SETTLEMENT_ATTEMPTS;
                self.reader.execution_ended_at = native["created"].as_u64().filter(|&at| at > 0);
                self.reader.last_repair_at = None;
                self.reader.settle_unread(None);
                if !self.reader.inbox.is_empty() || self.reader.has_inbox_flight() {
                    self.reader.schedule_inbox_sync(Duration::from_millis(100));
                }
                if self.reading.is_some() {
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
                self.reader.unpark();
                self.reader.dirty = true;
                self.reader.quiet = Instant::now() + Duration::from_millis(100);
            }
            "session.shell.started" | "session.shell.ended" => {
                self.reader.dirty = true;
                self.reader.quiet = Instant::now() + Duration::from_millis(100);
            }
            "session.compaction.started" => {
                self.reader.streaming_reconcile = false;
                self.reader.dirty = true;
                self.reader.quiet = Instant::now() + Duration::from_millis(100);
            }
            "session.compaction.ended" | "session.compaction.failed" | "session.step.failed" => {
                if kind == "session.step.failed" {
                    self.reader.settle_unread(Some(id));
                }
                self.reader.streaming_reconcile = false;
                self.reader.unpark();
                self.reader.dirty = true;
                self.reader.quiet = Instant::now() + Duration::from_millis(100);
            }
            _ => {}
        }
        Step::Proceed
    }

    /// What a live delta adds to the last snapshot, or `None` when it needs no comparison.
    fn unseen_delta(&mut self, kind: &str, id: &str, native: &serde_json::Value) -> Option<String> {
        let ordinal = native["data"]["ordinal"]
            .as_u64()
            .and_then(|o| usize::try_from(o).ok());
        let (kind, ordinal) = match kind {
            "session.text.delta" if native["data"]["ordinal"].is_null() => {
                let row = self.reader.resident.iter().rfind(|row| row.id == id)?;
                let texts = row
                    .parts
                    .iter()
                    .filter(|part| matches!(part, Part::Text(_)));
                (OverlapKind::Text, texts.count().checked_sub(1)?)
            }
            "session.text.delta" => (OverlapKind::Text, ordinal?),
            "session.reasoning.delta" => (OverlapKind::Reasoning, ordinal?),
            _ => return None,
        };
        self.reader
            .overlap_snapshot
            .unseen(id, kind, ordinal, native["data"]["delta"].as_str()?)
    }
}
