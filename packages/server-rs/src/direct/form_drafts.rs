//! Answers under way in the messengers, kept on disk: a chat goes on showing its question while the
//! server restarts.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::model::FormCard;
use crate::{fs_util::private_io, shared::panic_guard::Lock};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Draft {
    pub(super) values: Map<String, Value>,
    pub(super) step: usize,
    /// The next message is the answer, after "Other answer".
    pub(super) typing: bool,
}

type Rows = BTreeMap<String, Draft>;

pub(super) struct Drafts {
    file: PathBuf,
    /// By messenger and form.
    rows: Lock<Option<Rows>>,
}

fn key(chat: &str, form: &str) -> String {
    format!("{chat}:{form}")
}

impl Drafts {
    pub(super) fn new(data_dir: &Path) -> Self {
        Self { file: data_dir.join("direct-form-drafts.json"), rows: Lock::new(None) }
    }

    fn load<'a>(&self, slot: &'a mut Option<Rows>) -> &'a mut Rows {
        slot.get_or_insert_with(|| {
            fs::read(&self.file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
        })
    }

    pub(super) fn get(&self, chat: &str, form: &FormCard) -> Draft {
        let mut slot = self.rows.lock().unwrap();
        let mut draft = self.load(&mut slot).get(&key(chat, &form.id)).cloned().unwrap_or_default();
        draft.step = draft.step.min(form.fields.len().saturating_sub(1));
        draft
    }

    /// Saves a draft and forgets those of forms outside `pending`.
    pub(super) fn set(&self, chat: &str, form: &FormCard, draft: Draft, pending: &[(String, String)]) {
        let mut slot = self.rows.lock().unwrap();
        let rows = self.load(&mut slot);
        rows.insert(key(chat, &form.id), draft);
        rows.retain(|row, _| row.split_once(':').is_some_and(|(_, id)| pending.iter().any(|(_, form)| form == id)));
        let saved = serde_json::to_vec(rows).map_err(std::io::Error::other).and_then(|bytes| {
            self.file.parent().map_or(Ok(()), private_io::private_directory)?;
            private_io::write_private(&self.file, &bytes)
        });
        if let Err(err) = saved {
            eprintln!("direct question draft not saved: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{super::model::FormStatus, *};

    #[test]
    fn a_draft_survives_a_restart_and_goes_with_its_form() {
        let dir = crate::shared::test_dir("form-drafts");
        let form = |id: &str| FormCard {
            id: id.into(),
            session_id: "ses".into(),
            title: String::new(),
            fields: vec![json!({ "key": "a" }), json!({ "key": "b" })],
            status: FormStatus::Pending,
            answer: None,
        };
        let pending = |ids: &[&str]| ids.iter().map(|id| ("ses".to_owned(), (*id).to_owned())).collect::<Vec<_>>();
        let draft = Draft { step: 1, ..Draft::default() };
        Drafts::new(&dir).set("slack", &form("one"), draft, &pending(&["one"]));

        let drafts = Drafts::new(&dir);
        assert_eq!(drafts.get("slack", &form("one")).step, 1);
        assert_eq!(drafts.get("telegram", &form("one")).step, 0);
        drafts.set("slack", &form("two"), Draft::default(), &pending(&["two"]));
        assert_eq!(Drafts::new(&dir).get("slack", &form("one")).step, 0);
    }
}
