//! Unified Command Palette entries combining static commands with loaded-session
//! targets (and extensible to future file targets) over `search::rank_scored`.
use super::{
    commands::{self, Category, CommandItem},
    item_key,
    search::{self, FieldRole, MatchRank, PreparedQuery, QueryParse, SearchScratch},
};
use crate::{
    State, settings,
    strings::{locale, t},
    workspace::{self, SessionTarget},
};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    Command(Category),
    Sessions,
}

impl Group {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Command(category) => category.label(),
            Self::Sessions => t("commandPalette.category.sessions"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum EntryId {
    Command(&'static str),
    Session(SessionTarget),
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

impl PaletteEntry {
    pub(super) fn row_key(&self) -> String {
        match &self.id {
            EntryId::Command(id) => item_key(id),
            EntryId::Session(target) => session_item_key(target),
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
}

struct MatchedSession {
    target: SessionTarget,
    label: String,
    project_label: String,
    server_label: Option<String>,
    disabled: bool,
}

enum Candidate {
    Command(CommandItem),
    Session(MatchedSession),
}

impl Candidate {
    fn group(&self) -> Group {
        match self {
            Self::Command(item) => Group::Command(item.category),
            Self::Session(_) => Group::Sessions,
        }
    }
}

fn query_targets_session_id(trimmed_query: &str) -> bool {
    trimmed_query.split_whitespace().any(|token| {
        token
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("ses_"))
    })
}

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
    let mut fields = Vec::with_capacity(5);
    fields.push((FieldRole::Primary, title));
    fields.push((id_role, session_id));
    fields.push((FieldRole::Context, project_label));
    if let Some(server) = server_label.filter(|s| !s.is_empty()) {
        fields.push((FieldRole::Context, server));
    }
    fields.push((FieldRole::Context, sessions_group_label));
    prepared.score_fields(&fields, scratch)
}

fn base_project_detail(project_label: &str, server_label: Option<&str>) -> String {
    match server_label.filter(|s| !s.is_empty()) {
        Some(server) => format!("{project_label} · {server}"),
        None => project_label.to_owned(),
    }
}

pub(super) fn visible_entries(s: &State) -> Vec<PaletteEntry> {
    let query = &s.command_palette.query.text;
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

    let trimmed_query = query.trim();
    let id_query = query_targets_session_id(trimmed_query);
    let untitled = t("sessionList.session.untitled");
    let sessions_group_label = Group::Sessions.label();

    let mut candidates: Vec<Candidate> =
        command_items.into_iter().map(Candidate::Command).collect();
    let mut scratch = SearchScratch::default();
    workspace::visit_loaded_session_targets(s, |candidate| {
        let trimmed_title = candidate.title.trim();
        let display_title = if trimmed_title.is_empty() {
            untitled
        } else {
            trimmed_title
        };
        if score_session_fields(
            &prepared,
            &mut scratch,
            trimmed_query,
            id_query,
            sessions_group_label,
            display_title,
            candidate.session_id,
            candidate.project_label,
            candidate.server_label,
        )
        .is_some()
        {
            candidates.push(Candidate::Session(MatchedSession {
                target: candidate.target(),
                label: display_title.to_owned(),
                project_label: candidate.project_label.to_owned(),
                server_label: candidate.server_label.map(str::to_owned),
                disabled: !candidate.can_open,
            }));
        }
    });

    let Some(scored) =
        search::rank_scored(
            lang,
            query,
            &candidates,
            |prepared, scratch, item| match item {
                Candidate::Command(cmd) => cmd.rank(prepared, scratch),
                Candidate::Session(session) => score_session_fields(
                    prepared,
                    scratch,
                    trimmed_query,
                    id_query,
                    sessions_group_label,
                    &session.label,
                    session.target.session_id(),
                    &session.project_label,
                    session.server_label.as_deref(),
                ),
            },
        )
    else {
        return Vec::new();
    };

    let mut session_details: Vec<(String, String)> = Vec::new();
    for &(index, _) in &scored {
        if let Candidate::Session(session) = &candidates[index] {
            session_details.push((
                session.label.clone(),
                base_project_detail(&session.project_label, session.server_label.as_deref()),
            ));
        }
    }

    let mut group_order = Vec::with_capacity(6);
    for &(index, _) in &scored {
        let group = candidates[index].group();
        if !group_order.contains(&group) {
            group_order.push(group);
        }
    }

    let mut slots: Vec<Option<Candidate>> = candidates.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(scored.len());
    for group in group_order {
        for &(index, rank) in &scored {
            if slots[index]
                .as_ref()
                .is_some_and(|item| item.group() == group)
                && let Some(candidate) = slots[index].take()
            {
                let exact = rank.is_exact();
                match candidate {
                    Candidate::Command(item) => {
                        ordered.push(PaletteEntry::from_command(item, exact));
                    }
                    Candidate::Session(session) => {
                        let base_detail = base_project_detail(
                            &session.project_label,
                            session.server_label.as_deref(),
                        );
                        let duplicate_visible = session_details
                            .iter()
                            .filter(|(label, detail)| {
                                *label == session.label && *detail == base_detail
                            })
                            .count()
                            > 1;
                        let sid = session.target.session_id();
                        let show_id = duplicate_visible
                            || id_query
                            || sid.eq_ignore_ascii_case(trimmed_query);
                        let description = if show_id {
                            format!("{base_detail} · {sid}")
                        } else {
                            base_detail
                        };
                        ordered.push(PaletteEntry {
                            id: EntryId::Session(session.target),
                            label: Cow::Owned(session.label),
                            description: Some(Cow::Owned(description)),
                            group: Group::Sessions,
                            shortcut_id: None,
                            disabled: session.disabled,
                            exact_match: exact,
                        });
                    }
                }
            }
        }
    }
    ordered
}

/// Resolves the active row index. An explicit selection (`Some(id)`) never falls back to a
/// different item if that target disappeared; only default selection (`None`) picks the first
/// enabled row (or a disabled exact top match).
pub(super) fn resolve_selection(
    items: &[PaletteEntry],
    current: Option<&EntryId>,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    if let Some(id) = current {
        return items.iter().position(|item| &item.id == id);
    }
    if items[0].disabled && items[0].exact_match {
        return Some(0);
    }
    items.iter().position(|item| !item.disabled).or(Some(0))
}
