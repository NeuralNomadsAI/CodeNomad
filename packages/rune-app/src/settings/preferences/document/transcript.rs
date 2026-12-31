use super::{
    Choice, ChoiceValue, Choices, Document, Operation, is_transcript, merge_json, runtime,
};
use crate::settings::transcript_preset::{self, Row};
use serde_json::Value;

impl Document {
    pub(in crate::settings::preferences) fn stage_transcript_batch(
        &mut self,
        batch: impl IntoIterator<Item = (Choice, &'static str)>,
    ) -> bool {
        let mut choices = Choices::new();
        for (choice, value) in batch {
            if choice == Choice::TranscriptRow(Row::Thinking) && value != "hidden" {
                choices.insert(
                    Choice::TranscriptRow(Row::ThinkingVisible),
                    ChoiceValue::Text("visible"),
                );
                choices.insert(
                    Choice::TranscriptRow(Row::ThinkingDefault),
                    ChoiceValue::Text(value),
                );
            } else {
                choices.insert(choice, ChoiceValue::Text(value));
            }
        }
        let batch = choices;
        let duplicate_in_flight = self.write.transcript_queue.is_empty()
            && batch.contains_key(&Choice::TranscriptPreset)
            && matches!(
                self.flight.as_ref().map(|f| &f.operation),
                Some(Operation::Write(sent)) if sent == &batch
            );
        if batch.is_empty()
            || duplicate_in_flight
            || self.write.transcript_queue.back() == Some(&batch)
        {
            return false;
        }
        if batch.contains_key(&Choice::TranscriptPreset) {
            // Preserve earlier unsent row edits (and any preset they were built on) ahead of the
            // new preset so neither a 503 nor a Custom->edit->preset sequence rebases row edits
            // onto the wrong preset, while coalescing any trailing unsent preset.
            while self
                .write
                .transcript_queue
                .back()
                .is_some_and(|queued| queued.contains_key(&Choice::TranscriptPreset))
            {
                self.write.transcript_queue.pop_back();
            }
            self.write.post_preset_rows.clear();
            self.write.failed.retain(|c| !is_transcript(*c));
            self.write.retry.retain(|c| !is_transcript(*c));
            self.write.uncertain.retain(|c, _| !is_transcript(*c));
            self.write.requested.retain(|c, _| !is_transcript(*c));
            self.write.transcript_queue.push_back(batch);
        } else {
            for (choice, value) in &batch {
                let keep = |old| !supersedes_transcript_choice(*choice, value, old);
                self.write.failed.retain(|&old| keep(old));
                self.write.retry.retain(|&old| keep(old));
                self.write.requested.retain(|&old, _| keep(old));
                self.write.uncertain.retain(|&old, _| keep(old));
                if let (Choice::TranscriptRow(row), ChoiceValue::Text(mode)) = (*choice, value)
                    && row.needs_fresh_snapshot(mode)
                {
                    self.read.fresh_for_write = false;
                }
            }
            if let Some(back) = self.write.transcript_queue.back_mut()
                && !back.contains_key(&Choice::TranscriptPreset)
                && !quick_transcript_batch(back)
                && !quick_transcript_batch(&batch)
            {
                for (choice, value) in batch {
                    runtime::merge_transcript_row(back, choice, value);
                }
            } else {
                self.write.transcript_queue.push_back(batch);
            }
        }
        true
    }

    pub(super) fn requeue_transcript_front(&mut self, batch: Choices) {
        if batch.is_empty() {
            return;
        }
        if batch.contains_key(&Choice::TranscriptPreset) {
            if self
                .write
                .transcript_queue
                .front()
                .is_some_and(|front| front.contains_key(&Choice::TranscriptPreset))
            {
                return;
            }
            self.write.transcript_queue.push_front(batch);
        } else if let Some(front) = self.write.transcript_queue.front_mut()
            && !front.contains_key(&Choice::TranscriptPreset)
            && !quick_transcript_batch(front)
            && !quick_transcript_batch(&batch)
        {
            let newer = std::mem::replace(front, batch);
            for (choice, value) in newer {
                runtime::merge_transcript_row(front, choice, value);
            }
        } else {
            self.write.transcript_queue.push_front(batch);
        }
    }

    pub(in crate::settings::preferences) fn pending_transcript_preset(
        &self,
        saved_base: &'static str,
    ) -> Option<(&'static str, &'static str, Option<&'static str>)> {
        let mut preset = None;
        let mut base = saved_base;
        let mut usage_exp = None;
        let mut apply = |choices: &Choices| {
            if let Some(value) = choices.get(&Choice::TranscriptPreset) {
                let name = match value {
                    ChoiceValue::Text(name) => *name,
                    ChoiceValue::CustomPreset(_) => "custom",
                    _ => return,
                };
                preset = Some(name);
                base = name;
                usage_exp = Some(transcript_preset::usage_default(name));
            }
            if choices
                .keys()
                .any(|choice| matches!(choice, Choice::TranscriptRow(_)))
            {
                preset = Some("custom");
                if choices.keys().any(|choice| {
                    matches!(
                        choice,
                        Choice::TranscriptRow(Row::Thinking | Row::ThinkingDefault | Row::Tool(_))
                    )
                }) {
                    base = "custom";
                }
                if let Some(ChoiceValue::Text(mode)) = choices
                    .get(&Choice::TranscriptRow(Row::UsageDefault))
                    .or_else(|| choices.get(&Choice::TranscriptRow(Row::Usage)))
                    && *mode != "hidden"
                {
                    usage_exp = Some(*mode);
                }
            }
        };
        for flight in [&self.barrier, &self.flight] {
            if let Some(Operation::Write(sent)) = flight.as_ref().map(|f| &f.operation) {
                apply(sent);
            }
        }
        for batch in &self.write.transcript_queue {
            apply(batch);
        }
        preset.map(|name| (name, base, usage_exp))
    }

    fn simulated_transcript_settings(&self) -> Option<Value> {
        let mut touched = false;
        let mut simulated = self
            .snapshot
            .as_ref()
            .map(|doc| doc["settings"].clone())
            .unwrap_or_else(|| serde_json::json!({}));
        let mut apply = |choices: &Choices| {
            if let Some(value) = choices.get(&Choice::TranscriptPreset) {
                touched = true;
                let patch = value.preset_patch(&simulated);
                merge_json(&mut simulated, patch);
            }
            let row_edits: Vec<_> = choices
                .iter()
                .filter_map(|(choice, value)| match (choice, value) {
                    (Choice::TranscriptRow(r), ChoiceValue::Text(mode)) => Some((*r, *mode)),
                    _ => None,
                })
                .collect();
            if !row_edits.is_empty() {
                touched = true;
                let base = simulated.clone();
                let mut patch = serde_json::json!({});
                for (r, mode) in row_edits {
                    r.put(&mut patch, &base, mode, false);
                }
                merge_json(&mut simulated, patch);
            }
        };
        for flight in [&self.barrier, &self.flight] {
            if let Some(Operation::Write(sent)) = flight.as_ref().map(|f| &f.operation) {
                apply(sent);
            }
        }
        for batch in &self.write.transcript_queue {
            apply(batch);
        }
        touched.then_some(simulated)
    }

    pub(in crate::settings::preferences) fn pending_transcript_mode(
        &self,
        row: Row,
    ) -> Option<&'static str> {
        self.simulated_transcript_settings()
            .map(|simulated| row.mode(&simulated))
    }

    pub(in crate::settings::preferences) fn pending_transcript_has_saved_custom(
        &self,
    ) -> Option<bool> {
        self.simulated_transcript_settings()
            .map(|simulated| simulated["transcriptCustomPreset"].is_object())
    }

    pub(super) fn next_transcript_ready(&self) -> bool {
        !self.write.transcript_queue.is_empty()
    }

    pub(super) fn transcript_superseded(&self, choice: Choice) -> bool {
        self.write.transcript_queue.iter().any(|batch| {
            batch
                .iter()
                .any(|(&newer, value)| supersedes_transcript_choice(newer, value, choice))
        })
    }
}

fn quick_transcript_batch(batch: &Choices) -> bool {
    batch
        .keys()
        .any(|choice| matches!(choice, Choice::TranscriptRow(row) if row.is_quick_choice()))
}

fn supersedes_transcript_choice(newer: Choice, value: &ChoiceValue, earlier: Choice) -> bool {
    // A row edit owns visibility and expansion; a quick command owns just one of them.
    // Once the same field is edited again, Retry must not replay the older combined write.
    newer == earlier
        || newer == Choice::TranscriptPreset
        || matches!(
            (newer, earlier),
            (
                Choice::TranscriptRow(Row::Thinking),
                Choice::TranscriptRow(Row::ThinkingVisible)
            ) | (
                Choice::TranscriptRow(Row::ThinkingVisible),
                Choice::TranscriptRow(Row::Thinking)
            ) | (
                Choice::TranscriptRow(Row::Usage),
                Choice::TranscriptRow(Row::UsageVisible)
            ) | (
                Choice::TranscriptRow(Row::UsageVisible),
                Choice::TranscriptRow(Row::Usage)
            )
        )
        || (!matches!(value, ChoiceValue::Text("hidden"))
            && matches!(
                (newer, earlier),
                (
                    Choice::TranscriptRow(Row::Thinking),
                    Choice::TranscriptRow(Row::ThinkingDefault)
                ) | (
                    Choice::TranscriptRow(Row::Usage),
                    Choice::TranscriptRow(Row::UsageDefault)
                )
            ))
}
