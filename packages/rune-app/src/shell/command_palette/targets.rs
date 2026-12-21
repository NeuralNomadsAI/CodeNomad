//! Unified Command Palette ranking and grouping for commands, loaded-session
//! targets, and on-demand Workspace file paths.
use super::{
    commands::{self, Category, CommandItem},
    files::FileTarget,
    item_key,
    search::{FieldRole, MatchRank, PreparedQuery, QueryParse, SearchScratch},
};
use crate::{
    State, settings,
    strings::{locale, t},
    workspace::{self, SessionTarget},
};
use std::{
    borrow::Cow,
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, HashMap},
};

pub(super) const MAX_SESSION_RESULTS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    Command(Category),
    Sessions,
    Files,
}

impl Group {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Command(category) => category.label(),
            Self::Sessions => t("commandPalette.category.sessions"),
            Self::Files => t("commandPalette.category.files"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum EntryId {
    Command(&'static str),
    Session(SessionTarget),
    File(FileTarget),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Selection {
    /// Default selection not yet pinned for the current query (e.g. `query_for_test`).
    Pending,
    /// Pinned to a specific rendered or navigated target; never falls back if missing.
    Pinned(EntryId),
    /// Initial evaluation for this query generation matched nothing; stays inert on Enter
    /// while pending and may promote the first entry only after a sole Files group displays.
    InitialEmpty(u64),
    /// Explicitly empty selection with no automatic promotion.
    Empty,
}

impl Default for Selection {
    fn default() -> Self {
        Self::Pending
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PaletteEntry {
    pub id: EntryId,
    pub label: Cow<'static, str>,
    pub description: Option<Cow<'static, str>>,
    pub group: Group,
    pub shortcut_id: Option<&'static str>,
    pub disabled: bool,
    pub exact_match: bool,
}

pub(super) fn session_item_key(target: &SessionTarget) -> String {
    format!(
        "command-palette-session-{}-{}",
        target.tab_key(),
        target.session_id()
    )
}

pub(super) fn file_item_key(target: &FileTarget) -> String {
    format!("command-palette-file-{}-{}", target.token(), target.path())
}

impl PaletteEntry {
    pub(super) fn row_key(&self) -> String {
        match &self.id {
            EntryId::Command(id) => item_key(id),
            EntryId::Session(target) => session_item_key(target),
            EntryId::File(target) => file_item_key(target),
        }
    }

    #[cfg(test)]
    pub(super) fn command_id(&self) -> Option<&'static str> {
        match self.id {
            EntryId::Command(id) => Some(id),
            EntryId::Session(_) | EntryId::File(_) => None,
        }
    }

    pub(super) fn shortcut(&self, s: &State) -> Option<String> {
        let id = self.shortcut_id?;
        let label = settings::shortcut_label(s, id);
        (!label.is_empty()).then_some(label)
    }

    fn from_command(item: CommandItem, exact_match: bool) -> Self {
        Self {
            id: EntryId::Command(item.id),
            label: item.label,
            description: item.description,
            group: Group::Command(item.category),
            shortcut_id: item.shortcut_id,
            disabled: item.disabled,
            exact_match,
        }
    }

    fn from_file(file: FileTarget) -> Self {
        let (description, label) = match file.path().rsplit_once('/') {
            Some((dir, name)) => (
                Some(Cow::Owned(dir.to_owned())),
                Cow::Owned(name.to_owned()),
            ),
            None => (None, Cow::Owned(file.path().to_owned())),
        };
        Self {
            id: EntryId::File(file),
            label,
            description,
            group: Group::Files,
            shortcut_id: None,
            disabled: false,
            exact_match: false,
        }
    }
}

struct RankedSession {
    rank: MatchRank,
    ordinal: usize,
    target: SessionTarget,
    label: String,
    tab_detail_idx: usize,
    disabled: bool,
}

impl RankedSession {
    /// Worst-first key for the bounded max-heap: lowest rank, then largest ordinal.
    fn eviction_key(&self) -> (Reverse<MatchRank>, usize) {
        (Reverse(self.rank), self.ordinal)
    }
}

impl PartialEq for RankedSession {
    fn eq(&self, other: &Self) -> bool {
        self.eviction_key() == other.eviction_key()
    }
}

impl Eq for RankedSession {}

impl PartialOrd for RankedSession {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RankedSession {
    fn cmp(&self, other: &Self) -> Ordering {
        self.eviction_key().cmp(&other.eviction_key())
    }
}

fn query_targets_session_id(trimmed_query: &str) -> bool {
    trimmed_query.split_whitespace().any(|token| {
        token
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("ses_"))
    })
}

#[allow(clippy::too_many_arguments)]
fn score_session_fields(
    prepared: &PreparedQuery,
    scratch: &mut SearchScratch,
    trimmed_query: &str,
    id_query: bool,
    sessions_group_label: &str,
    title: &str,
    session_id: &str,
    project_label: &str,
    server_label: Option<&str>,
) -> Option<MatchRank> {
    let id_role = if id_query || session_id.eq_ignore_ascii_case(trimmed_query) {
        FieldRole::Primary
    } else {
        FieldRole::Secondary
    };
    let mut fields = [(FieldRole::Primary, ""); 5];
    fields[0] = (FieldRole::Primary, title);
    fields[1] = (id_role, session_id);
    fields[2] = (FieldRole::Context, project_label);
    let mut len = 3;
    if let Some(server) = server_label.filter(|s| !s.is_empty()) {
        fields[len] = (FieldRole::Context, server);
        len += 1;
    }
    fields[len] = (FieldRole::Context, sessions_group_label);
    len += 1;
    prepared.score_fields(&fields[..len], scratch)
}

fn base_project_detail(project_label: &str, server_label: Option<&str>) -> String {
    match server_label.filter(|s| !s.is_empty()) {
        Some(server) => format!("{project_label} · {server}"),
        None => project_label.to_owned(),
    }
}

pub(super) fn visible_entries(s: &State) -> Vec<PaletteEntry> {
    visible_entries_for_query(s, &s.command_palette.query.text)
}

pub(super) fn visible_entries_for_query(s: &State, query: &str) -> Vec<PaletteEntry> {
    let lang = locale();
    let mut command_items = commands::collect(s);
    command_items.sort_by_key(|item| item.category);

    let prepared = match PreparedQuery::parse(lang, query) {
        QueryParse::Empty => {
            return command_items
                .into_iter()
                .map(|item| PaletteEntry::from_command(item, false))
                .collect();
        }
        QueryParse::NoMatch => return Vec::new(),
        QueryParse::Ready(prepared) => prepared,
    };

    command_items.extend(commands::collect_search_settings_sections(s, query));

    let mut scratch = SearchScratch::default();
    let scored_commands =
        prepared.rank_scored(&command_items, &mut scratch, |p, sc, cmd| cmd.rank(p, sc));

    let trimmed_query = query.trim();
    let id_query = query_targets_session_id(trimmed_query);
    let untitled = t("sessionList.session.untitled");
    let sessions_group_label = Group::Sessions.label();

    let mut session_heap: BinaryHeap<RankedSession> = BinaryHeap::new();
    let mut tab_details: Vec<Option<String>> = Vec::new();
    let mut ordinal: usize = 0;

    workspace::visit_loaded_session_targets(s, |candidate| {
        let current_ordinal = ordinal;
        ordinal += 1;
        let trimmed_title = candidate.title.trim();
        let display_title = if trimmed_title.is_empty() {
            untitled
        } else {
            trimmed_title
        };
        let Some(rank) = score_session_fields(
            &prepared,
            &mut scratch,
            trimmed_query,
            id_query,
            sessions_group_label,
            display_title,
            candidate.session_id,
            candidate.project_label,
            candidate.server_label,
        ) else {
            return;
        };
        let incoming_key = (Reverse(rank), current_ordinal);
        if session_heap.len() >= MAX_SESSION_RESULTS {
            if session_heap
                .peek()
                .is_some_and(|worst| incoming_key >= worst.eviction_key())
            {
                return;
            }
            session_heap.pop();
        }
        let tab_idx = candidate.tab_index();
        if tab_details.len() <= tab_idx {
            tab_details.resize_with(tab_idx + 1, || None);
        }
        if tab_details[tab_idx].is_none() {
            tab_details[tab_idx] = Some(base_project_detail(
                candidate.project_label,
                candidate.server_label,
            ));
        }
        session_heap.push(RankedSession {
            rank,
            ordinal: current_ordinal,
            target: candidate.target(),
            label: display_title.to_owned(),
            tab_detail_idx: tab_idx,
            disabled: !candidate.can_open,
        });
    });

    let mut top_sessions = session_heap.into_vec();
    top_sessions.sort_unstable_by_key(|session| (Reverse(session.rank), session.ordinal));

    let mut group_order: Vec<(Reverse<MatchRank>, Group)> = Vec::with_capacity(6);
    for &(index, rank) in &scored_commands {
        let group = Group::Command(command_items[index].category);
        if !group_order.iter().any(|&(_, g)| g == group) {
            group_order.push((Reverse(rank), group));
        }
    }
    if let Some(best_session) = top_sessions.first() {
        group_order.push((Reverse(best_session.rank), Group::Sessions));
    }
    group_order.sort_by_key(|&(rank_key, group)| (rank_key, group));

    let duplicate_flags: Vec<bool> = {
        let mut counts: HashMap<(&str, &str), usize> = HashMap::with_capacity(top_sessions.len());
        for session in &top_sessions {
            let detail = tab_details[session.tab_detail_idx].as_deref().unwrap_or("");
            *counts.entry((session.label.as_str(), detail)).or_insert(0) += 1;
        }
        top_sessions
            .iter()
            .map(|session| {
                let detail = tab_details[session.tab_detail_idx].as_deref().unwrap_or("");
                counts
                    .get(&(session.label.as_str(), detail))
                    .copied()
                    .unwrap_or(0)
                    > 1
            })
            .collect()
    };

    let mut command_slots: Vec<Option<CommandItem>> = command_items.into_iter().map(Some).collect();
    let mut session_entries: Option<Vec<PaletteEntry>> = Some(
        top_sessions
            .into_iter()
            .zip(duplicate_flags)
            .map(|(session, duplicate_visible)| {
                let base_detail = tab_details[session.tab_detail_idx].as_deref().unwrap_or("");
                let sid = session.target.session_id();
                let show_id =
                    duplicate_visible || id_query || sid.eq_ignore_ascii_case(trimmed_query);
                let description = if show_id {
                    format!("{base_detail} · {sid}")
                } else {
                    base_detail.to_owned()
                };
                PaletteEntry {
                    id: EntryId::Session(session.target),
                    label: Cow::Owned(session.label),
                    description: Some(Cow::Owned(description)),
                    group: Group::Sessions,
                    shortcut_id: None,
                    disabled: session.disabled,
                    exact_match: session.rank.is_exact(),
                }
            })
            .collect(),
    );

    let session_count = session_entries.as_ref().map_or(0, Vec::len);
    let mut ordered = Vec::with_capacity(scored_commands.len() + session_count);
    for (_, group) in group_order {
        match group {
            Group::Command(category) => {
                for &(index, rank) in &scored_commands {
                    if command_slots[index]
                        .as_ref()
                        .is_some_and(|item| item.category == category)
                        && let Some(item) = command_slots[index].take()
                    {
                        ordered.push(PaletteEntry::from_command(item, rank.is_exact()));
                    }
                }
            }
            Group::Sessions => {
                if let Some(entries) = session_entries.take() {
                    ordered.extend(entries);
                }
            }
            Group::Files => {}
        }
    }
    let file_targets = s.command_palette.files.matching_paths(s, query);
    ordered.reserve(file_targets.len());
    for file in file_targets {
        ordered.push(PaletteEntry::from_file(file.clone()));
    }
    ordered
}

pub(super) fn default_selection(items: &[PaletteEntry]) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    if items[0].disabled && items[0].exact_match {
        return Some(0);
    }
    items.iter().position(|item| !item.disabled).or(Some(0))
}

/// Resolves the active row index. A pinned selection (`Selection::Pinned`) never falls back to a
/// different item if that target disappeared, and empty selections stay inert until promoted
/// after display or navigated explicitly.
pub(super) fn resolve_selection(items: &[PaletteEntry], current: &Selection) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    match current {
        Selection::Pinned(id) => items.iter().position(|item| &item.id == id),
        Selection::InitialEmpty(_) | Selection::Empty => None,
        Selection::Pending => default_selection(items),
    }
}
