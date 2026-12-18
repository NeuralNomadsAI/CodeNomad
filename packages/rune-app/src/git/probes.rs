use super::{
    Changes, Details, History, Lane, Mode, Page, Preview, Refusal, Source, Ui, Value, Worktrees,
    can_place, request,
};

pub(crate) fn probe_observable_error(s: &crate::State) -> Option<String> {
    let ui = s.git.owner.as_ref()?;
    for (name, lane) in request::LANES {
        if let Some(error) = &ui.requests.slot(lane).error {
            return Some(format!("git slot {name}: {}", error.localized()));
        }
    }
    if let Some((false, message)) = &ui.mutation_message {
        return Some(format!("git mutation error: {}", message.localized()));
    }
    None
}

pub(crate) fn probe_slots_diagnostic(s: &crate::State) -> String {
    let Some(ui) = s.git.owner.as_ref() else {
        return "git_owner=None".into();
    };
    let slots = request::LANES
        .iter()
        .map(|(name, lane)| {
            let slot = ui.requests.slot(*lane);
            format!(
                "{name}(busy={},dirty={},err={:?})",
                slot.busy(),
                slot.dirty,
                slot.error.as_ref().map(request::GitMessage::localized)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "online={}, shown={}, mode={:?}, slug={}, session_slug={}, can_change_index={}, can_commit={}, can_place={}, mutation={:?}, mutation_message={:?}, slots=[{slots}]",
        ui.online,
        ui.shown,
        ui.mode,
        ui.slug,
        ui.session_slug,
        ui.can_change_index(),
        ui.can_commit(),
        can_place(s),
        ui.requests.mutation,
        ui.mutation_message
            .as_ref()
            .map(|(ok, message)| (*ok, message.localized()))
    )
}

#[cfg(test)]
impl Ui {
    pub(crate) fn fixture_set_mutation_error(&mut self, message: &str) {
        self.mutation_message = Some((false, super::GitMessage::Raw(message.into())));
    }

    pub(crate) fn fixture_set_index_stale(&mut self, stale: bool) {
        self.index_checked = if stale {
            None
        } else {
            Some(self.index_revision)
        };
    }

    pub(crate) fn fixture_set_history_dirty(&mut self, dirty: bool) {
        self.requests.slot_mut(Lane::History).dirty = dirty;
    }
}

impl Ui {
    pub(crate) fn load_scene(
        &mut self,
        mode: Mode,
        inventory: Worktrees,
        statuses: Vec<codenomad_client::git::Status>,
        commits: Page,
        path: &str,
        diff: codenomad_client::git::Diff,
    ) {
        self.accept(Lane::Worktrees, Value::Worktrees(inventory));
        self.accept(
            Lane::Changes,
            Value::Changes(statuses, None, self.index_revision),
        );
        self.accept(Lane::History, Value::History(commits, false));
        self.replace_preview(Preview {
            source: Source::Local(codenomad_client::git::Section::Staged),
            path: path.into(),
            original_path: None,
        });
        self.accept(Lane::Preview, Value::Preview(diff));
        self.mode = mode;
        self.online = true;
        self.shown = true;
    }

    pub(crate) fn load_commit_scene(&mut self, details: Details) {
        self.history.selected = Some(details.id.clone());
        self.accept(Lane::Details, Value::Details(details));
    }

    pub(crate) fn load_empty_scene(&mut self, state: &str) {
        self.close_preview();
        let refusal = match state {
            "no-git" => Some(Refusal::new(503, Some("git_required".into()), None)),
            "error" if self.mode == Mode::Changes => Some(Refusal::new(
                500,
                None,
                Some("fixture status refused".into()),
            )),
            "error" => Some(Refusal::new(
                500,
                None,
                Some("fixture history refused".into()),
            )),
            _ => None,
        };
        if self.mode == Mode::Changes {
            self.changes = Changes::default();
            if let Some(refusal) = refusal {
                self.read_failed(Lane::Changes, refusal.into());
            } else {
                self.accept(
                    Lane::Changes,
                    Value::Changes(vec![], None, self.index_revision),
                );
            }
        } else if self.mode == Mode::History {
            self.history = History::default();
            if let Some(refusal) = refusal {
                self.read_failed(Lane::History, refusal.into());
            } else {
                self.accept(
                    Lane::History,
                    Value::History(
                        Page {
                            head: None,
                            commits: vec![],
                            has_more: false,
                        },
                        false,
                    ),
                );
            }
        }
    }
}
