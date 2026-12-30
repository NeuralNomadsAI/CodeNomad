mod commands;
mod line_range;
mod lookup;
mod mentions;
pub use super::draft_media::DraftMedia;
pub(super) use commands::{CommandOrigin, parts as command_parts};
pub use line_range::LineRange;
#[cfg(test)]
mod scope_tests;
#[cfg(test)]
mod tests;

use super::{
    draft::Draft,
    tokens::{Query, query},
};
use crate::{backend::Backend, platform::reads::Reads};
use codenomad_client::prompt_catalogue::{Named, ProjectMatch};
use rune::{Key, KeyEvent, Tx, Waker, edit::TextEdit};
use rune_theme_codenomad::composer::prompt_picker::{LIST_KEY, ManualScroll, ROW_HEADING_KEY};
use std::{cell::Cell, ops::Range, rc::Rc, time::Duration};

pub(super) fn item_key(index: usize) -> String {
    format!("prompt-picker-item-{index}")
}

#[derive(Clone, Copy)]
enum Reveal {
    Idle,
    Manual,
    FollowKeyboard,
    AfterRefresh(Option<f64>),
    Reset,
}

impl Default for Reveal {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Default)]
pub struct Picker {
    backend: Option<Backend>,
    commands: commands::Commands,
    mentions: mentions::Mentions,
    dismissed_mention: Option<(usize, String)>,
    dismissed_command: Option<String>,
    current: Option<(Query, String)>,
    completed: Option<(Range<usize>, String)>,
    pub entries: Vec<Item>,
    pub selected: usize,
    selection_moved: bool,
    reveal: Rc<Cell<Reveal>>,
    attachments_supported: bool,
    skip_initial_command_refresh: bool,
    entries_scope: Rc<()>,
    binding_scope: Rc<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Media(DraftMedia),
    File(ProjectMatch),
    FileRange(ProjectMatch, LineRange),
    Agent(Named),
    Skill(Named),
    Command(Named),
}

#[derive(PartialEq, Eq)]
enum ItemIdentity<'a> {
    Media {
        name: &'a str,
        mime: &'a str,
        token: Option<&'a str>,
        raw_token: Option<&'a str>,
        bytes_ptr: usize,
        occurrence: usize,
    },
    Other(std::mem::Discriminant<Item>, &'a str),
}

impl Item {
    fn identity(&self) -> ItemIdentity<'_> {
        match self {
            Self::Media(item) => ItemIdentity::Media {
                name: item.name.as_str(),
                mime: item.mime.as_str(),
                token: item.token.as_deref(),
                raw_token: item.raw_token(),
                bytes_ptr: item.bytes_ptr(),
                occurrence: item.occurrence(),
            },
            Self::File(item) | Self::FileRange(item, _) => {
                ItemIdentity::Other(std::mem::discriminant(self), item.path.as_str())
            }
            Self::Agent(item) | Self::Skill(item) | Self::Command(item) => {
                ItemIdentity::Other(std::mem::discriminant(self), item.id.as_str())
            }
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Media(item) => &item.name,
            Self::File(item) | Self::FileRange(item, _) => &item.path,
            Self::Agent(item) | Self::Skill(item) | Self::Command(item) => &item.name,
        }
    }

    pub(super) fn display_label(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Media(item) => item.accessible_label().into(),
            Self::FileRange(item, range) => range.display_label(&item.path).into(),
            _ => self.label().into(),
        }
    }

    pub fn description(&self) -> &str {
        match self {
            Self::Media(item) => item.search_description(),
            Self::File(_) | Self::FileRange(_, _) => "",
            Self::Agent(item) | Self::Skill(item) | Self::Command(item) => &item.description,
        }
    }
}

impl Picker {
    pub(crate) fn backend(&self) -> Option<&Backend> {
        self.backend.as_ref()
    }

    pub(in crate::composer) fn mentions_directory(&self) -> Option<&str> {
        self.mentions.directory.as_deref()
    }

    pub(crate) fn binding_scope(&self) -> Rc<()> {
        Rc::clone(&self.binding_scope)
    }

    #[cfg(test)]
    pub(crate) fn add_test_command(&mut self, name: &str) {
        self.commands.items.push(Item::Command(Named {
            id: name.into(),
            name: name.into(),
            description: String::new(),
            primary: false,
            model: None,
        }));
    }

    pub fn bind(&mut self, backend: Backend) {
        let switched_session = self.backend.as_ref().is_some_and(|prev| {
            prev.base != backend.base
                || prev.workspace != backend.workspace
                || prev.session != backend.session
                || prev.session_directory != backend.session_directory
                || !prev.client.same_connection(&backend.client)
        });
        if self.skip_initial_command_refresh
            && self
                .backend
                .as_ref()
                .is_some_and(|prev| prev.session == backend.session && prev.same_checkout(&backend))
        {
            self.backend = Some(backend);
            return;
        }
        let same_checkout = self
            .backend
            .as_ref()
            .is_some_and(|prev| prev.same_checkout(&backend));
        let intent = self.commands.intent.take();
        let previous_mentions = same_checkout.then(|| std::mem::take(&mut self.mentions));
        let binding_scope = if switched_session {
            Rc::new(())
        } else {
            Rc::clone(&self.binding_scope)
        };
        *self = Self {
            backend: Some(backend),
            binding_scope,
            ..Self::default()
        };
        if let Some(previous) = previous_mentions {
            self.mentions.reuse_checkout(previous);
        }
        self.commands.intent = intent;
    }

    pub(crate) fn reuse_checkout(&mut self, previous: Self, backend: &Backend) {
        let intent = self.commands.intent.take();
        self.commands = previous.commands;
        self.skip_initial_command_refresh = self.commands_settled() || self.commands.loading();
        self.commands.intent = intent;
        self.mentions.reuse_checkout(previous.mentions);
        self.backend = Some(backend.clone());
    }

    pub fn open(&self) -> bool {
        self.current.is_some()
    }

    pub fn blocks_send(&self) -> bool {
        self.open() && (!self.entries.is_empty() || self.mentions_range_intent())
    }

    fn mentions_range_intent(&self) -> bool {
        matches!(
            self.current.as_ref(),
            Some((Query::Mention(_), query))
                if !matches!(line_range::parse(query), line_range::MentionQuery::Plain(_))
        )
    }

    pub fn slash(&self) -> bool {
        matches!(self.current, Some((Query::Command(_), _)))
    }

    pub fn attachments_supported(&self) -> bool {
        self.attachments_supported
    }

    pub fn set_attachments_supported(&mut self, supported: bool) {
        if self.attachments_supported != supported {
            self.attachments_supported = supported;
            if self.open() && !self.slash() {
                self.refresh_preserving_selection();
            }
        }
    }

    pub fn mentions_changed(&mut self, reads: &Reads, wake: &Waker) {
        if self.open() && !self.slash() {
            self.mentions
                .catalogue_changed(self.backend.as_ref(), reads, wake);
        } else {
            self.mentions.invalidate_catalog();
        }
    }

    pub(super) fn reading_mentions(&self) -> bool {
        self.mentions.catalog_read.is_some()
    }

    /// The agents of the `@` list and their directory, when it holds a read made since the last change.
    pub(super) fn listed_agents(&self) -> Option<(&str, Vec<Named>)> {
        self.mentions.listed_agents()
    }

    pub fn loading(&self) -> bool {
        if self.slash() {
            self.commands.loading()
        } else {
            self.mentions.loading()
        }
    }

    pub fn error(&self) -> bool {
        if self.slash() {
            self.commands.error()
        } else {
            self.mentions.error()
        }
    }

    pub fn close(&mut self, text: &str) {
        let current = self.current.take();
        self.reset();
        match current {
            Some((Query::Mention(range), query)) => {
                self.dismissed_mention = Some((range.start, query));
            }
            Some((Query::Command(_), _)) => self.dismissed_command = Some(text.into()),
            None => {}
        }
    }

    pub fn reset(&mut self) {
        self.entries_scope = Rc::new(());
        self.current = None;
        self.completed = None;
        self.dismissed_mention = None;
        self.dismissed_command = None;
        self.entries.clear();
        self.selection_moved = false;
        self.reveal = Rc::new(Cell::new(Reveal::Idle));
        self.mentions.reset();
    }

    pub fn changed(&mut self, edit: &TextEdit, draft: &Draft, reads: &Reads, wake: &Waker) {
        self.commands.retain_intent(&edit.text);
        let Some(token) = self.token(edit) else {
            self.reset();
            return;
        };
        let range = match &token {
            Query::Command(range) | Query::Mention(range) => range,
        };
        let query = &edit.text[range.start + 1..range.end];
        if match token {
            Query::Mention(_) => self
                .dismissed_mention
                .as_ref()
                .is_some_and(|(start, prev)| *start == range.start && prev == query),
            Query::Command(_) => self.dismissed_command.as_deref() == Some(edit.text.as_str()),
        } {
            return;
        }
        self.dismissed_mention = None;
        self.dismissed_command = None;
        let slash = matches!(token, Query::Command(_));
        let same_mode = self.open() && slash == self.slash();
        if self
            .current
            .as_ref()
            .is_some_and(|(old, prev)| old == &token && prev == query)
        {
            if !slash && self.mentions.sync_media(draft) {
                self.refresh_preserving_selection();
            }
            return;
        }
        if !same_mode {
            self.reset();
        }
        if slash {
            if !same_mode {
                self.refresh_commands(reads, wake);
            }
        } else {
            self.mentions.sync_media(draft);
            self.mentions
                .search(self.backend.as_ref(), query, !same_mode, reads, wake);
        }
        self.current = Some((token, query.to_owned()));
        self.selected = 0;
        self.selection_moved = false;
        self.reveal = Rc::new(Cell::new(Reveal::Reset));
        self.refresh_entries();
    }

    pub fn draft_updated(&mut self, edit: &TextEdit, draft: &Draft, reads: &Reads, wake: &Waker) {
        if self.open() {
            self.changed(edit, draft, reads, wake);
        }
    }

    pub fn poll(&mut self, reads: &Reads, wake: &Waker, tx: &mut Tx) -> bool {
        let commands = self.commands.poll(self.backend.as_ref(), reads, wake);
        let mentions = self.mentions.poll(self.backend.as_ref(), reads, wake);
        if self.open() && if self.slash() { commands } else { mentions } {
            self.refresh_preserving_selection();
        }
        match self.reveal.get() {
            Reveal::AfterRefresh(None) => {
                // Give this frame's native scroll a chance to publish its offset.
                self.reveal.set(Reveal::AfterRefresh(Some(tx.clock())));
                tx.wake_after(Duration::ZERO);
            }
            Reveal::AfterRefresh(Some(clock)) if clock == tx.clock() => {
                tx.wake_after(Duration::ZERO);
            }
            Reveal::Reset | Reveal::AfterRefresh(_) if tx.input_waiting() => {
                // Input is dispatched after poll; it takes priority over background scroll.
                tx.wake_after(Duration::ZERO);
            }
            Reveal::Reset => {
                self.reveal.set(Reveal::Idle);
                tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
            }
            Reveal::AfterRefresh(_) => {
                self.reveal.set(if self.selection_moved {
                    Reveal::FollowKeyboard
                } else {
                    Reveal::Idle
                });
                self.reveal_selection(tx);
            }
            Reveal::Idle | Reveal::Manual | Reveal::FollowKeyboard => {}
        }
        commands || mentions
    }

    fn refresh_preserving_selection(&mut self) {
        let previous = std::mem::take(&mut self.entries);
        let selected = self.selected;
        let active = (self.slash() || self.selection_moved)
            .then(|| previous.get(selected))
            .flatten();
        self.refresh_entries();
        let active = active.and_then(|active| {
            self.entries
                .iter()
                .position(|item| item.identity() == active.identity())
        });
        self.selection_moved &= active.is_some();
        self.selected = active.unwrap_or(0);
        if matches!(self.reveal.get(), Reveal::FollowKeyboard)
            && previous.get(..=selected) != self.entries.get(..=self.selected)
        {
            self.reveal.set(Reveal::AfterRefresh(None));
        }
    }

    fn token(&self, edit: &TextEdit) -> Option<Query> {
        let caret = edit.range().0;
        if let Some((range, prefix)) = &self.completed
            && edit.text.get(range.clone()) == Some(prefix.as_str())
            && super::tokens::mention_start(&edit.text, range.start)
            && edit
                .text
                .get(range.end..caret)
                .is_some_and(|tail| !tail.contains(super::tokens::whitespace))
        {
            return Some(Query::Mention(range.start..caret));
        }
        query(&edit.text, caret)
    }

    fn refresh_entries(&mut self) {
        let Some((token, text)) = &self.current else {
            return;
        };
        self.entries_scope = Rc::new(());
        self.entries.clear();
        if matches!(token, Query::Command(_)) {
            let builtins = super::slash_builtin::catalogue_items();
            let mut combined = Vec::with_capacity(self.commands.items.len() + builtins.len());
            combined.push(builtins[0].clone());
            combined.extend(
                self.commands
                    .items
                    .iter()
                    .filter(|item| !super::slash_builtin::is_builtin_name(item.label()))
                    .cloned(),
            );
            combined.extend(builtins[1..].iter().cloned());
            matching(&combined, text, &mut self.entries);
            let query = text.trim().to_lowercase();
            self.entries.sort_by_cached_key(|item| {
                let name = item.label().to_lowercase();
                (!name.starts_with(&query), !name.contains(&query))
            });
        } else {
            self.mentions.entries(text, &mut self.entries);
            if !self.attachments_supported {
                self.entries
                    .retain(|item| !matches!(item, Item::Skill(_) | Item::Media(_)));
            }
        }
    }

    pub fn key(&mut self, text: &str, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Up => self.selected = self.selected.saturating_sub(1),
            Key::Down => {
                self.selected = (self.selected + 1).min(self.entries.len().saturating_sub(1))
            }
            Key::Escape => {
                self.close(text);
                return true;
            }
            _ => return false,
        }
        if let Some(item) = self.entries.get(self.selected) {
            self.selection_moved = true;
            if !matches!(self.reveal.get(), Reveal::Manual) {
                self.reveal.set(Reveal::FollowKeyboard);
            }
            rune_theme_codenomad::layout::announce_polite(tx, item.display_label());
            // Reveal every arrow in its input frame, even under continuous key repeat.
            self.reveal_selection(tx);
        }
        true
    }

    fn reveal_selection(&self, tx: &mut Tx) {
        if self.selected < self.entries.len() {
            let key = item_key(self.selected);
            tx.scroll_into_view_in(LIST_KEY, &key);
            // A wrapped description can be taller than the viewport.
            tx.scroll_into_view_in(LIST_KEY, format!("{key}/{ROW_HEADING_KEY}"));
        }
    }

    pub(super) fn on_manual_scroll(&self) -> impl Fn(ManualScroll) + Clone + 'static {
        let reveal = Rc::clone(&self.reveal);
        move |event| {
            // After a user scroll, only explicit navigation repositions this query.
            // Rune can apply later deltas of the same gesture before reporting offsets.
            if matches!(event, ManualScroll::WheelInput) || !matches!(reveal.get(), Reveal::Reset) {
                reveal.set(Reveal::Manual);
            }
        }
    }

    pub fn entries_scope(&self) -> Rc<()> {
        Rc::clone(&self.entries_scope)
    }

    pub fn same_entries(&self, scope: &Rc<()>) -> bool {
        Rc::ptr_eq(&self.entries_scope, scope)
    }

    pub fn activate(&mut self, index: usize, scope: &Rc<()>) -> bool {
        if self.same_entries(scope) && index < self.entries.len() {
            self.selection_moved = true;
            if !matches!(self.reveal.get(), Reveal::Manual) {
                self.reveal.set(Reveal::Idle);
            }
            return std::mem::replace(&mut self.selected, index) != index;
        }
        false
    }

    pub(in crate::composer) fn pending_file_range(
        &self,
        edit: &TextEdit,
        index: usize,
        tab: bool,
        path_only: bool,
    ) -> Option<(Range<usize>, String, LineRange)> {
        if !self.attachments_supported || tab || path_only {
            return None;
        }
        let (token @ Query::Mention(range), query) = self.current.as_ref()? else {
            return None;
        };
        if edit.text.get(range.start + 1..range.end) != Some(query.as_str())
            || self.token(edit).as_ref() != Some(token)
        {
            return None;
        }
        let Item::FileRange(file, lines) = self.entries.get(index)? else {
            return None;
        };
        if file.kind == codenomad_client::files::EntryKind::Directory {
            return None;
        }
        Some((
            range.clone(),
            file.path.trim_end_matches('/').to_owned(),
            *lines,
        ))
    }

    pub fn choose(
        &mut self,
        edit: &mut TextEdit,
        draft: &mut Draft,
        index: usize,
        tab: bool,
        path_only: bool,
    ) -> bool {
        let Some((token, query)) = self.current.as_ref() else {
            return false;
        };
        let range = match token {
            Query::Command(range) | Query::Mention(range) => range,
        };
        if edit.text.get(range.start + 1..range.end) != Some(query.as_str()) {
            return false;
        }
        let Some(item) = self.entries.get(index) else {
            return false;
        };
        match (token, item) {
            (Query::Command(range), Item::Command(command)) if edit.text.starts_with('/') => {
                self.commands.choose(edit, range.clone(), command)
            }
            (Query::Mention(range), _) if self.token(edit).as_ref() == Some(token) => {
                let mode = if !self.attachments_supported {
                    mentions::Mode::Text
                } else if path_only {
                    mentions::Mode::Path
                } else {
                    mentions::Mode::Attachment
                };
                let Some(chosen) =
                    self.mentions
                        .choose(edit, draft, range.clone(), item, tab, mode)
                else {
                    return false;
                };
                if let mentions::Chosen::Completed { prefix_len } = chosen {
                    let completed = range.start..range.start + prefix_len;
                    self.completed = edit
                        .text
                        .get(completed.clone())
                        .filter(|text| text.contains(super::tokens::whitespace))
                        .map(|text| (completed, text.to_owned()));
                    return true;
                }
            }
            _ => return false,
        }
        self.close(&edit.text);
        true
    }
}

fn matching(items: &[Item], text: &str, out: &mut Vec<Item>) {
    let query = text.trim().to_lowercase();
    out.extend(
        items
            .iter()
            .filter(|item| {
                codenomad_client::contains_lowercased(item.label(), &query)
                    || codenomad_client::contains_lowercased(item.description(), &query)
            })
            .cloned(),
    );
}

fn replace(edit: &mut TextEdit, range: Range<usize>, insertion: &str) {
    if edit.text.get(range.clone()).is_some() {
        edit.set_selection(range.start, range.end);
        edit.insert(insertion);
    }
}
