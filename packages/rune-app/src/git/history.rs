use super::{Details, Lane, Mode, Page, Read, ScrollBookmark, Ui, date};

#[derive(Default)]
pub(super) struct History {
    pub(super) page: Option<Page>,
    pub(super) dates: std::cell::RefCell<Option<(&'static str, Vec<String>)>>,
    pub(super) selected: Option<String>,
    pub(super) details: Option<Details>,
    pub(super) file: Option<String>,
}

impl History {
    pub(super) fn retained_bytes(&self) -> usize {
        let page = self.page.as_ref().map_or(0, |page| {
            page.commits.iter().fold(0usize, |total, commit| {
                total
                    .saturating_add(commit.id.len())
                    .saturating_add(commit.subject.len())
                    .saturating_add(commit.author.len())
                    .saturating_add(commit.date.len())
                    .saturating_add(commit.refs.len())
            })
        });
        let details = self.details.as_ref().map_or(0, |details| {
            details
                .id
                .len()
                .saturating_add(details.message.len())
                .saturating_add(details.files.iter().fold(0usize, |total, file| {
                    total
                        .saturating_add(file.path.len())
                        .saturating_add(file.original_path.as_deref().map_or(0, str::len))
                        .saturating_add(file.kind.len())
                }))
        });
        let dates = self
            .dates
            .borrow()
            .as_ref()
            .map_or(0, |(_, list)| list.iter().map(String::len).sum());
        page.saturating_add(details).saturating_add(dates)
    }

    pub(super) fn evict_cached(&mut self) -> usize {
        let before = self.retained_bytes();
        self.page = None;
        self.details = None;
        self.dates.borrow_mut().take();
        before
    }

    pub(super) fn dates(&self, locale: &'static str) -> std::cell::Ref<'_, [String]> {
        let mut cache = self.dates.borrow_mut();
        if cache.as_ref().is_none_or(|(cached, _)| *cached != locale) {
            *cache = Some((
                locale,
                self.page
                    .iter()
                    .flat_map(|page| &page.commits)
                    .map(|commit| date::display(&commit.date, locale))
                    .collect(),
            ));
        }
        drop(cache);
        std::cell::Ref::map(self.dates.borrow(), |cache| {
            cache
                .as_ref()
                .map_or(&[][..], |(_, dates)| dates.as_slice())
        })
    }
}

impl Ui {
    pub(super) fn more(&mut self) {
        if self.mode != Mode::History || !self.can_read_panel() {
            return;
        }
        if let Some(page) = &self.history.page
            && let Some(head) = &page.head
            && page.has_more
        {
            self.requests.start(Read::History(
                self.slug.clone(),
                Some((head.clone(), page.commits.len())),
            ));
        }
    }

    pub(super) fn select_commit(&mut self, id: String) {
        if self.mode != Mode::History
            || !self.can_read_panel()
            || !self
                .history
                .page
                .as_ref()
                .is_some_and(|page| page.commits.iter().any(|entry| entry.id == id))
        {
            return;
        }
        self.back_to_history();
        self.history_scroll.retain_for_remount();
        self.history.selected = Some(id);
        self.demand();
    }

    pub(super) fn back_to_history(&mut self) {
        self.detail_scroll = ScrollBookmark::default();
        self.history.selected = None;
        self.history.details = None;
        self.history.file = None;
        *self.requests.slot_mut(Lane::Details) = Default::default();
    }
}
