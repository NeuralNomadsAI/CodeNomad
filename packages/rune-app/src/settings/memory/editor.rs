use super::{
    El, Layout, chrome, col, layout,
    review::{Action, Edit, Fields, Review},
    t,
};
use codenomad_client::settings::memory::{Kind, valid_title};
use rune::{edit::TextEdit, text};
use rune_theme_codenomad::{Space, TextRole, form_controls};

// Domain-specific input capacity: 8 visible lines for up to 2000-character Agent Memory entries,
// overriding `layout::textarea`'s single-line `auto_grow(1, 1)` default.
const MEMORY_BODY_VISIBLE_ROWS: usize = 8;

#[derive(Default)]
pub(in crate::settings) struct Editor {
    edit: Option<Edit>,
    owner_gen: Option<u64>,
    title: TextEdit,
    text: TextEdit,
    kind: Option<Kind>,
    confirmation: Option<Confirmation>,
    submitted: bool,
    error: Option<&'static str>,
}

#[derive(Clone, Copy)]
enum Confirmation {
    Discard,
    Forget,
    Reload,
}

impl Editor {
    pub fn open(&mut self, edit: Edit) {
        if self.edit.is_none() {
            *self = Self {
                title: TextEdit::new(&edit.entry.title),
                text: TextEdit::new(&edit.entry.text),
                kind: Some(edit.entry.kind),
                edit: Some(edit),
                ..Self::default()
            };
        }
    }

    pub fn shown(&self) -> bool {
        self.edit.is_some()
    }

    pub fn has_unsaved(&self) -> bool {
        self.edit.as_ref().is_some_and(|edit| self.dirty(edit))
    }

    pub fn busy(&self) -> bool {
        self.submitted
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_dirty(&mut self) {
        self.open(Edit::fixture());
        self.text = TextEdit::new("Unsaved text");
    }

    #[cfg(test)]
    pub(in crate::settings) fn mark_submitted(&mut self) {
        self.submitted = true;
    }

    #[cfg(test)]
    pub(in crate::settings) fn edit_text(&mut self, value: &str) {
        self.text = TextEdit::new(value);
    }

    #[cfg(test)]
    pub(in crate::settings) fn draft_text(&self) -> &str {
        &self.text.text
    }

    pub fn dismiss(&mut self) {
        if self.submitted {
            return;
        }
        if self.confirmation.take().is_some() {
            return;
        }
        if self.edit.as_ref().is_some_and(|edit| self.dirty(edit)) {
            self.confirmation = Some(Confirmation::Discard);
        } else {
            *self = Self::default();
        }
    }

    fn dirty(&self, edit: &Edit) -> bool {
        self.title.text != edit.entry.title
            || self.text.text != edit.entry.text
            || self.kind != Some(edit.entry.kind)
    }

    pub(super) fn poll(
        &mut self,
        review: &Review,
        backend: Option<&codenomad_client::backend::Backend>,
        owner_gen: u64,
    ) -> bool {
        if let Some(edit) = self.edit.as_ref() {
            let switched_owner = self.owner_gen.is_some_and(|seen| seen != owner_gen)
                || backend.is_some_and(|b| !edit.belongs_to_backend(b));
            if switched_owner {
                *self = Self::default();
                return true;
            }
            self.owner_gen = Some(owner_gen);
        }
        if self.submitted {
            if let Some(result) = self
                .edit
                .as_ref()
                .and_then(|edit| review.write_result(edit))
            {
                match result {
                    Ok(()) => *self = Self::default(),
                    Err(_) if review.reconciling() => return false,
                    Err(error) => {
                        self.error = Some(error);
                        self.submitted = false;
                    }
                };
                return true;
            }
            if !review.writing() {
                self.error = Some("settings.memory.error.conflict");
                self.submitted = false;
                return true;
            }
        }
        false
    }

    pub(super) fn view<S: 'static>(
        &self,
        review: &Review,
        access: fn(&mut S) -> &mut Self,
        apply: impl Fn(&mut S, Action) -> bool + Clone + 'static,
    ) -> Option<El> {
        let edit = self.edit.as_ref()?;
        let disabled = self.submitted || review.writing() || !review.writable(edit);
        let key = "settings.memory.error.conflict";
        let revalidation_error = review
            .failed()
            .filter(|_| !self.submitted && review.is_current(edit));
        let error = self
            .error
            .or(revalidation_error)
            .or_else(|| (!review.is_current(edit) && !self.submitted).then_some(key));
        let dark = layout::dark();
        if let Some(confirm) = self.confirmation {
            let (message, label) = match confirm {
                Confirmation::Discard | Confirmation::Reload => (
                    t("settings.memory.discard").into(),
                    t("settings.memory.discardConfirm"),
                ),
                Confirmation::Forget => (
                    t("settings.memory.forgetConfirm").replace("{title}", &edit.entry.title),
                    t("settings.memory.forget"),
                ),
            };
            return Some(
                rune_theme_codenomad::document_reader::editor::confirmation_danger(
                    dark,
                    &message,
                    t("settings.memory.cancel"),
                    label,
                    move |s: &mut S, accept, _| {
                        let editor = access(s);
                        editor.confirmation = None;
                        if !accept {
                            return;
                        }
                        match confirm {
                            Confirmation::Discard => *editor = Self::default(),
                            Confirmation::Reload => {
                                *editor = Self::default();
                                apply(s, Action::Retry);
                            }
                            Confirmation::Forget => {
                                if let Some(edit) = editor.edit.clone() {
                                    let admitted = apply(s, Action::Write(edit, None));
                                    let state = access(s);
                                    if admitted {
                                        state.error = None;
                                    }
                                    state.submitted = admitted;
                                }
                            }
                        }
                    },
                ),
            );
        }
        let title_valid = valid_title(&self.title.text);
        let text_valid = self.text.text.chars().count() <= 2000;
        let title = t("settings.memory.entryTitle");
        let body = t("settings.memory.text");
        const KINDS: [Kind; 3] = [Kind::Fact, Kind::Preference, Kind::Reference];
        let values = KINDS.map(|kind| {
            t(match kind {
                Kind::Fact => "settings.memory.type.fact",
                Kind::Preference => "settings.memory.type.preference",
                Kind::Reference => "settings.memory.type.reference",
            })
        });
        let save_apply = apply.clone();
        let form = col()
            .full_width()
            .separate(Space::Sm)
            .children(edit.entry.flagged.then(|| {
                text(t("settings.memory.excluded"))
                    .text_role(TextRole::Small)
                    .role("status")
            }))
            .child(form_controls::labeled_field_with(
                title,
                form_controls::build_text_input(
                    layout::field(&self.title)
                        .label(title)
                        .invalid(!title_valid)
                        .disabled(disabled)
                        .on_edit(move |s| &mut access(s).title),
                )
                .key("memory-title"),
                Some(&count_text(&self.title.text, 60)),
                (!title_valid).then(|| t("settings.memory.titleInvalid")),
            ))
            .child(chrome::segments(
                t("settings.memory.entryType"),
                &values,
                KINDS.iter().position(|kind| Some(*kind) == self.kind),
                disabled,
                move |s, index| access(s).kind = KINDS.get(index).copied(),
            ))
            .child(form_controls::labeled_field_with(
                body,
                form_controls::build_textarea(
                    layout::textarea(&self.text)
                        .rows(MEMORY_BODY_VISIBLE_ROWS)
                        .label(body)
                        .invalid(!text_valid)
                        .disabled(disabled)
                        .on_edit(move |s| &mut access(s).text),
                )
                .key("memory-text"),
                Some(&count_text(&self.text.text, 2000)),
                (!text_valid).then(|| t("settings.memory.textInvalid")),
            ))
            .children(error.map(|error| rune_theme_codenomad::feedback::inline_error(t(error))))
            .child(
                layout::action_row()
                    .child(chrome::primary_action(
                        t("settings.memory.save"),
                        disabled || !title_valid || !text_valid || !self.dirty(edit),
                        move |s: &mut S| {
                            let state = access(s);
                            if let (Some(edit), Some(kind)) = (state.edit.clone(), state.kind)
                                && valid_title(&state.title.text)
                                && state.text.text.chars().count() <= 2000
                            {
                                let fields = Fields {
                                    title: state.title.text.clone(),
                                    text: state.text.text.clone(),
                                    kind,
                                };
                                let admitted = save_apply(s, Action::Write(edit, Some(fields)));
                                let state = access(s);
                                if admitted {
                                    state.error = None;
                                }
                                state.submitted = admitted;
                            }
                        },
                    ))
                    .child(layout::danger_button(
                        t("settings.memory.forget"),
                        disabled,
                        move |s| {
                            access(s).confirmation = Some(Confirmation::Forget);
                        },
                    ))
                    .children(revalidation_error.map(|_| {
                        let retry = apply.clone();
                        layout::button(
                            t("settings.memory.retry"),
                            self.submitted || review.loading(),
                            move |s| {
                                retry(s, Action::Retry);
                            },
                        )
                    }))
                    .children(
                        (self.error.is_some() || (!review.is_current(edit) && !self.submitted))
                            .then(|| {
                                layout::button(
                                    t("settings.memory.reload"),
                                    self.submitted,
                                    move |s| {
                                        access(s).confirmation = Some(Confirmation::Reload);
                                    },
                                )
                            }),
                    ),
            );
        use rune_theme_codenomad::window_control::{CloseKind, close_button_with_disabled};
        Some(chrome::embedded_section(
            &edit.entry.title,
            form,
            close_button_with_disabled(
                CloseKind::Window,
                t("settings.memory.cancel"),
                self.submitted,
                move |s, _| access(s).dismiss(),
            )
            .key("memory-editor-close"),
            move |s| access(s).dismiss(),
        ))
    }
}

fn count_text(value: &str, limit: usize) -> String {
    t("settings.memory.characters")
        .replace("{count}", &value.chars().count().to_string())
        .replace("{limit}", &limit.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_tracks_unsaved_busy_and_resets_cleanly_on_close() {
        let mut editor = Editor::default();
        assert!(!editor.shown());
        assert!(!editor.has_unsaved());
        assert!(!editor.busy());

        editor.open(Edit::fixture());
        assert!(editor.shown());
        assert!(!editor.has_unsaved());

        editor.edit_text("Updated memory body");
        assert!(editor.has_unsaved());

        editor.mark_submitted();
        assert!(editor.busy());
        editor.dismiss();
        assert!(editor.shown(), "dismiss must not drop an in-flight save");

        editor.close();
        assert!(!editor.shown());
        assert!(!editor.has_unsaved());
        assert!(!editor.busy());
    }
}
