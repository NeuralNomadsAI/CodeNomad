use super::{Choice, ChoiceValue, Document, OpenCodeBinariesOp, Operation, is_transcript};
use serde_json::Value;

impl Document {
    pub(in crate::settings::preferences) fn stage(&mut self, choice: Choice, value: &'static str) {
        self.stage_value(choice, ChoiceValue::Text(value));
    }

    pub(in crate::settings::preferences) fn stage_shortcut(
        &mut self,
        id: &'static str,
        binding: Value,
    ) {
        self.stage_value(Choice::Shortcut(id), ChoiceValue::Shortcut(binding));
    }

    pub(in crate::settings::preferences) fn stage_environment(
        &mut self,
        name: String,
        value: Option<String>,
        secret: Option<bool>,
    ) {
        self.stage_value(
            Choice::Environment,
            ChoiceValue::Environment {
                name,
                value,
                secret,
            },
        );
    }

    pub(in crate::settings::preferences) fn stage_palette_mutation(
        &mut self,
        mutation: crate::settings::palettes::PaletteMutation,
    ) {
        if self.appearance_locked() {
            return;
        }
        if matches!(
            mutation.op,
            crate::settings::palettes::PaletteOp::SetMode { .. }
        ) {
            self.write.requested.remove(&Choice::Mode);
            self.write.pending.remove(&Choice::Mode);
            self.write.failed.remove(&Choice::Mode);
            self.write.retry.remove(&Choice::Mode);
        } else if let Some(dark) = mutation.target_dark() {
            self.write.requested.remove(&Choice::Palette(dark));
            self.write.pending.remove(&Choice::Palette(dark));
            self.write.failed.remove(&Choice::Palette(dark));
            self.write.retry.remove(&Choice::Palette(dark));
        } else {
            for dark in [false, true] {
                self.write.requested.remove(&Choice::Palette(dark));
                self.write.pending.remove(&Choice::Palette(dark));
                self.write.failed.remove(&Choice::Palette(dark));
                self.write.retry.remove(&Choice::Palette(dark));
            }
        }
        if mutation.needs_fresh_snapshot(self.snapshot.as_ref().unwrap_or(&Value::Null)) {
            self.read.fresh_for_write = false;
        }
        self.stage_value(
            Choice::PaletteMutation,
            ChoiceValue::Palette(Box::new(mutation)),
        );
    }

    pub(in crate::settings::preferences) fn clear_palette_mutation(&mut self) {
        self.write.requested.remove(&Choice::PaletteMutation);
        self.write.pending.remove(&Choice::PaletteMutation);
        self.write.failed.remove(&Choice::PaletteMutation);
        self.write.retry.remove(&Choice::PaletteMutation);
        self.write.uncertain.remove(&Choice::PaletteMutation);
    }

    pub(in crate::settings::preferences) fn settle_palette_mutation_on_auth_expired(&mut self) {
        let had_unsent = self.write.pending.remove(&Choice::PaletteMutation)
            | self.write.retry.remove(&Choice::PaletteMutation);
        let had_sent = self
            .write
            .uncertain
            .remove(&Choice::PaletteMutation)
            .is_some()
            || self.flight.as_ref().is_some_and(|flight| {
                matches!(&flight.operation, Operation::Write(sent) if sent.contains_key(&Choice::PaletteMutation))
            })
            || self.barrier.as_ref().is_some_and(|flight| {
                matches!(&flight.operation, Operation::Write(sent) if sent.contains_key(&Choice::PaletteMutation))
            });
        let had_requested = self
            .write
            .requested
            .remove(&Choice::PaletteMutation)
            .is_some();
        if had_unsent || had_sent || had_requested {
            self.write.failed.insert(Choice::PaletteMutation);
        }
    }

    pub(in crate::settings::preferences) fn palette_mutation_pending(&self) -> bool {
        (self.write.requested.contains_key(&Choice::PaletteMutation)
            || self.write.pending.contains(&Choice::PaletteMutation)
            || self.write.uncertain.contains_key(&Choice::PaletteMutation))
            && !self.choice_failed(Choice::PaletteMutation)
    }

    pub(in crate::settings::preferences) fn palette_mutation_failed(&self) -> bool {
        self.choice_failed(Choice::PaletteMutation)
    }

    pub(in crate::settings::preferences) fn environment_pending(&self) -> bool {
        self.write.requested.contains_key(&Choice::Environment)
            && !self.choice_failed(Choice::Environment)
    }

    pub(in crate::settings::preferences) fn stage_opencode_binary(&mut self, path: String) {
        self.stage_value(Choice::OpenCodeBinary, ChoiceValue::OpenCodeBinary(path));
    }

    pub(in crate::settings::preferences) fn clear_failed_opencode_binary(&mut self, path: &str) {
        if self.write.failed.contains(&Choice::OpenCodeBinary)
            && !self.choice_pending(Choice::OpenCodeBinary)
            && self.write.requested.get(&Choice::OpenCodeBinary)
                == Some(&ChoiceValue::OpenCodeBinary(path.to_owned()))
        {
            self.write.failed.remove(&Choice::OpenCodeBinary);
            self.write.requested.remove(&Choice::OpenCodeBinary);
        }
    }

    pub(in crate::settings::preferences) fn stage_opencode_binaries(
        &mut self,
        op: OpenCodeBinariesOp,
    ) {
        self.stage_value(Choice::OpenCodeBinaries, ChoiceValue::OpenCodeBinaries(op));
    }

    pub(in crate::settings::preferences) fn stage_model_list(
        &mut self,
        choice: Choice,
        model: (String, String),
        add: bool,
    ) {
        let mut list = match self.write.requested.remove(&choice) {
            Some(ChoiceValue::ModelList(list)) if !self.choice_failed(choice) => list,
            _ => Default::default(),
        };
        list.edit(
            choice,
            self.snapshot.as_ref().unwrap_or(&Value::Null),
            model,
            add,
        );
        self.stage_value(choice, ChoiceValue::ModelList(list));
    }

    pub(in crate::settings::preferences) fn model_list(
        &self,
        choice: Choice,
    ) -> Vec<(String, String)> {
        if !self.choice_failed(choice)
            && let Some(ChoiceValue::ModelList(list)) = self.write.requested.get(&choice)
        {
            return list.items.clone();
        }
        choice.saved_models(self.snapshot.as_ref().unwrap_or(&Value::Null))
    }

    pub(in crate::settings::preferences) fn stage_model_favorites_only(&mut self, enabled: bool) {
        self.stage_value(Choice::ModelFavoritesOnly, ChoiceValue::Bool(enabled));
    }

    pub(in crate::settings::preferences) fn stage_last_clone_parent(&mut self, path: String) {
        self.stage_value(Choice::LastCloneParent, ChoiceValue::OwnedText(path));
    }

    pub(in crate::settings::preferences) fn stage_last_config_file_id(&mut self, id: String) {
        self.stage_value(Choice::LastConfigFileId, ChoiceValue::OwnedText(id));
    }

    pub(in crate::settings::preferences) fn stage_optional_text(
        &mut self,
        choice: Choice,
        value: Option<String>,
    ) {
        self.stage_value(choice, ChoiceValue::OptionalText(value));
    }

    pub(in crate::settings::preferences) fn requested_text(
        &self,
        choice: Choice,
    ) -> Option<&'static str> {
        if !self.choice_failed(choice)
            && let Some(ChoiceValue::Text(value)) = self.write.requested.get(&choice)
        {
            return Some(*value);
        }
        for flight in [self.flight.as_ref(), self.barrier.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Operation::Write(sent) = &flight.operation
                && let Some(ChoiceValue::Text(value)) = sent.get(&choice)
            {
                return Some(*value);
            }
        }
        None
    }

    pub(in crate::settings::preferences) fn requested_optional_text(
        &self,
        choice: Choice,
    ) -> Option<Option<&str>> {
        if !self.choice_failed(choice)
            && let Some(ChoiceValue::OptionalText(value)) = self.write.requested.get(&choice)
        {
            return Some(value.as_deref());
        }
        for flight in [self.flight.as_ref(), self.barrier.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Operation::Write(sent) = &flight.operation
                && let Some(ChoiceValue::OptionalText(value)) = sent.get(&choice)
            {
                return Some(value.as_deref());
            }
        }
        None
    }

    fn requested_owned_text(&self, choice: Choice) -> Option<&str> {
        if !self.choice_failed(choice)
            && let Some(ChoiceValue::OwnedText(text)) = self.write.requested.get(&choice)
        {
            return Some(text.as_str());
        }
        for flight in [self.flight.as_ref(), self.barrier.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Operation::Write(sent) = &flight.operation
                && let Some(ChoiceValue::OwnedText(text)) = sent.get(&choice)
            {
                return Some(text.as_str());
            }
        }
        None
    }

    pub(in crate::settings::preferences) fn requested_last_clone_parent(&self) -> Option<&str> {
        self.requested_owned_text(Choice::LastCloneParent)
    }

    pub(in crate::settings::preferences) fn requested_last_config_file_id(&self) -> Option<&str> {
        self.requested_owned_text(Choice::LastConfigFileId)
    }

    pub(in crate::settings::preferences) fn requested_model_favorites_only(&self) -> Option<bool> {
        if !self.choice_failed(Choice::ModelFavoritesOnly)
            && let Some(ChoiceValue::Bool(enabled)) =
                self.write.requested.get(&Choice::ModelFavoritesOnly)
        {
            return Some(*enabled);
        }
        for flight in [self.flight.as_ref(), self.barrier.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Operation::Write(sent) = &flight.operation
                && let Some(ChoiceValue::Bool(enabled)) = sent.get(&Choice::ModelFavoritesOnly)
            {
                return Some(*enabled);
            }
        }
        None
    }

    pub(in crate::settings::preferences) fn reset_shortcuts(&mut self) {
        if !self.shortcuts_pending() {
            self.write
                .requested
                .retain(|k, _| !matches!(k, Choice::Shortcut(_)));
            self.write
                .failed
                .retain(|k| !matches!(k, Choice::Shortcut(_)));
            self.stage_value(Choice::ShortcutReset, ChoiceValue::Shortcut(Value::Null));
        }
    }

    pub(in crate::settings::preferences) fn shortcuts_pending(&self) -> bool {
        self.write.requested.keys().any(|choice| {
            matches!(choice, Choice::Shortcut(_) | Choice::ShortcutReset)
                && !self.choice_failed(*choice)
        })
    }

    pub(in crate::settings::preferences) fn resetting_shortcuts(&self) -> bool {
        self.write.requested.contains_key(&Choice::ShortcutReset)
    }

    fn stage_value(&mut self, choice: Choice, value: ChoiceValue) {
        if choice.is_appearance() && self.appearance_locked() {
            return;
        }
        if is_transcript(choice) {
            if let ChoiceValue::Text(value) = value {
                self.stage_transcript_batch([(choice, value)]);
            }
            return;
        }
        if !matches!(choice, Choice::Locale | Choice::Mode) {
            self.write.failed.remove(&choice);
        }
        if matches!(
            choice,
            Choice::NotificationRoute(..) | Choice::OpenCodeBinaries
        ) {
            self.read.fresh_for_write = false;
        }
        if (self.read.failed || self.confirmed_epoch != self.transport_epoch) && !self.refreshing()
        {
            self.invalidate();
        }
        self.write.requested.insert(choice, value);
        self.write.pending.insert(choice);
    }
}
