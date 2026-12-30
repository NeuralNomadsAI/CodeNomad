use super::{Preferences, ServerOwner};
use crate::backend::Backend;
use codenomad_client::{Receiver, Sender, settings::config_files as api};
use rune::TextEdit;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[cfg(test)]
mod default_selection_tests;
mod io;
mod poll;
mod server_target;
mod syntax;
#[cfg(test)]
mod tests;
mod view;

pub(super) use view::confirm_discard;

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

    pub fn has_confirm(&self) -> bool {
        self.confirm.is_some()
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

    pub(super) fn choose_with_prefs(&mut self, index: usize, prefs: &mut Preferences) {
        if self.busy() || self.read.is_some() {
            return;
        }
        if self.dirty() {
            self.confirm = Some(index);
        } else {
            self.remember_selection(index, prefs);
            self.reload(index);
        }
    }

    pub(super) fn remember_selection(&self, index: usize, prefs: &mut Preferences) {
        if self.server.is_local()
            && self.active != Some(index)
            && let Some(file) = self.files.as_ref().and_then(|files| files.get(index))
        {
            prefs.set_last_config_file_id(&file.id);
        }
    }

    pub(super) fn default_index(&self, files: &[api::File], prefs: &Preferences) -> Option<usize> {
        let remembered = self
            .server
            .is_local()
            .then(|| prefs.last_config_file_id())
            .flatten();
        default_file_index(files, remembered.as_deref())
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

    fn show_conflict(&mut self) {
        self.saved_notice = false;
        self.conflict = true;
        self.notice = Some("filesPanel.draftConflict");
    }
}

fn default_file_index(files: &[api::File], remembered: Option<&str>) -> Option<usize> {
    if files.is_empty() {
        return None;
    }
    let any_exists = files.iter().any(|f| f.exists == Some(true));
    if let Some(id) = remembered
        && let Some(index) = files.iter().position(|f| f.id == id)
        && (files[index].exists != Some(false) || !any_exists)
    {
        return Some(index);
    }
    if any_exists {
        files
            .iter()
            .rposition(|f| f.exists == Some(true) && f.language == "jsonc")
            .or_else(|| files.iter().position(|f| f.exists == Some(true)))
    } else if files.iter().any(|f| f.exists.is_some()) {
        files
            .iter()
            .rposition(|f| f.language == "jsonc")
            .or(Some(0))
    } else {
        Some(0)
    }
}
