use crate::{
    Phase, State,
    backend::Backend,
    catalog::Project,
    components::button_tx,
    launcher::{self, search::Search},
    screen::{self, Editor},
    shell::{
        notifications::{self, Category},
        session_actions::{self, ArchiveFilter, SessionSort},
    },
    strings::{locale, t},
    workspace::{self, SessionRowStatus},
};
use rune::{El, ScrollSpec, Tx, col};
use rune_theme_codenomad::{
    Space,
    action_menu::{self, Item, Menu},
    catalogue, field_kit, git_panel, kit,
    layout::{self, Layout, hinted_field},
    shell::{
        self,
        icons::{
            ARCHIVE, ARCHIVE_RESTORE, BACK, COPY, FORWARD, PENCIL, PLUS_SQUARE, ROTATE_CW, STAR,
            STAR_FILLED, TRASH,
        },
        notices::sidebar::{
            self as theme, RowActionTone, SelectAllState, SessionBadgeKind, SessionRowSlots,
        },
    },
};
use std::{collections::HashSet, rc::Rc};

const MAX_TREE_DEPTH: usize = 8;

fn session_menu_state(s: &mut State) -> Option<&mut action_menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.session_menu)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowFocus {
    Checkbox,
    Expand,
    Main,
    Status,
    Favorite,
    Rename,
    Copy,
    Reload,
    Archive,
    Delete,
    Overflow,
}

fn parse_row_focus(focused: &str) -> Option<(&str, RowFocus)> {
    if matches!(
        focused,
        "session-rename-dialog"
            | "session-rename-input"
            | "session-rename-cancel"
            | "session-rename-confirm"
            | "session-rename-close"
            | "session-delete-dialog"
            | "session-delete-cancel"
            | "session-delete-confirm"
            | "session-select-all"
            | "session-bulk-delete"
            | "session-selection-clear"
            | "session-selection-actions"
    ) || focused.starts_with("session-rename-input/")
        || focused.starts_with("session-archive-filter")
        || focused.starts_with("session-sort-filter")
        || focused.starts_with("session-worktree-filter")
        || focused.starts_with("session-filter-")
        || focused.starts_with("session-archived-")
    {
        return None;
    }
    if let Some(id) = focused.strip_prefix("session-select-") {
        return (!id.is_empty()).then_some((id, RowFocus::Checkbox));
    }
    if let Some(id) = focused.strip_prefix("session-expand-") {
        return (!id.is_empty()).then_some((id, RowFocus::Expand));
    }
    if let Some(id) = focused.strip_prefix("session-status-") {
        return (!id.is_empty()).then_some((id, RowFocus::Status));
    }
    if let Some(id) = focused.strip_prefix("session-favorite-pin-") {
        let _ = id;
        return None;
    }
    if let Some(id) = focused.strip_prefix("session-favorite-") {
        return (!id.is_empty()).then_some((id, RowFocus::Favorite));
    }
    if let Some(id) = focused.strip_prefix("session-rename-") {
        return (!id.is_empty()).then_some((id, RowFocus::Rename));
    }
    if let Some(id) = focused.strip_prefix("session-copy-") {
        return (!id.is_empty()).then_some((id, RowFocus::Copy));
    }
    if let Some(id) = focused.strip_prefix("session-reload-") {
        return (!id.is_empty()).then_some((id, RowFocus::Reload));
    }
    if let Some(id) = focused.strip_prefix("session-archive-") {
        return (!id.is_empty()).then_some((id, RowFocus::Archive));
    }
    if let Some(id) = focused.strip_prefix("session-delete-") {
        return (!id.is_empty()).then_some((id, RowFocus::Delete));
    }
    if let Some(rest) = focused.strip_prefix("session-actions-")
        && let Some(id) = rest.strip_suffix(":trigger")
    {
        return (!id.is_empty()).then_some((id, RowFocus::Overflow));
    }
    if let Some(id) = focused.strip_prefix("session-") {
        if id.is_empty()
            || matches!(
                focused,
                "session-new"
                    | "session-search"
                    | "session-search-toggle"
                    | "session-search-bar"
                    | "session-list"
                    | "session-title"
                    | "session-create"
                    | "session-create-form"
                    | "session-header"
                    | "session-header-status"
                    | "session-stack"
            )
            || focused.starts_with("session-row-")
            || focused.starts_with("session-status-")
            || focused.starts_with("session-actions-")
            || focused.starts_with("session-expand-")
            || focused.starts_with("session-favorite-pin-")
        {
            return None;
        }
        return Some((id, RowFocus::Main));
    }
    None
}

pub(super) fn parse_row_focus_id(focused: &str) -> Option<&str> {
    parse_row_focus(focused).map(|(id, _)| id)
}

fn session_menu_key(id: &str) -> String {
    format!("session-actions-{id}")
}

fn copy_session_id(s: &mut State, id: &str, tx: &mut Tx) {
    tx.copy(id.to_owned());
    notifications::emit(s, Category::Copy, None, t("sessionList.copyId.success"));
}

struct RowLabels {
    untitled: &'static str,
    more: &'static str,
    favorite_add: &'static str,
    favorite_remove: &'static str,
    rename: &'static str,
    copy: &'static str,
    reload: &'static str,
    archive: &'static str,
    restore: &'static str,
    delete: &'static str,
    status_needs_permission: &'static str,
    status_needs_input: &'static str,
    status_retrying: &'static str,
    status_working: &'static str,
    status_compacting: &'static str,
    status_idle: &'static str,
    status_interrupted: &'static str,
    status_clear: &'static str,
    status_archived: &'static str,
    select_checkbox: &'static str,
}

#[allow(clippy::too_many_arguments)]
fn build_session_menu(
    scope: &Rc<()>,
    session_id: &str,
    session_title: &str,
    display_label: &str,
    favorite: bool,
    favorite_disabled: bool,
    rename_disabled: bool,
    reload_disabled: bool,
    archived: bool,
    archive_disabled: bool,
    delete_disabled: bool,
    touch: bool,
    row_compact_desktop: bool,
    labels: &RowLabels,
) -> Rc<Menu<State>> {
    let trigger_key = format!("{}:trigger", session_menu_key(session_id));

    let fav_id = session_id.to_owned();
    let mut fav_item = Item::new(
        "favorite",
        if favorite {
            labels.favorite_remove
        } else {
            labels.favorite_add
        },
        screen::action_tx(scope, move |s, tx| {
            session_actions::toggle_favorite(s, fav_id.clone(), tx)
        }),
    );
    fav_item.icon = Some(Rc::new(move || {
        if favorite {
            theme::menu_icon_accent(&STAR_FILLED)
        } else {
            theme::menu_icon(&STAR)
        }
    }));
    fav_item.disabled = favorite_disabled;
    fav_item.select_before_close = true;

    let rename_id = session_id.to_owned();
    let rename_title = session_title.to_owned();
    let rename_return = trigger_key.clone();
    let mut rename_item = Item::new(
        "rename",
        labels.rename,
        screen::action_tx(scope, move |s, tx| {
            session_actions::open_rename(
                s,
                rename_id.clone(),
                rename_title.clone(),
                Some(rename_return.clone()),
                tx,
            )
        }),
    );
    rename_item.icon = Some(Rc::new(|| theme::menu_icon(&PENCIL)));
    rename_item.disabled = rename_disabled;
    rename_item.select_before_close = false;

    let copy_id = session_id.to_owned();
    let mut copy_item = Item::new(
        "copy-id",
        labels.copy,
        screen::action_tx(scope, move |s, tx| copy_session_id(s, &copy_id, tx)),
    );
    copy_item.icon = Some(Rc::new(|| theme::menu_icon(&COPY)));
    copy_item.select_before_close = true;

    let reload_id = session_id.to_owned();
    let mut reload_item = Item::new(
        "reload",
        labels.reload,
        screen::action_tx(scope, move |s, tx| {
            launcher::reload_session(s, reload_id.clone(), tx)
        }),
    );
    reload_item.icon = Some(Rc::new(|| theme::menu_icon(&ROTATE_CW)));
    reload_item.disabled = reload_disabled;
    reload_item.select_before_close = true;

    let arch_id = session_id.to_owned();
    let mut archive_item = Item::new(
        "archive",
        if archived {
            labels.restore
        } else {
            labels.archive
        },
        screen::action_tx(scope, move |s, tx| {
            session_actions::toggle_archive(s, arch_id.clone(), tx)
        }),
    );
    archive_item.icon = Some(Rc::new(move || {
        theme::menu_icon(if archived { &ARCHIVE_RESTORE } else { &ARCHIVE })
    }));
    archive_item.disabled = archive_disabled;
    archive_item.select_before_close = true;

    let del_id = session_id.to_owned();
    let del_label = display_label.to_owned();
    let del_return = trigger_key;
    let mut delete_item = Item::new(
        "delete",
        labels.delete,
        screen::action_tx(scope, move |s, tx| {
            session_actions::request_delete(
                s,
                del_id.clone(),
                del_label.clone(),
                Some(del_return.clone()),
                tx,
            )
        }),
    );
    delete_item.icon = Some(Rc::new(|| theme::menu_icon(&TRASH)));
    delete_item.disabled = delete_disabled;
    delete_item.select_before_close = false;

    let mut menu = Menu::new(
        &session_menu_key(session_id),
        labels.more,
        vec![
            Rc::new(fav_item),
            Rc::new(rename_item),
            Rc::new(copy_item),
            Rc::new(reload_item),
            Rc::new(archive_item),
            Rc::new(delete_item),
        ],
    );
    let open_id = session_id.to_owned();
    let change_scope = scope.clone();
    menu.on_open_change = Some(Rc::new(move |s, open, _| {
        if !s.current_scope(&change_scope) {
            return;
        }
        if let Some(l) = s.screen.launcher_mut() {
            if open {
                l.open_session_menu = Some((open_id.clone(), touch, row_compact_desktop));
            } else if l
                .open_session_menu
                .as_ref()
                .is_some_and(|(id, _, _)| id == &open_id)
            {
                l.open_session_menu = None;
            }
        }
    }));
    Rc::new(menu)
}

fn format_retrying_badge(
    render_locale: &str,
    labels: &RowLabels,
    seconds: u64,
    attempt: u32,
    message: &str,
) -> (std::borrow::Cow<'static, str>, Option<String>) {
    let label = if seconds > 0 {
        std::borrow::Cow::Owned(catalogue::format(
            render_locale,
            "sessionList.status.retryingIn",
            &[("seconds", &seconds.to_string())],
        ))
    } else {
        std::borrow::Cow::Borrowed(labels.status_retrying)
    };
    let tooltip = (!message.is_empty() || attempt > 0).then(|| {
        catalogue::format(
            render_locale,
            "sessionList.status.retryTooltip",
            &[("message", message), ("attempt", &attempt.to_string())],
        )
    });
    (label, tooltip)
}

fn row_badge_info(
    s: &State,
    id: &str,
    selected: bool,
    render_locale: &str,
    labels: &RowLabels,
) -> Option<(
    SessionBadgeKind,
    std::borrow::Cow<'static, str>,
    Option<String>,
    bool,
)> {
    let active_chat = selected && !s.screen.is_launcher();
    let row_status = workspace::session_badge_state(s, id);
    if matches!(row_status, Some(SessionRowStatus::NeedsPermission))
        || (active_chat && s.agent.as_ref().is_some_and(|a| a.has_own_permissions()))
    {
        return Some((
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(labels.status_needs_permission),
            None,
            false,
        ));
    }
    if matches!(row_status, Some(SessionRowStatus::NeedsInput))
        || (active_chat && s.agent.as_ref().is_some_and(|a| a.has_own_forms()))
    {
        return Some((
            SessionBadgeKind::Permission,
            std::borrow::Cow::Borrowed(labels.status_needs_input),
            None,
            false,
        ));
    }
    if let Some(SessionRowStatus::Retrying {
        seconds,
        attempt,
        ref message,
    }) = row_status
    {
        let (label, tooltip) =
            format_retrying_badge(render_locale, labels, seconds, attempt, message);
        return Some((SessionBadgeKind::Retrying, label, tooltip, false));
    }
    if active_chat && s.phase.reconnecting() {
        return Some((
            SessionBadgeKind::Retrying,
            std::borrow::Cow::Borrowed(labels.status_retrying),
            None,
            false,
        ));
    }
    if matches!(row_status, Some(SessionRowStatus::Compacting)) {
        return Some((
            SessionBadgeKind::Compacting,
            std::borrow::Cow::Borrowed(labels.status_compacting),
            None,
            false,
        ));
    }
    if active_chat
        && (s.phase == Phase::Streaming || s.agent.as_ref().is_some_and(|a| a.online && a.running))
    {
        return Some((
            SessionBadgeKind::Working,
            std::borrow::Cow::Borrowed(labels.status_working),
            None,
            false,
        ));
    }
    match row_status {
        Some(SessionRowStatus::Working) => Some((
            SessionBadgeKind::Working,
            std::borrow::Cow::Borrowed(labels.status_working),
            None,
            false,
        )),
        Some(SessionRowStatus::Interrupted) => Some((
            SessionBadgeKind::Interrupted,
            std::borrow::Cow::Borrowed(labels.status_interrupted),
            None,
            true,
        )),
        Some(SessionRowStatus::Idle) => Some((
            SessionBadgeKind::Idle,
            std::borrow::Cow::Borrowed(labels.status_idle),
            None,
            true,
        )),
        Some(
            SessionRowStatus::NeedsPermission
            | SessionRowStatus::NeedsInput
            | SessionRowStatus::Retrying { .. }
            | SessionRowStatus::Compacting,
        )
        | None => None,
    }
}

#[derive(Default)]
struct DescendantActivity {
    permission: usize,
    working: usize,
    compacting: usize,
    idle: usize,
}

impl DescendantActivity {
    fn highest_kind(&self) -> Option<SessionBadgeKind> {
        if self.permission > 0 {
            Some(SessionBadgeKind::Permission)
        } else if self.working > 0 {
            Some(SessionBadgeKind::Working)
        } else if self.compacting > 0 {
            Some(SessionBadgeKind::Compacting)
        } else if self.idle > 0 {
            Some(SessionBadgeKind::Idle)
        } else {
            None
        }
    }

    fn summary(&self, render_locale: &str) -> Option<String> {
        let mut parts = Vec::new();
        let mut push_part = |count: usize, one: &str, other: &str| {
            if count > 0 {
                let key = if count == 1 { one } else { other };
                parts.push(catalogue::format(
                    render_locale,
                    key,
                    &[("count", &count.to_string())],
                ));
            }
        };
        push_part(
            self.permission,
            "sessionList.childActivity.permission.one",
            "sessionList.childActivity.permission.other",
        );
        push_part(
            self.working,
            "sessionList.childActivity.working.one",
            "sessionList.childActivity.working.other",
        );
        push_part(
            self.compacting,
            "sessionList.childActivity.compacting.one",
            "sessionList.childActivity.compacting.other",
        );
        push_part(
            self.idle,
            "sessionList.childActivity.idle.one",
            "sessionList.childActivity.idle.other",
        );
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

fn descendant_activity(
    s: &State,
    parent_archived: bool,
    descendants: &[(String, bool)],
) -> DescendantActivity {
    let active = workspace::active_session(s);
    let mut activity = DescendantActivity::default();
    for (id, descendant_archived) in descendants {
        let archived = parent_archived || *descendant_archived;
        let active_working = active == Some(id.as_str())
            && (s.phase == Phase::Streaming
                || s.phase.reconnecting()
                || s.agent.as_ref().is_some_and(|a| a.online && a.running));
        match workspace::session_badge_state(s, id) {
            Some(SessionRowStatus::NeedsPermission | SessionRowStatus::NeedsInput) => {
                activity.permission += 1;
            }
            Some(SessionRowStatus::Working | SessionRowStatus::Retrying { .. }) => {
                activity.working += 1;
            }
            Some(SessionRowStatus::Compacting) => activity.compacting += 1,
            _ if active_working => activity.working += 1,
            Some(SessionRowStatus::Idle) if !archived => activity.idle += 1,
            Some(SessionRowStatus::Idle | SessionRowStatus::Interrupted) | None => {}
        }
    }
    activity
}

struct VisibleRow {
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    has_children: bool,
    expanded: bool,
    parent_archived: bool,
    descendants: Vec<(String, bool)>,
}

struct ProjectedNode {
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    archived: bool,
    branch_live: bool,
    children: Vec<ProjectedNode>,
    descendants: Vec<(String, bool)>,
}

fn node_is_live(s: &State, id: &str, selected_id: Option<&str>) -> bool {
    if selected_id == Some(id) {
        return true;
    }
    matches!(
        workspace::session_badge_state(s, id),
        Some(
            SessionRowStatus::NeedsPermission
                | SessionRowStatus::NeedsInput
                | SessionRowStatus::Retrying { .. }
                | SessionRowStatus::Working
                | SessionRowStatus::Compacting
        )
    )
}

/// Single-pass bottom-up tree projection matching Solid `projectUnarchivedSessionThreads`:
/// excludes archived root and child branches unless carrying the active session or live running
/// work (SH18/SH47), propagates archived state from roots into descendants (SH45), and avoids
/// repeated mutex-locking subtree walks when many subsessions are unfolded (SH46).
#[allow(clippy::too_many_arguments)]
fn project_node(
    s: &State,
    backend: Option<&Backend>,
    project: Option<&Project>,
    id: String,
    title: String,
    depth: usize,
    is_subsession: bool,
    inherited_archived: bool,
    selected_id: Option<&str>,
    active_path: &mut HashSet<String>,
) -> Option<ProjectedNode> {
    if !active_path.insert(id.clone()) {
        return None;
    }
    let archived = inherited_archived
        || backend
            .zip(project)
            .is_some_and(|(backend, project)| backend.is_session_archived(project, &id));
    let mut branch_live = node_is_live(s, &id, selected_id);
    let mut children = Vec::new();
    let mut descendants = Vec::new();
    if depth < MAX_TREE_DEPTH
        && let (Some(backend), Some(project)) = (backend, project)
    {
        for child in backend.session_children(project, &id) {
            if let Some(projected) = project_node(
                s,
                Some(backend),
                Some(project),
                child.id,
                child.title,
                depth + 1,
                true,
                archived,
                selected_id,
                active_path,
            ) {
                branch_live |= projected.branch_live;
                descendants.push((projected.id.clone(), projected.archived));
                descendants.extend(projected.descendants.iter().cloned());
                children.push(projected);
            }
        }
    }
    active_path.remove(&id);
    if archived && !branch_live {
        return None;
    }
    Some(ProjectedNode {
        id,
        title,
        depth,
        is_subsession,
        archived,
        branch_live,
        children,
        descendants,
    })
}

fn flatten_projected_node(
    s: &State,
    node: ProjectedNode,
    emitted: &mut HashSet<String>,
    out: &mut Vec<VisibleRow>,
) {
    if !emitted.insert(node.id.clone()) {
        return;
    }
    let has_children = node
        .children
        .iter()
        .any(|child| !emitted.contains(&child.id));
    let expanded = has_children && session_actions::is_expanded(s, &node.id);
    out.push(VisibleRow {
        id: node.id,
        title: node.title,
        depth: node.depth,
        is_subsession: node.is_subsession,
        has_children,
        expanded,
        parent_archived: node.archived,
        descendants: node.descendants,
    });
    if expanded {
        for child in node.children {
            flatten_projected_node(s, child, emitted, out);
        }
    }
}

struct WorktreeOption {
    value: String,
    host_directory: String,
    service_directory: Option<String>,
    label: String,
}

fn worktree_filter_options(s: &State) -> Vec<WorktreeOption> {
    let Some(inventory) = crate::git::worktrees_inventory(s) else {
        return Vec::new();
    };
    let root_label = t("sessionList.worktree.workspace");
    let mut used_labels = HashSet::from([t("sessionList.worktreeFilter.all").to_owned()]);
    let mut out = Vec::with_capacity(inventory.trees.len());
    for tree in inventory.trees.iter().filter(|tree| !tree.missing) {
        let value = tree
            .service_directory
            .clone()
            .unwrap_or_else(|| tree.directory.clone());
        let base_label = if tree.slug == "root" {
            root_label.to_owned()
        } else {
            tree.label.clone().unwrap_or_else(|| tree.slug.clone())
        };
        let label = if used_labels.insert(base_label.clone()) {
            base_label
        } else {
            let disambiguated = format!("{base_label} ({})", tree.slug);
            used_labels.insert(disambiguated.clone());
            disambiguated
        };
        out.push(WorktreeOption {
            value,
            host_directory: tree.directory.clone(),
            service_directory: tree.service_directory.clone(),
            label,
        });
    }
    out
}

fn worktree_matches_dir(opt: &WorktreeOption, dir: &str) -> bool {
    !dir.is_empty()
        && (codenomad_client::same_server_path(dir, &opt.host_directory)
            || opt
                .service_directory
                .as_deref()
                .is_some_and(|svc| codenomad_client::same_server_path(dir, svc)))
}

fn worktree_label_for_dir(
    options: &[WorktreeOption],
    project_path: Option<&str>,
    dir: &str,
) -> String {
    if let Some(opt) = options.iter().find(|opt| worktree_matches_dir(opt, dir)) {
        return opt.label.clone();
    }
    if let Some(root) = project_path
        && !dir.is_empty()
        && codenomad_client::same_server_path(dir, root)
    {
        return t("sessionList.worktree.workspace").to_owned();
    }
    dir.to_owned()
}

struct FilterCandidate {
    id: String,
    title: String,
    worktree_label: String,
    is_subsession: bool,
    archived: bool,
    updated: u64,
    priority_rank: u8,
    index: usize,
}

#[allow(clippy::too_many_arguments)]
fn collect_filter_candidates(
    s: &State,
    backend: Option<&Backend>,
    project: Option<&Project>,
    worktree_options: &[WorktreeOption],
    active_worktree: Option<&WorktreeOption>,
    archive_filter: ArchiveFilter,
    favorites_only: bool,
    filter: &str,
    remote_search: bool,
    local_id_only: bool,
    remote_ids: &HashSet<&str>,
    untitled: &str,
    selected_id: Option<&str>,
    id: String,
    title: String,
    is_subsession: bool,
    child_updated: u64,
    depth: usize,
    visited: &mut HashSet<String>,
    out: &mut Vec<FilterCandidate>,
) {
    if id.starts_with("ses_cn_schedule_") || !visited.insert(id.clone()) {
        return;
    }
    let archived = backend
        .zip(project)
        .is_some_and(|(b, p)| b.is_session_archived(p, &id));
    let directory = backend
        .zip(project)
        .and_then(|(b, p)| b.cached_session_directory(p, &id))
        .unwrap_or_default();
    let updated = child_updated.max(
        backend
            .zip(project)
            .map_or(0, |(b, p)| b.cached_session_updated(p, &id)),
    );
    let archive_ok = archive_filter
        .constraint()
        .is_none_or(|want| want == archived);
    let worktree_ok = active_worktree.is_none_or(|wt| worktree_matches_dir(wt, &directory));
    let favorite = session_actions::is_favorite(s, &id);
    let favorite_ok = !favorites_only || favorite;
    let query_ok = filter.is_empty() || {
        let display = if title.trim().is_empty() {
            untitled
        } else {
            title.trim()
        };
        (!local_id_only && display.to_lowercase().contains(filter))
            || id.to_lowercase().contains(filter)
    };
    if archive_ok
        && worktree_ok
        && favorite_ok
        && query_ok
        && (remote_search || !remote_ids.contains(id.as_str()))
    {
        let needs_input = matches!(
            workspace::session_badge_state(s, &id),
            Some(SessionRowStatus::NeedsPermission | SessionRowStatus::NeedsInput)
        ) || (selected_id == Some(id.as_str())
            && s.agent
                .as_ref()
                .is_some_and(|a| a.has_own_permissions() || a.has_own_forms()));
        let priority_rank = if needs_input {
            2
        } else if favorite {
            1
        } else {
            0
        };
        let worktree_label = worktree_label_for_dir(
            worktree_options,
            project.map(|p| p.path.as_str()),
            &directory,
        );
        let index = out.len();
        out.push(FilterCandidate {
            id: id.clone(),
            title,
            worktree_label,
            is_subsession,
            archived,
            updated,
            priority_rank,
            index,
        });
    }
    if remote_search || depth >= MAX_TREE_DEPTH {
        return;
    }
    if let (Some(b), Some(p)) = (backend, project) {
        for child in b.session_children(p, &id) {
            collect_filter_candidates(
                s,
                Some(b),
                Some(p),
                worktree_options,
                active_worktree,
                archive_filter,
                favorites_only,
                filter,
                remote_search,
                local_id_only,
                remote_ids,
                untitled,
                selected_id,
                child.id,
                child.title,
                true,
                child.updated,
                depth + 1,
                visited,
                out,
            );
        }
    }
}

fn visible_rows(s: &State, l: &launcher::Launcher) -> (Vec<VisibleRow>, usize) {
    let worktree_options = if l.show_search {
        worktree_filter_options(s)
    } else {
        Vec::new()
    };
    visible_rows_with_options(s, l, &worktree_options)
}

fn visible_rows_with_options(
    s: &State,
    l: &launcher::Launcher,
    worktree_options: &[WorktreeOption],
) -> (Vec<VisibleRow>, usize) {
    let backend = l.connection.as_ref();
    let project = l.project.as_ref();
    let selected_id = selected_session(s);
    let catalogue = || l.sessions.iter().chain(&l.linked.rows);
    if !l.show_search {
        let mut seen_roots = HashSet::new();
        let mut favorites = Vec::new();
        let mut others = Vec::new();
        for row in catalogue() {
            if !seen_roots.insert(row.id.as_str()) {
                continue;
            }
            if session_actions::is_favorite(s, &row.id) {
                favorites.push(row);
            } else {
                others.push(row);
            }
        }
        let mut emitted = HashSet::new();
        let mut active_path = HashSet::new();
        let mut rows = Vec::with_capacity(favorites.len() + others.len());
        for row in favorites.into_iter().chain(others) {
            if let Some(projected) = project_node(
                s,
                backend,
                project,
                row.id.clone(),
                row.title.clone(),
                0,
                false,
                false,
                selected_id,
                &mut active_path,
            ) {
                flatten_projected_node(s, projected, &mut emitted, &mut rows);
            }
        }
        return (rows, 0);
    }

    let filter = l.search.text.trim().to_lowercase();
    let searching = !filter.is_empty();
    let untitled = t("sessionList.session.untitled");
    let raw_wt_filter = session_actions::worktree_filter(s);
    let active_worktree = (!raw_wt_filter.is_empty()).then(|| {
        worktree_options.iter().find(|opt| {
            codenomad_client::same_server_path(&opt.value, raw_wt_filter)
                || worktree_matches_dir(opt, raw_wt_filter)
        })
    });
    let active_worktree = active_worktree.flatten();
    let archive_filter = session_actions::archive_filter(s);
    let sort_by = session_actions::sort_by(s);
    let include_main = session_actions::include_main_sessions(s);
    let include_sub = session_actions::include_subsessions(s);
    let favorites_only = session_actions::favorites_only(s);

    let remote_rows = Search::current_rows(s, l);
    let remote_complete = Search::exhaustive(s, l);
    let remote_ids: HashSet<_> = remote_rows
        .into_iter()
        .flatten()
        .map(|row| row.id.as_str())
        .collect();
    let mut remote_visited = HashSet::new();
    let mut local_visited = HashSet::new();
    let mut matches = Vec::new();
    let remote = remote_rows.into_iter().flatten().map(|row| (row, true));
    for (row, remote) in remote.chain(catalogue().map(|row| (row, false))) {
        collect_filter_candidates(
            s,
            backend,
            project,
            worktree_options,
            active_worktree,
            archive_filter,
            favorites_only,
            &filter,
            remote,
            !remote && remote_complete,
            &remote_ids,
            untitled,
            selected_id,
            row.id.clone(),
            row.title.clone(),
            remote && l.search_results.is_child(&row.id),
            0,
            0,
            if remote {
                &mut remote_visited
            } else {
                &mut local_visited
            },
            &mut matches,
        );
    }
    let mut emitted = HashSet::new();
    matches.retain(|candidate| emitted.insert(candidate.id.clone()));

    match sort_by {
        SessionSort::Activity => {
            matches.sort_by(|a, b| {
                if a.updated == 0 && b.updated == 0 {
                    a.index.cmp(&b.index)
                } else {
                    b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id))
                }
            });
            matches.sort_by(|a, b| b.priority_rank.cmp(&a.priority_rank));
        }
        SessionSort::Name => {
            matches.sort_by(|a, b| {
                session_actions::compare_locale(s, &a.title, &b.title)
                    .then_with(|| session_actions::compare_locale(s, &a.id, &b.id))
            });
        }
        SessionSort::Worktree => {
            matches.sort_by(|a, b| {
                session_actions::compare_locale(s, &a.worktree_label, &b.worktree_label)
                    .then_with(|| session_actions::compare_locale(s, &a.title, &b.title))
                    .then_with(|| session_actions::compare_locale(s, &a.id, &b.id))
            });
        }
    }

    let total_matches = matches.len();
    matches.retain(|c| {
        if c.is_subsession {
            include_sub
        } else {
            include_main
        }
    });
    let hidden_match_count = if searching {
        total_matches.saturating_sub(matches.len())
    } else {
        0
    };
    let rows = matches
        .into_iter()
        .map(|c| VisibleRow {
            id: c.id,
            title: c.title,
            depth: 0,
            is_subsession: c.is_subsession,
            has_children: false,
            expanded: false,
            parent_archived: c.archived,
            descendants: Vec::new(),
        })
        .collect();
    (rows, hidden_match_count)
}

fn selected_session(s: &State) -> Option<&str> {
    crate::launcher::pending_selection(s)
        .map(|(id, _)| id)
        .or_else(|| workspace::active_session(s))
}

pub(super) fn visible_session_ids(s: &State) -> Vec<String> {
    let Some(l) = s.screen.launcher() else {
        return Vec::new();
    };
    visible_rows(s, l).0.into_iter().map(|row| row.id).collect()
}

pub(super) fn visible_session_titles(s: &State) -> std::collections::HashMap<String, String> {
    let Some(l) = s.screen.launcher() else {
        return Default::default();
    };
    visible_rows(s, l)
        .0
        .into_iter()
        .map(|row| (row.id, row.title))
        .collect()
}

pub fn view(
    s: &State,
    width: f32,
    touch: bool,
    rtl: bool,
    floating: bool,
    filter_overlays: &mut Vec<El>,
) -> El {
    let Some(l) = s.screen.launcher() else {
        return col();
    };
    let scope = &s.input_scope;
    let editor_keys = {
        let scope = scope.clone();
        move |s: &mut State, key: &rune::KeyEvent, tx: &mut rune::Tx| {
            s.current_scope(&scope)
                && matches!(key.key, rune::Key::Escape | rune::Key::Function(6))
                && super::panel_keys(s, key, tx)
        }
    };
    let navigation_blocked = !launcher::can_change_session(s);
    let disabled = l.pending || navigation_blocked;
    let title = t("sessionList.header.title");
    let visit = |back| {
        let (key, help) = if back {
            ("sessionList.history.back", "sessionList.history.backTitle")
        } else {
            (
                "sessionList.history.forward",
                "sessionList.history.forwardTitle",
            )
        };
        let available = !navigation_blocked && launcher::can_visit(s, back);
        let visit_scope = scope.clone();
        shell::control(if back != rtl { &BACK } else { &FORWARD }, t(key), touch)
            .help(t(help))
            .disabled(!available)
            .on_press(screen::action(scope, move |s| launcher::visit(s, back)))
            .build(&kit(layout::dark()))
            .key(key)
            .on_key(move |s: &mut State, event, tx| {
                if available && event.key == rune::Key::Enter && event.mods == rune::Mods::default()
                {
                    if !tx.key_repeat() && s.current_scope(&visit_scope) {
                        launcher::visit(s, back);
                    }
                    true
                } else {
                    false
                }
            })
    };
    let header = shell::header(
        true,
        floating,
        touch,
        [
            visit(true),
            visit(false),
            shell::spacer(),
            theme::title(title),
            shell::spacer(),
            shell::control(
                &PLUS_SQUARE,
                t("sessionList.actions.newSession.ariaLabel"),
                touch,
            )
            .help(crate::settings::with_shortcut_label_excluding(
                s,
                t("sessionList.actions.newSession.title"),
                "session-new",
                if crate::timeline::search::available(s) {
                    &["session-search"]
                } else {
                    &[]
                },
            ))
            .disabled(disabled || l.creation_uncertain || crate::git::placement_unconfirmed(s))
            .on_press_tx(screen::action_tx(scope, |s, _| {
                launcher::create_blank(s);
            }))
            .build(&kit(layout::dark()))
            .key("session-new"),
            theme::search_toggle(
                t("sessionList.filter.ariaLabel"),
                t("sessionList.filter.open"),
                l.show_search,
                touch,
                screen::action(scope, |s| {
                    if let Some(l) = s.screen.launcher_mut() {
                        l.show_search = !l.show_search;
                    }
                    if s.screen.launcher().is_none_or(|l| !l.show_search) {
                        session_actions::close_filter_bar(s);
                    }
                }),
            )
            .key("session-search-toggle"),
        ],
    );
    let searching = l.show_search && !l.search.text.trim().is_empty();
    let active_archive_filter = if l.show_search {
        session_actions::archive_filter(s)
    } else {
        ArchiveFilter::Active
    };
    let active_sort = if l.show_search {
        session_actions::sort_by(s)
    } else {
        SessionSort::Activity
    };
    let active_include_main = !l.show_search || session_actions::include_main_sessions(s);
    let active_include_sub = l.show_search && session_actions::include_subsessions(s);
    let active_favorites_only = l.show_search && session_actions::favorites_only(s);
    let worktree_options = if l.show_search {
        worktree_filter_options(s)
    } else {
        Vec::new()
    };
    let active_worktree_filter = if l.show_search {
        let raw = session_actions::worktree_filter(s);
        (!raw.is_empty())
            .then(|| {
                worktree_options.iter().find(|opt| {
                    codenomad_client::same_server_path(&opt.value, raw)
                        || worktree_matches_dir(opt, raw)
                })
            })
            .flatten()
    } else {
        None
    };
    let (rows, hidden_match_count) = visible_rows_with_options(s, l, &worktree_options);
    let rows = Rc::new(rows);
    let count = rows.len();
    let render_locale = locale();
    let search = l.show_search.then(|| {
        let name = t("sessionList.filter.ariaLabel");
        let mut all_selectable_ids = Vec::new();
        let mut seen_selectable = HashSet::new();
        for entry in rows.iter() {
            if seen_selectable.insert(entry.id.clone()) {
                all_selectable_ids.push(entry.id.clone());
            }
            for (desc, _) in &entry.descendants {
                if seen_selectable.insert(desc.clone()) {
                    all_selectable_ids.push(desc.clone());
                }
            }
        }
        let selected_visible_ids: Vec<String> = all_selectable_ids
            .iter()
            .filter(|id| session_actions::is_selected(s, id))
            .cloned()
            .collect();
        let select_all_state = if selected_visible_ids.is_empty() {
            SelectAllState::None
        } else if selected_visible_ids.len() == all_selectable_ids.len() {
            SelectAllState::All
        } else {
            SelectAllState::Partial
        };
        let search_input = theme::search_input(
            hinted_field(&l.search, t("sessionList.filter.placeholder"))
                .label(name)
                .input_mode(rune::InputMode::Search)
                .autofill(rune::Autofill::Off)
                .on_edit(screen::edit(scope, Editor::Search))
                .on_key(editor_keys.clone()),
            "session-search",
        );
        let toggle_all_ids = all_selectable_ids.clone();
        let select_all_btn = theme::select_all_button(
            "session-select-all",
            select_all_state,
            all_selectable_ids.is_empty(),
            t("sessionList.selection.selectAllAriaLabel"),
            t("sessionList.selection.selectAllLabel"),
            screen::action_tx(scope, move |s, tx| {
                session_actions::toggle_select_all(s, toggle_all_ids.clone(), tx)
            }),
        );
        let (pair_w, pair_menu_w) = theme::filter_select_pair_widths(width);
        let sort_activity_label = t("sessionList.sort.activity").to_owned();
        let sort_name_label = t("sessionList.sort.name").to_owned();
        let sort_worktree_label = t("sessionList.sort.worktree").to_owned();
        let current_sort_label = match active_sort {
            SessionSort::Activity => sort_activity_label.as_str(),
            SessionSort::Name => sort_name_label.as_str(),
            SessionSort::Worktree => sort_worktree_label.as_str(),
        };
        let sort_labels = vec![
            sort_activity_label.clone(),
            sort_name_label.clone(),
            sort_worktree_label.clone(),
        ];
        let choose_sort_name = sort_name_label.clone();
        let choose_sort_worktree = sort_worktree_label.clone();
        let sort_scope = scope.clone();
        let sort_select = theme::filter_select(
            "session-sort-filter",
            &sort_labels,
            Some(current_sort_label),
            t("sessionList.sort.ariaLabel"),
            pair_w,
            pair_menu_w,
            session_actions::sort_open(s),
            screen::action(scope, session_actions::toggle_sort_open),
            screen::action(scope, session_actions::close_sort),
            move |s: &mut State, picked: &str, tx: &mut Tx| {
                if !s.current_scope(&sort_scope) {
                    return;
                }
                let next = if picked == choose_sort_name {
                    SessionSort::Name
                } else if picked == choose_sort_worktree {
                    SessionSort::Worktree
                } else {
                    SessionSort::Activity
                };
                session_actions::set_sort_by(s, next, tx);
            },
            filter_overlays,
        );
        let all_worktrees_label = t("sessionList.worktreeFilter.all").to_owned();
        let mut worktree_labels = Vec::with_capacity(1 + worktree_options.len());
        worktree_labels.push(all_worktrees_label.clone());
        let mut worktree_choices = Vec::with_capacity(worktree_options.len());
        for opt in &worktree_options {
            worktree_labels.push(opt.label.clone());
            worktree_choices.push((opt.label.clone(), opt.value.clone()));
        }
        let current_worktree_label = active_worktree_filter
            .map(|opt| opt.label.as_str())
            .unwrap_or(all_worktrees_label.as_str());
        let wt_scope = scope.clone();
        let worktree_select = theme::filter_select(
            "session-worktree-filter",
            &worktree_labels,
            Some(current_worktree_label),
            t("sessionList.worktreeFilter.ariaLabel"),
            pair_w,
            pair_menu_w,
            session_actions::worktree_filter_open(s),
            screen::action(scope, session_actions::toggle_worktree_filter_open),
            screen::action(scope, session_actions::close_worktree_filter),
            move |s: &mut State, picked: &str, tx: &mut Tx| {
                if !s.current_scope(&wt_scope) {
                    return;
                }
                let next = worktree_choices
                    .iter()
                    .find(|(label, _)| label == picked)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_default();
                session_actions::set_worktree_filter(s, next, tx);
            },
            filter_overlays,
        );
        let active_label = t("sessionList.archiveFilter.active").to_owned();
        let archived_label = t("sessionList.archiveFilter.archived").to_owned();
        let all_label = t("sessionList.archiveFilter.all").to_owned();
        let current_archive_label = match active_archive_filter {
            ArchiveFilter::Active => active_label.as_str(),
            ArchiveFilter::Archived => archived_label.as_str(),
            ArchiveFilter::All => all_label.as_str(),
        };
        let archive_labels = vec![
            active_label.clone(),
            archived_label.clone(),
            all_label.clone(),
        ];
        let choose_active = active_label.clone();
        let choose_archived = archived_label.clone();
        let choose_scope = scope.clone();
        let archive_select = theme::archive_filter_select(
            &archive_labels,
            Some(current_archive_label),
            t("sessionList.archiveFilter.ariaLabel"),
            width,
            session_actions::archive_filter_open(s),
            screen::action(scope, session_actions::toggle_archive_filter_open),
            screen::action(scope, session_actions::close_archive_filter),
            move |s: &mut State, picked: &str, tx: &mut Tx| {
                if !s.current_scope(&choose_scope) {
                    return;
                }
                let next = if picked == choose_archived {
                    ArchiveFilter::Archived
                } else if picked == choose_active {
                    ArchiveFilter::Active
                } else {
                    ArchiveFilter::All
                };
                session_actions::set_archive_filter(s, next, tx);
            },
            filter_overlays,
        );
        let main_checkbox = theme::filter_checkbox(
            "session-filter-main",
            t("sessionList.filter.includeMainSessions"),
            active_include_main,
            screen::action_tx(scope, session_actions::toggle_include_main_sessions),
        );
        let subsessions_checkbox = theme::filter_checkbox(
            "session-filter-subsessions",
            t("sessionList.filter.includeSubsessions"),
            active_include_sub,
            screen::action_tx(scope, session_actions::toggle_include_subsessions),
        );
        let favorites_toggle = theme::filter_favorites_toggle(
            "session-filter-favorites-only",
            t("sessionList.favorite.only"),
            active_favorites_only,
            screen::action_tx(scope, session_actions::toggle_favorites_only),
        );
        let reset_btn = theme::filter_reset_button(
            t("sessionList.filter.reset"),
            screen::action_tx(scope, |s, tx| {
                if let Some(l) = s.screen.launcher_mut() {
                    l.search = rune::edit::TextEdit::new("");
                }
                session_actions::reset_filter_bar(s);
                tx.instant();
            }),
        );
        let show_hidden_btn = (hidden_match_count > 0).then(|| {
            let count_text = hidden_match_count.to_string();
            let label = catalogue::format(
                render_locale,
                if hidden_match_count == 1 {
                    "sessionList.filter.showHidden.one"
                } else {
                    "sessionList.filter.showHidden.other"
                },
                &[("count", &count_text)],
            );
            theme::filter_show_hidden_button(
                &label,
                screen::action_tx(scope, |s, tx| {
                    tx.focus("session-search", false);
                    session_actions::show_hidden_matches(s, tx);
                }),
            )
        });
        let bulk_bar = (!selected_visible_ids.is_empty()).then(|| {
            let selected_count = selected_visible_ids.len();
            let count_text = selected_count.to_string();
            let delete_label = catalogue::format(
                render_locale,
                "sessionList.bulkDelete.button",
                &[("count", &count_text)],
            );
            let delete_aria = catalogue::format(
                render_locale,
                if selected_count == 1 {
                    "sessionList.bulkDelete.ariaLabel.one"
                } else {
                    "sessionList.bulkDelete.ariaLabel.other"
                },
                &[("count", &count_text)],
            );
            let delete_disabled = !Search::confirmed(s, l)
                || selected_visible_ids
                    .iter()
                    .all(|id| session_actions::delete_disabled(s, id));
            let bulk_ids = selected_visible_ids;
            theme::bulk_selection_bar(
                &delete_label,
                &delete_aria,
                t("sessionList.selection.clearLabel"),
                t("sessionList.selection.clearAriaLabel"),
                delete_disabled,
                screen::action_tx(scope, move |s, tx| {
                    session_actions::request_bulk_delete(
                        s,
                        bulk_ids.clone(),
                        Some("session-select-all".into()),
                        tx,
                    )
                }),
                screen::action_tx(scope, session_actions::clear_selection),
            )
        });
        git_panel::context()
            .key("session-search-bar")
            .role("group")
            .label(name)
            .child(theme::search_input_row(search_input, select_all_btn))
            .child(theme::filter_select_row(sort_select, worktree_select))
            .child(archive_select)
            .child(theme::filter_scope_row(main_checkbox, subsessions_checkbox))
            .child(theme::filter_footer_row(favorites_toggle, reset_btn))
            .children(show_hidden_btn)
            .children(bulk_bar)
    });
    let any_has_children = rows.iter().any(|r| r.has_children);
    let for_key = rows.clone();
    let compact_actions = touch || floating;
    let menu_viewport = s.shell.width().max(s.window_size[0]);
    // Resolve localized labels before entering `transcript_rows`: its deferred row builder runs
    // during layout after `strings::with_locale` restores the thread-local locale.
    let labels = Rc::new(RowLabels {
        untitled: t("sessionList.session.untitled"),
        more: t("messageItem.actions.more"),
        favorite_add: t("sessionList.favorite.add"),
        favorite_remove: t("sessionList.favorite.remove"),
        rename: t("sessionList.actions.rename.title"),
        copy: t("sessionList.actions.copyId.title"),
        reload: t("sessionList.actions.reload.title"),
        archive: t("sessionList.actions.archive.title"),
        restore: t("sessionList.actions.restore.title"),
        delete: t("sessionList.actions.delete.title"),
        status_needs_permission: t("sessionList.status.needsPermission"),
        status_needs_input: t("sessionList.status.needsInput"),
        status_retrying: t("sessionList.status.retrying"),
        status_working: t("sessionList.status.working"),
        status_compacting: t("sessionList.status.compacting"),
        status_idle: t("sessionList.status.idle"),
        status_interrupted: t("sessionList.status.interrupted"),
        status_clear: t("sessionList.status.clear"),
        status_archived: t("sessionList.status.archived"),
        select_checkbox: t("sessionList.selection.checkboxAriaLabel"),
    });
    let nav_rows = rows.clone();
    let nav_labels = labels.clone();
    let row_labels = labels.clone();
    let row_data = rows.clone();
    let items = layout::session_rows(
        count,
        move |_s: &State, i| {
            for_key.get(i).map_or_else(
                || std::borrow::Cow::Owned(format!("row-{i}")),
                |row| std::borrow::Cow::Owned(format!("session-row-{}", row.id)),
            )
        },
        move |s: &State, i| {
            let Some(l) = s.screen.launcher() else {
                return rune::el();
            };
            let Some(entry) = row_data.get(i) else {
                return rune::el();
            };
            let title = if entry.title.is_empty() {
                row_labels.untitled
            } else {
                &entry.title
            };
            let id = entry.id.clone();
            let raw_title = entry.title.clone();
            let selected = selected_session(s) == Some(id.as_str());
            let row_key = format!("session-{id}");
            let (status_pill, status_clearable) = match row_badge_info(
                s,
                &id,
                workspace::active_session(s) == Some(id.as_str()),
                render_locale,
                &row_labels,
            ) {
                Some((kind, badge_label, tooltip, clearable)) => {
                    let pill = if clearable {
                        let clear_id = id.clone();
                        let clear_aria = catalogue::format(
                            render_locale,
                            "sessionList.status.clearAriaLabel",
                            &[("status", badge_label.as_ref())],
                        );
                        theme::session_status_pill(
                            &format!("session-status-{id}"),
                            kind,
                            badge_label.as_ref(),
                            Some(row_labels.status_clear),
                            Some(&clear_aria),
                            Some(Rc::new(move |s: &mut State, tx: &mut Tx| {
                                if workspace::clear_session_badge(s, &clear_id) {
                                    tx.instant();
                                }
                            })),
                        )
                    } else {
                        theme::session_status_pill::<State>(
                            &format!("session-status-{id}"),
                            kind,
                            badge_label.as_ref(),
                            tooltip.as_deref(),
                            None,
                            None,
                        )
                    };
                    (Some((pill, badge_label)), clearable)
                }
                None => (None, false),
            };
            let expander = if entry.has_children {
                let activity = descendant_activity(s, entry.parent_archived, &entry.descendants);
                let base_aria = catalogue::format(
                    render_locale,
                    if entry.expanded {
                        "sessionList.expand.collapseAriaLabel"
                    } else {
                        "sessionList.expand.expandAriaLabel"
                    },
                    &[],
                );
                let base_title = catalogue::format(
                    render_locale,
                    if entry.expanded {
                        "sessionList.expand.collapseTitle"
                    } else {
                        "sessionList.expand.expandTitle"
                    },
                    &[],
                );
                let (aria, tip) = if let Some(summary) = activity.summary(render_locale) {
                    (
                        catalogue::format(
                            render_locale,
                            "sessionList.expand.withChildActivity",
                            &[("action", &base_aria), ("activity", &summary)],
                        ),
                        catalogue::format(
                            render_locale,
                            "sessionList.expand.withChildActivity",
                            &[("action", &base_title), ("activity", &summary)],
                        ),
                    )
                } else {
                    (base_aria, base_title)
                };
                let expand_id = id.clone();
                Some(theme::row_expander(
                    &format!("session-expand-{id}"),
                    entry.expanded,
                    activity.highest_kind(),
                    &aria,
                    &tip,
                    screen::action_tx(&s.input_scope, move |s, _tx| {
                        session_actions::toggle_expanded(s, expand_id.clone())
                    }),
                ))
            } else if any_has_children {
                Some(theme::row_expander_spacer())
            } else {
                None
            };
            let checkbox = l.show_search.then(|| {
                let mut thread_ids = Vec::with_capacity(1 + entry.descendants.len());
                thread_ids.push(id.clone());
                thread_ids.extend(entry.descendants.iter().map(|(desc, _)| desc.clone()));
                let checked = thread_ids
                    .iter()
                    .all(|tid| session_actions::is_selected(s, tid));
                let click = |ids: Vec<String>| {
                    screen::action_tx(&s.input_scope, move |s, tx| {
                        session_actions::toggle_selected_many(s, ids.clone(), !checked, tx)
                    })
                };
                let button = theme::row_checkbox(
                    &format!("session-select-{id}"),
                    checked,
                    row_labels.select_checkbox,
                    click(thread_ids.clone()),
                );
                if touch {
                    return button;
                }
                let scope = s.input_scope.clone();
                let click = click(thread_ids.clone());
                s.session_actions.selection_sweep.control(
                    button,
                    "session-selection",
                    thread_ids,
                    checked,
                    rune_theme_codenomad::toggle_sweep::Timing::Live,
                    click,
                    move |s: &mut State, threads, selected, tx| {
                        if s.current_scope(&scope)
                            && s.screen.launcher().is_some_and(|l| l.show_search)
                        {
                            session_actions::toggle_selected_many(
                                s,
                                threads.into_iter().flatten().collect(),
                                selected,
                                tx,
                            );
                        }
                    },
                )
            });
            let favorite = session_actions::is_favorite(s, &id);
            let fav_disabled = session_actions::favorite_disabled(s, &id);
            let ren_disabled = session_actions::rename_disabled(s, &id);
            let archived = session_actions::is_archived(s, &id);
            let archived_pill = archived.then(|| {
                (
                    theme::session_archived_pill(
                        &format!("session-archived-{id}"),
                        row_labels.status_archived,
                        selected,
                    ),
                    row_labels.status_archived,
                )
            });
            let arch_disabled = session_actions::archive_disabled(s, &id);
            let del_disabled = session_actions::delete_disabled(s, &id);
            let row_compact_desktop =
                !compact_actions && (status_pill.is_some() || archived_pill.is_some());
            let row_compact_actions = compact_actions || row_compact_desktop;
            let (inline_actions, overflow_trigger) = if row_compact_actions {
                let menu = build_session_menu(
                    &s.input_scope,
                    &id,
                    &raw_title,
                    title,
                    favorite,
                    fav_disabled,
                    ren_disabled,
                    disabled,
                    archived,
                    arch_disabled,
                    del_disabled,
                    touch,
                    row_compact_desktop,
                    &row_labels,
                );
                let (trigger, _) = action_menu::view(
                    &l.session_menu,
                    session_menu_state,
                    menu,
                    theme::overflow_trigger(row_labels.more, compact_actions),
                    menu_viewport,
                );
                (Vec::new(), Some(trigger))
            } else {
                let fav_id = id.clone();
                let rename_id = id.clone();
                let rename_title = raw_title.clone();
                let rename_key = format!("session-rename-{id}");
                let rename_return = rename_key.clone();
                let copy_id = id.clone();
                let reload_id = id.clone();
                let arch_id = id.clone();
                let del_id = id.clone();
                let del_label = title.to_owned();
                let del_key = format!("session-delete-{id}");
                let del_return = del_key.clone();
                let actions = vec![
                    theme::row_action(
                        &format!("session-favorite-{id}"),
                        if favorite { &STAR_FILLED } else { &STAR },
                        if favorite {
                            row_labels.favorite_remove
                        } else {
                            row_labels.favorite_add
                        },
                        fav_disabled,
                        if favorite {
                            RowActionTone::Favorite
                        } else {
                            RowActionTone::Default
                        },
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::toggle_favorite(s, fav_id.clone(), tx)
                        }),
                    ),
                    theme::row_action(
                        &rename_key,
                        &PENCIL,
                        row_labels.rename,
                        ren_disabled,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::open_rename(
                                s,
                                rename_id.clone(),
                                rename_title.clone(),
                                Some(rename_return.clone()),
                                tx,
                            )
                        }),
                    ),
                    theme::row_action(
                        &format!("session-copy-{id}"),
                        &COPY,
                        row_labels.copy,
                        false,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            copy_session_id(s, &copy_id, tx)
                        }),
                    ),
                    theme::row_action(
                        &format!("session-reload-{id}"),
                        &ROTATE_CW,
                        row_labels.reload,
                        disabled,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            launcher::reload_session(s, reload_id.clone(), tx)
                        }),
                    ),
                    theme::row_action(
                        &format!("session-archive-{id}"),
                        if archived { &ARCHIVE_RESTORE } else { &ARCHIVE },
                        if archived {
                            row_labels.restore
                        } else {
                            row_labels.archive
                        },
                        arch_disabled,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::toggle_archive(s, arch_id.clone(), tx)
                        }),
                    ),
                    theme::row_action(
                        &del_key,
                        &TRASH,
                        row_labels.delete,
                        del_disabled,
                        RowActionTone::Danger,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::request_delete(
                                s,
                                del_id.clone(),
                                del_label.clone(),
                                Some(del_return.clone()),
                                tx,
                            )
                        }),
                    ),
                ];
                (actions, None)
            };
            let reveal_actions = l.hovered_session_row.as_deref() == Some(id.as_str())
                || s.session_actions.focused_row() == Some(id.as_str())
                || l.focused_session_row.as_deref() == Some(id.as_str())
                || l.open_session_menu
                    .as_ref()
                    .is_some_and(|(open_id, _, _)| open_id == &id);
            let favorite_pin =
                favorite.then(|| theme::favorite_indicator(&format!("session-favorite-pin-{id}")));
            let hover_scope = s.input_scope.clone();
            let hover_id = id.clone();
            theme::session_row(
                &row_key,
                title,
                selected,
                reveal_actions,
                navigation_blocked,
                i + 1 == count,
                entry.is_subsession,
                compact_actions,
                SessionRowSlots {
                    depth: entry.depth,
                    checkbox,
                    expander,
                    archived_pill,
                    status_pill,
                    status_clearable,
                    favorite_pin,
                    inline_actions,
                    overflow_trigger,
                },
                screen::action_tx(&s.input_scope, move |s, tx| {
                    tx.focus(format!("session-{id}"), tx.focus_visible());
                    if s.screen.launcher().is_some_and(|l| !l.can_select_session()) {
                        return;
                    }
                    launcher::choose(s, id.clone(), tx);
                    if !s.screen.is_launcher()
                        && workspace::active_session(s) == Some(id.as_str())
                        && let Some(a) = s.agent.as_mut()
                    {
                        a.focus_session_request(&id);
                    }
                }),
            )
            .on_hover_change(move |s: &mut State, inside, tx| {
                if !s.current_scope(&hover_scope) {
                    return;
                }
                if let Some(l) = s.screen.launcher_mut() {
                    if inside {
                        if l.hovered_session_row.as_deref() != Some(hover_id.as_str()) {
                            l.hovered_session_row = Some(hover_id.clone());
                            tx.instant();
                        }
                    } else if l.hovered_session_row.as_deref() == Some(hover_id.as_str()) {
                        l.hovered_session_row = None;
                        tx.instant();
                    }
                }
            })
            .content_direction()
        },
    )
    .role("list")
    .label(title)
    .focus_group()
    .on_key(move |s: &mut State, event, tx| {
        if event.mods != rune::Mods::default() || nav_rows.is_empty() {
            return false;
        }
        let Some(focused) = tx.focused().map(str::to_owned) else {
            return false;
        };
        let Some((current_id, part)) = parse_row_focus(&focused) else {
            return false;
        };
        let Some(pos) = nav_rows.iter().position(|row| row.id == current_id) else {
            return false;
        };
        let forward = if rtl {
            rune::Key::Left
        } else {
            rune::Key::Right
        };
        let backward = if rtl {
            rune::Key::Right
        } else {
            rune::Key::Left
        };
        if event.key == rune::Key::Down || event.key == rune::Key::Up {
            let delta = if event.key == rune::Key::Down {
                1_isize
            } else {
                -1_isize
            };
            let next = pos.saturating_add_signed(delta);
            if next < nav_rows.len() && next != pos {
                let target_id = &nav_rows[next].id;
                tx.scroll_into_view_in("session-list", format!("session-row-{target_id}"));
                tx.focus(format!("session-{target_id}"), true);
                if let Some(l) = s.screen.launcher_mut() {
                    l.focused_session_row = Some(target_id.clone());
                }
                return true;
            }
            return false;
        }
        if event.key == forward || event.key == backward {
            let entry = &nav_rows[pos];
            let mut slots: Vec<(RowFocus, String)> = Vec::new();
            if s.screen.launcher().is_some_and(|l| l.show_search) {
                slots.push((RowFocus::Checkbox, format!("session-select-{current_id}")));
            }
            if entry.has_children {
                slots.push((RowFocus::Expand, format!("session-expand-{current_id}")));
            }
            slots.push((RowFocus::Main, format!("session-{current_id}")));
            let selected = workspace::active_session(s) == Some(current_id);
            let badge_info = row_badge_info(s, current_id, selected, render_locale, &nav_labels);
            if part == RowFocus::Status
                || badge_info
                    .as_ref()
                    .is_some_and(|(_, _, _, clearable)| *clearable)
            {
                slots.push((RowFocus::Status, format!("session-status-{current_id}")));
            }
            if compact_actions
                || badge_info.is_some()
                || session_actions::is_archived(s, current_id)
            {
                slots.push((
                    RowFocus::Overflow,
                    format!("session-actions-{current_id}:trigger"),
                ));
            } else {
                // Keep the currently focused slot in order even if it became disabled mid-flight
                // so Left/Right can always move away to neighboring enabled actions.
                if part == RowFocus::Favorite || !session_actions::favorite_disabled(s, current_id)
                {
                    slots.push((RowFocus::Favorite, format!("session-favorite-{current_id}")));
                }
                if part == RowFocus::Rename || !session_actions::rename_disabled(s, current_id) {
                    slots.push((RowFocus::Rename, format!("session-rename-{current_id}")));
                }
                slots.push((RowFocus::Copy, format!("session-copy-{current_id}")));
                if part == RowFocus::Reload || !disabled {
                    slots.push((RowFocus::Reload, format!("session-reload-{current_id}")));
                }
                if part == RowFocus::Archive || !session_actions::archive_disabled(s, current_id) {
                    slots.push((RowFocus::Archive, format!("session-archive-{current_id}")));
                }
                if part == RowFocus::Delete || !session_actions::delete_disabled(s, current_id) {
                    slots.push((RowFocus::Delete, format!("session-delete-{current_id}")));
                }
            }
            let Some(idx) = slots.iter().position(|(slot, _)| *slot == part) else {
                return false;
            };
            let target = if event.key == forward {
                slots.get(idx + 1).map(|(_, k)| k.clone())
            } else {
                idx.checked_sub(1)
                    .and_then(|i| slots.get(i))
                    .map(|(_, k)| k.clone())
            };
            if let Some(target) = target {
                tx.focus_when_shown(target, true);
                if let Some(l) = s.screen.launcher_mut() {
                    l.focused_session_row = Some(current_id.to_owned());
                }
                return true;
            }
            return false;
        }
        false
    });
    let mut items = col().full_width().child(items);
    let filter_empty_state = searching
        || (l.show_search
            && (active_archive_filter != ArchiveFilter::Active
                || active_worktree_filter.is_some()
                || !active_include_main
                || active_include_sub
                || active_favorites_only));
    let search_failed = Search::failed(s, l);
    let search_pending = Search::pending(s, l);
    let can_continue_search = Search::can_advance(s, l);
    if search_pending {
        items = items
            .child(git_panel::note(t("rune.loading"), "status").key("sessions-search-loading"));
    } else if search_failed || !searching && l.linked.failed {
        items =
            items.child(git_panel::note(t("rune.list_error"), "alert").key("sessions-list-error"));
    } else if !can_continue_search
        && active_favorites_only
        && count == 0
        && !(l.pending || l.linked.pending() || session_actions::is_auto_paging(s))
    {
        items = items.child(
            git_panel::note(t("sessionList.favorite.empty"), "status")
                .key("sessions-favorites-empty"),
        );
    } else if !can_continue_search
        && filter_empty_state
        && count == 0
        && !(l.pending || l.linked.pending() || session_actions::is_auto_paging(s))
    {
        items = items.child(
            git_panel::note(t("unifiedPicker.empty"), "status").key("sessions-search-empty"),
        );
    } else if !searching
        && count == 0
        && (l.pending || l.linked.pending() || session_actions::is_auto_paging(s))
        && l.error.is_none()
    {
        items = items.child(
            git_panel::note(t("sessionList.loading.initial"), "status").key("sessions-loading"),
        );
    } else if !can_continue_search && !filter_empty_state && count == 0 && l.error.is_none() {
        items =
            items.child(git_panel::note(t("rune.empty_sessions"), "status").key("sessions-empty"));
    } else if !searching && count > 0 && l.error.is_none() && session_actions::is_auto_paging(s) {
        items = items.child(
            git_panel::note(t("sessionList.loading.more"), "status").key("sessions-more-loading"),
        );
    }
    if let Some(error) = l.error {
        items = items.child(git_panel::note(t(error), "alert").key("sessions-error"));
    }
    let catalogue_retry =
        !l.show_search && (l.error.is_some() || l.creation_uncertain || l.linked.failed);
    let show_retry = catalogue_retry || search_failed;
    if show_retry || can_continue_search {
        let footer = layout::action_row()
            .pad(Space::Sm)
            .key("sessions-footer")
            .child(button_tx(
                "refresh-sessions",
                t(if show_retry {
                    "sessionList.loadError.retry"
                } else {
                    "missionsPanel.pages.more"
                }),
                !workspace::input_ready(s) || search_pending,
                screen::action_tx(scope, move |s, tx| {
                    if let Some(l) = s.screen.launcher_mut()
                        && (!catalogue_retry && (search_failed || can_continue_search))
                    {
                        if can_continue_search {
                            l.search_results.advance();
                        } else {
                            l.search_results.invalidate();
                        }
                        (s.wake)();
                        tx.instant();
                    } else {
                        launcher::list(s, false);
                    }
                }),
            ));
        items = items.child(footer);
    }
    let mut pane = col()
        .full_width()
        .full_height()
        .key("sessions-sidebar-body");
    if floating {
        // Shortcut: `crates/` is out of scope for this branch; across all CodeNomad palettes
        // `surface-canvas` and `surface-overlay` both resolve to `surface-shade-strong`.
        // Upgrade path: replace with a dedicated `Layout::overlay_surface()` in `rune-theme-codenomad`.
        pane = pane.reading_surface();
    }
    pane = pane.child(header.key("sessions-toolbar")).children(search);
    if l.show_title {
        pane = pane.child(
            git_panel::context()
                .key("session-create-form")
                .child(
                    hinted_field(&l.title, t("rune.session_title"))
                        .label(t("rune.session_title"))
                        .autofill(rune::Autofill::Off)
                        .on_edit(screen::edit(scope, Editor::Title))
                        .on_key(editor_keys)
                        .on_submit(screen::action_tx(scope, launcher::create))
                        .build(&field_kit(layout::dark()))
                        .key("session-title"),
                )
                .child(button_tx(
                    "create-session",
                    t("rune.create"),
                    disabled || l.creation_uncertain || l.title.text.trim().is_empty(),
                    screen::action_tx(scope, launcher::create),
                )),
        );
    }
    let open_menu_overlay = l
        .open_session_menu
        .as_ref()
        .filter(|(_, _, row_compact_desktop)| compact_actions || *row_compact_desktop)
        .and_then(|(id, _, row_compact_desktop)| {
            rows.iter()
                .find(|entry| entry.id == *id)
                .map(|entry| (entry, *row_compact_desktop))
        })
        .and_then(|(entry, row_compact_desktop)| {
            let id = entry.id.as_str();
            let raw_title = entry.title.as_str();
            let display_label = if raw_title.is_empty() {
                labels.untitled
            } else {
                raw_title
            };
            let menu = build_session_menu(
                scope,
                id,
                raw_title,
                display_label,
                session_actions::is_favorite(s, id),
                session_actions::favorite_disabled(s, id),
                session_actions::rename_disabled(s, id),
                disabled,
                session_actions::is_archived(s, id),
                session_actions::archive_disabled(s, id),
                session_actions::delete_disabled(s, id),
                touch,
                row_compact_desktop,
                &labels,
            );
            let (_, surface) = action_menu::view(
                &l.session_menu,
                session_menu_state,
                menu,
                theme::overflow_trigger(labels.more, compact_actions),
                menu_viewport,
            );
            surface
        });
    let list_scroll = s.tool_diff_preferences.session_list_scroll.clone();
    pane.child(crate::chat::reading::track_other_scroller_hover(
        layout::thin_scroll_bar(
            col()
                .full_width()
                .remaining()
                .key("session-list")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .on_scroll_offset(move |at| {
                    list_scroll.set((at.offset[1], at.max[1]));
                })
                .child(items),
        ),
        crate::chat::reading::HOVER_SESSION_LIST,
    ))
    .children(open_menu_overlay)
}

#[cfg(test)]
mod visual_parity_tests {
    use crate::{
        Phase, State,
        agent_api::{Form, FormOwner, Permission},
        backend::Backend,
        catalog::Session,
        gallery::shell::fixture,
        init, strings, workspace,
    };
    use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
    use rune_theme_codenomad::{field_kit, kit};
    use serde_json::Value;

    fn english(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("en", || crate::view(s, cx))
    }

    fn english_shell(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("en", || crate::shell::view(s, cx, |_, _| rune::col()))
    }

    fn hebrew(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("he", || crate::view(s, cx))
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn find_node<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        if value.get("key").and_then(Value::as_str) == Some(key) {
            return Some(value);
        }
        if let Some(children) = value.get("children").and_then(Value::as_array) {
            for child in children {
                if let Some(found) = find_node(child, key) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn test_backend(project_id: &str, session_id: &str) -> Backend {
        Backend {
            workspace: project_id.into(),
            session: session_id.into(),
            ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
        }
    }

    fn ready_agent(state: &State, project_id: &str, session_id: &str) -> crate::agent::Ui {
        let mut ui = crate::agent::Ui::new(crate::agent::start(
            test_backend(project_id, session_id),
            state.wake.clone(),
        ));
        ui.fixture_ready();
        ui
    }

    fn ready_project_state() -> State {
        let mut state = init();
        fixture(&mut state);
        let project = state.screen.launcher().unwrap().project.clone().unwrap();
        let backend = test_backend(&project.id, "session");
        let mut ui = workspace::Ui::new();
        ui.mark_ready();
        state.workspace = Some(ui);
        workspace::opened(&mut state, &project);
        let _ = workspace::bound(&mut state, &backend);
        let launcher = state.screen.launcher_mut().unwrap();
        launcher.sessions = vec![
            Session {
                id: "session".into(),
                title: "Active conversation with a very long title for truncation tooltip".into(),
            },
            Session {
                id: "second".into(),
                title: String::new(),
            },
        ];
        state
    }

    #[test]
    fn sidebar_surfaces_search_semantics_and_header_order_match_solid_in_light_and_dark() {
        for dark in [false, true] {
            let mut state = ready_project_state();
            state.screen.launcher_mut().unwrap().show_search = true;
            let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(dark, 1.0));
            settle(&mut rt);

            let elements = rt.elements();
            let panel = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sessions-panel"))
                .expect("docked sessions-panel");
            let body = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sessions-sidebar-body"))
                .expect("docked sessions-sidebar-body");
            let search_bar = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("session-search-bar"))
                .expect("session-search-bar");
            let search_field = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("session-search"))
                .expect("session-search");

            assert_eq!(panel.fill, kit(dark).c.layer_01);
            assert_eq!(
                body.fill.a, 0.0,
                "docked sidebar body should inherit surface-secondary from sessions-panel"
            );
            assert_eq!(search_field.fill, field_kit(dark).c.bg_base);
            assert!(
                search_field.rect[0] > search_bar.rect[0],
                "search bar must pad the search field away from panel edges"
            );
            assert!(
                search_field.rect[2] > 0.0 && search_field.rect[3] > 0.0,
                "search field must have non-zero bounds"
            );

            let new_btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("session-new"))
                .expect("session-new");
            let search_btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("session-search-toggle"))
                .expect("session-search-toggle");
            let back_btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sessionList.history.back"))
                .expect("back button");
            let forward_btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sessionList.history.forward"))
                .expect("forward button");
            assert!(
                back_btn.rect[0] < forward_btn.rect[0]
                    && forward_btn.rect[0] < new_btn.rect[0]
                    && new_btn.rect[0] < search_btn.rect[0],
                "header must place Back/Forward before centered title and New/Search trailing in LTR: back={} forward={} new={} search={}",
                back_btn.rect[0],
                forward_btn.rect[0],
                new_btn.rect[0],
                search_btn.rect[0]
            );

            let mut floating_state = ready_project_state();
            floating_state.screen.launcher_mut().unwrap().show_search = true;
            let mut floating_rt =
                Runtime::new(floating_state, english, (390.0, 844.0), Env::new(dark, 1.0));
            settle(&mut floating_rt);
            click(&mut floating_rt, "sessions-panel-toggle");
            assert!(floating_rt.state.shell.has_floating() && floating_rt.state.shell.visible(0));

            let floating_els = floating_rt.elements();
            let floating_body = floating_els
                .iter()
                .find(|el| el.key.as_deref() == Some("sessions-sidebar-body"))
                .expect("floating sessions-sidebar-body");
            let floating_search = floating_els
                .iter()
                .find(|el| el.key.as_deref() == Some("session-search"))
                .expect("floating session-search");
            assert_eq!(floating_body.fill, kit(dark).c.layer_02);
            assert_eq!(floating_search.fill, field_kit(dark).c.bg_base);
        }
    }

    #[test]
    fn sidebar_rtl_mirrors_header_actions_and_preserves_keyboard_and_untitled_fallback() {
        let state = ready_project_state();
        let mut rt = Runtime::new(state, hebrew, (1400.0, 900.0), Env::new(false, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let search_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search-toggle"))
            .expect("rtl session-search-toggle");
        let new_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-new"))
            .expect("rtl session-new");
        let forward_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sessionList.history.forward"))
            .expect("rtl forward");
        let back_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sessionList.history.back"))
            .expect("rtl back");
        assert!(
            search_btn.rect[0] < new_btn.rect[0]
                && new_btn.rect[0] < forward_btn.rect[0]
                && forward_btn.rect[0] < back_btn.rect[0],
            "RTL header must mirror Back/Forward leading and New/Search trailing: search={} new={} forward={} back={}",
            search_btn.rect[0],
            new_btn.rect[0],
            forward_btn.rect[0],
            back_btn.rect[0]
        );

        let tree = rt.accessibility_json();
        let second = find_node(&tree, "session-second").expect("untitled session node");
        assert_eq!(
            second["name"],
            strings::with_locale("he", || crate::strings::t("sessionList.session.untitled")),
            "untitled session must expose Hebrew fallback name: {second}"
        );
    }

    #[test]
    fn sidebar_empty_no_match_loading_and_error_states_have_clean_roles() {
        let mut empty = ready_project_state();
        empty.screen.launcher_mut().unwrap().sessions.clear();
        let mut rt = Runtime::new(empty, english, (1400.0, 900.0), Env::new(false, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let empty_node = find_node(&tree, "sessions-empty").expect("empty sessions note");
        assert_eq!(empty_node["role"], "status");
        assert!(find_node(&tree, "sessions-search-empty").is_none());

        let mut no_match = ready_project_state();
        {
            let l = no_match.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.search = TextEdit::new("zzzz-no-such-session");
        }
        let mut rt = Runtime::new(no_match, english, (1400.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let no_match_node =
            find_node(&tree, "sessions-search-empty").expect("no-match search note");
        assert_eq!(no_match_node["role"], "status");
        assert_eq!(no_match_node["name"], "No results found");
        assert!(find_node(&tree, "sessions-empty").is_none());

        let mut loading = ready_project_state();
        {
            let l = loading.screen.launcher_mut().unwrap();
            l.sessions.clear();
            l.pending = true;
        }
        let mut rt = Runtime::new(
            loading,
            english_shell,
            (1400.0, 900.0),
            Env::new(false, 1.0),
        );
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let loading_node = find_node(&tree, "sessions-loading").expect("initial loading note");
        assert_eq!(loading_node["role"], "status");
        assert_eq!(loading_node["name"], "Loading sessions…");
        assert!(find_node(&tree, "sessions-empty").is_none());

        let mut errored = ready_project_state();
        {
            let l = errored.screen.launcher_mut().unwrap();
            l.sessions.clear();
            l.error = Some("sessionList.reload.error");
        }
        let mut rt = Runtime::new(errored, english, (1400.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let err_node = find_node(&tree, "sessions-error").expect("sessions error alert");
        assert_eq!(err_node["role"], "alert");
        assert!(find_node(&tree, "sessions-empty").is_none());
        let retry = find_node(&tree, "refresh-sessions").expect("retry button");
        assert_eq!(retry["name"], "Retry");
    }

    #[test]
    fn sidebar_active_session_exposes_live_status_badge_and_keeps_keyboard_navigation() {
        let mut working = ready_project_state();
        working.phase = Phase::Streaming;
        let mut rt = Runtime::new(working, english, (1400.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let badge = find_node(&tree, "session-status-session").expect("working status badge");
        assert_eq!(badge["role"], "status");
        assert_eq!(badge["name"], "Working");

        let mut retrying = ready_project_state();
        retrying.phase = Phase::Reconnecting;
        let project_id = retrying
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();
        let mut running_agent = ready_agent(&retrying, &project_id, "session");
        running_agent.online = true;
        running_agent.running = true;
        retrying.agent = Some(running_agent);
        let mut rt = Runtime::new(retrying, english, (1400.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let badge = find_node(&tree, "session-status-session").expect("retrying status badge");
        assert_eq!(badge["role"], "status");
        assert_eq!(badge["name"], "Retrying");

        let mut perm = ready_project_state();
        perm.phase = Phase::Streaming;
        let project_id = perm
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();
        let mut agent = ready_agent(&perm, &project_id, "session");
        agent.permissions.push(Permission {
            tool: None,
            diff: None,
            id: "perm-1".into(),
            session_id: String::new(),
            action: "bash".into(),
            resources: vec![],
            message: String::new(),
            supported: true,
        });
        perm.agent = Some(agent);
        let mut rt = Runtime::new(perm, english, (1400.0, 900.0), Env::new(false, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let badge = find_node(&tree, "session-status-session").expect("permission status badge");
        assert_eq!(badge["role"], "status");
        assert_eq!(badge["name"], "Needs Permission");

        let mut question = ready_project_state();
        let project_id = question
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();
        let mut agent = ready_agent(&question, &project_id, "session");
        agent.forms.push(Form {
            id: "form-1".into(),
            owner: FormOwner::Session,
            title: "Choose".into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
        });
        question.agent = Some(agent);
        let mut rt = Runtime::new(question, english, (1400.0, 900.0), Env::new(false, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let badge = find_node(&tree, "session-status-session").expect("input status badge");
        assert_eq!(badge["role"], "status");
        assert_eq!(badge["name"], "Needs Input");

        rt.update(|_, tx| tx.focus("session-session", true));
        settle(&mut rt);
        let down = KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        };
        rt.key(down.clone());
        settle(&mut rt);
        rt.key_up(down);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.focused && el.key.as_deref() == Some("session-second")),
            "Down arrow in session list focus group must reach the next session row"
        );
    }

    #[test]
    fn sidebar_b3_b4_c4_hides_permanent_form_and_refresh_and_exposes_desktop_and_phone_actions() {
        // B4 + B3: when no session is selected, neither the permanent create form nor the
        // permanent Refresh button is rendered, and the header renders uppercase SESSIONS.
        let mut launcher_state = ready_project_state();
        launcher_state.show_launcher();
        let mut rt = Runtime::new(
            launcher_state,
            english,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        settle(&mut rt);

        assert!(
            rt.find("session-create-form").is_none() && rt.find("session-title").is_none(),
            "B4: permanent create form must stay hidden when no session is selected"
        );
        assert!(
            rt.find("refresh-sessions").is_none(),
            "B3: permanent Refresh button must not render outside error states"
        );
        // Desktop inline Copy ID action reveals on row hover and copies the session id to the clipboard.
        let (row_x, row_y) = rt.find("session-session").expect("active session row");
        rt.pointer_move(row_x, row_y);
        settle(&mut rt);
        click(&mut rt, "session-copy-session");
        assert_eq!(
            clipboard.text().map(|s| s.to_string()).as_deref(),
            Some("session")
        );

        // C4: at phone width 411x914, the full-screen floating drawer renders a visible `...`
        // overflow button on every row and opens the session action menu on tap.
        let phone_state = ready_project_state();
        let mut phone_rt = Runtime::new(phone_state, english, (411.0, 914.0), Env::new(true, 1.0));
        let phone_clip = rune::clipboard::memory();
        phone_rt.use_clipboard(&phone_clip);
        settle(&mut phone_rt);
        click(&mut phone_rt, "sessions-panel-toggle");

        assert!(phone_rt.find("session-create-form").is_none());
        assert!(phone_rt.find("refresh-sessions").is_none());
        assert!(
            phone_rt.find("session-actions-session:trigger").is_some()
                && phone_rt.find("session-actions-second:trigger").is_some(),
            "C4: every row in the phone drawer must expose a visible overflow actions trigger"
        );
        click(&mut phone_rt, "session-actions-second:trigger");
        assert!(
            phone_rt.find("session-actions-second:menu").is_some(),
            "C4: tapping the row overflow trigger must open the session actions menu"
        );
        click(&mut phone_rt, "session-actions-second:item:copy-id");
        assert_eq!(
            phone_clip.text().map(|s| s.to_string()).as_deref(),
            Some("second")
        );
        assert!(
            phone_rt.find("session-actions-second:menu").is_none(),
            "activating a menu item must close the session action menu"
        );

        // Bloquant #2: keyboard access to desktop inline actions (Right/Left + Down from action)
        // and to phone/floating overflow menu trigger (Right -> Enter -> Escape).
        rt.update(|_, tx| tx.focus("session-session", true));
        settle(&mut rt);
        for key in [Key::Right, Key::Right, Key::Left, Key::Down] {
            let ev = KeyEvent {
                key,
                mods: Mods::default(),
            };
            rt.key(ev.clone());
            settle(&mut rt);
            rt.key_up(ev);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.focused && el.key.as_deref() == Some("session-second")),
            "Right/Left must reach desktop row actions and Down from an action must advance to the next row"
        );

        // Step explicitly across all 6 Solid inline actions in order once favorites are ready.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.connection =
                    Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
            }
            crate::shell::session_actions::fixture_favorites(s, &[]);
        });
        settle(&mut rt);
        rt.update(|_, tx| tx.focus("session-session", true));
        settle(&mut rt);
        let right = KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        };
        for expected in [
            "session-favorite-session",
            "session-rename-session",
            "session-copy-session",
            "session-reload-session",
            "session-archive-session",
            "session-delete-session",
        ] {
            rt.key(right.clone());
            settle(&mut rt);
            rt.key_up(right.clone());
            assert!(
                rt.elements()
                    .iter()
                    .any(|el| el.focused && el.key.as_deref() == Some(expected)),
                "Right arrow must reach {expected} in Solid action order"
            );
        }

        // Phone/floating drawer: Right reaches the overflow trigger, Enter opens the menu,
        // and resizing to docked desktop closes the compact menu cleanly.
        phone_rt.update(|_, tx| tx.focus("session-session", true));
        settle(&mut phone_rt);
        let p_right = KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        };
        phone_rt.key(p_right.clone());
        settle(&mut phone_rt);
        phone_rt.key_up(p_right);
        assert!(
            phone_rt.elements().iter().any(
                |el| el.focused && el.key.as_deref() == Some("session-actions-session:trigger")
            ),
            "Right from a phone/floating session row must focus its overflow menu trigger"
        );
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        phone_rt.key(enter.clone());
        settle(&mut phone_rt);
        phone_rt.key_up(enter);
        assert!(
            phone_rt.find("session-actions-session:menu").is_some(),
            "Enter on the focused overflow trigger must open the session action menu"
        );
        phone_rt.set_viewport((1280.0, 800.0), 1.0);
        settle(&mut phone_rt);
        phone_rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
        });
        settle(&mut phone_rt);
        assert!(
            phone_rt.find("session-actions-session:menu").is_none()
                && phone_rt
                    .state
                    .screen
                    .launcher()
                    .and_then(|l| l.open_session_menu.as_ref())
                    .is_none(),
            "switching from compact floating drawer to docked desktop must dismiss the open overflow menu"
        );

        // Bloquant #1: creation_uncertain must keep Retry visible even after l.error clears.
        let mut uncertain = ready_project_state();
        if let Some(l) = uncertain.screen.launcher_mut() {
            l.error = None;
            l.creation_uncertain = true;
        }
        let mut uncertain_rt =
            Runtime::new(uncertain, english, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut uncertain_rt);
        assert!(
            uncertain_rt.find("refresh-sessions").is_some(),
            "Retry button must stay visible while creation_uncertain is set so the user can reconcile"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn session_actions_favorite_rename_archive_and_confirmed_delete_work_end_to_end() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex},
            thread,
            time::{Duration, Instant},
        };

        let s = ready_project_state();
        let project_id = s
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = format!("http://{}/", listener.local_addr().unwrap());
        let recorded = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let recorded_srv = recorded.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_srv = stop.clone();
        let srv_pid = project_id.clone();

        let worker = thread::spawn(move || {
            let fav_get = format!("GET /api/workspaces/{srv_pid}/session-favorites");
            let fav_put = format!("PUT /api/workspaces/{srv_pid}/session-favorites/");
            let wt_get = format!("GET /api/workspaces/{srv_pid}/worktrees");
            let sess_list = format!("GET /workspaces/{srv_pid}/instance/api/session");
            let sess_patch = format!("PATCH /workspaces/{srv_pid}/instance/api/session/");
            let sess_del = format!("DELETE /workspaces/{srv_pid}/instance/api/session/");
            let mut fav_rev = 1u64;
            let mut favs = std::collections::BTreeSet::<String>::new();
            // Seed "session" as already archived on the server to verify native `time.archived` hydration.
            let mut archived = std::collections::BTreeSet::<String>::from(["session".to_owned()]);
            while !stop_srv.load(std::sync::atomic::Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&chunk[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        for line in String::from_utf8_lossy(&buf[..pos]).lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_len
                    {
                        break;
                    }
                }
                let end = header_end.unwrap_or(buf.len());
                let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                let req_line = head.lines().next().unwrap_or("").to_owned();
                let body = String::from_utf8_lossy(&buf[end..]).into_owned();
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((req_line.clone(), body.clone()));

                let (status, reason, payload) = if req_line.starts_with(&fav_get) {
                    let map: serde_json::Map<String, serde_json::Value> = favs
                        .iter()
                        .map(|id| (id.clone(), serde_json::json!([])))
                        .collect();
                    (
                        200,
                        "OK",
                        serde_json::to_vec(&serde_json::json!({
                            "source": "test-srv",
                            "revision": fav_rev,
                            "records": map
                        }))
                        .unwrap(),
                    )
                } else if let Some(rest) = req_line.strip_prefix(&fav_put) {
                    let sid = rest.split_whitespace().next().unwrap_or("");
                    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                    if parsed["favorite"].as_bool() == Some(true) {
                        favs.insert(sid.to_owned());
                    } else {
                        favs.remove(sid);
                    }
                    fav_rev += 1;
                    let map: serde_json::Map<String, serde_json::Value> = favs
                        .iter()
                        .map(|id| (id.clone(), serde_json::json!([])))
                        .collect();
                    (
                        200,
                        "OK",
                        serde_json::to_vec(&serde_json::json!({
                            "source": "test-srv",
                            "revision": fav_rev,
                            "records": map
                        }))
                        .unwrap(),
                    )
                } else if req_line.starts_with(&wt_get) {
                    (
                        200,
                        "OK",
                        serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap(),
                    )
                } else if req_line.starts_with(&sess_list) {
                    let rows: Vec<serde_json::Value> = ["session", "second"]
                        .iter()
                        .map(|id| {
                            let mut time = serde_json::json!({ "created": 1 });
                            if archived.contains(*id) {
                                time["archived"] = serde_json::json!(1700000000);
                            }
                            serde_json::json!({
                                "id": id,
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": time
                            })
                        })
                        .collect();
                    (
                        200,
                        "OK",
                        serde_json::to_vec(&serde_json::json!({ "data": rows, "cursor": {} }))
                            .unwrap(),
                    )
                } else if let Some(rest) = req_line.strip_prefix(&sess_patch) {
                    let sid = rest.split_whitespace().next().unwrap_or("");
                    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                    if let Some(flag) = parsed.get("archived").and_then(|v| v.as_bool()) {
                        if flag {
                            archived.insert(sid.to_owned());
                        } else {
                            archived.remove(sid);
                        }
                    }
                    (204, "No Content", Vec::new())
                } else if req_line.starts_with(&sess_del) {
                    (204, "No Content", Vec::new())
                } else {
                    (
                        200,
                        "OK",
                        serde_json::to_vec(&serde_json::json!({ "data": [], "cursor": {} }))
                            .unwrap(),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });

        let mut s = ready_project_state();
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
        // Hydrate native `time.archived` through the ordinary catalog inventory fetch.
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(backend.sessions(&project, None))
            .unwrap();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend);
        }
        let full_english =
            |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
        let mut rt = Runtime::new(s, full_english, (411.0, 914.0), Env::new(true, 1.0));
        rt.on_key =
            Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
        settle(&mut rt);

        let recorded_dbg = recorded.clone();
        let poll_until = |rt: &mut Runtime<State>, step: &str, pred: &dyn Fn(&State) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                rt.update(|s, tx| {
                    let _ = crate::shell::session_actions::poll(s, tx);
                });
                settle(rt);
                if pred(&rt.state) {
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
            panic!(
                "timed out waiting for session action condition at step={step}; recorded={:?}",
                recorded_dbg.lock().unwrap()
            );
        };

        let click_and_poll = |rt: &mut Runtime<State>, key: &str| {
            click(rt, key);
            for _ in 0..4 {
                rt.update(|s, tx| {
                    let _ = crate::launcher::poll(s, tx);
                    let _ = crate::shell::session_actions::poll(s, tx);
                });
                rt.frame(1.0 / 60.0);
            }
        };

        // Open phone floating drawer so the sessions sidebar mounts and loads favorites + archived state.
        click_and_poll(&mut rt, "sessions-panel-toggle");
        poll_until(&mut rt, "favorites-and-archived-load", &|s| {
            !crate::shell::session_actions::favorite_disabled(s, "second")
                && crate::shell::session_actions::is_archived(s, "session")
                && !crate::shell::session_actions::is_archived(s, "second")
        });
        click_and_poll(&mut rt, "session-actions-second:trigger");
        for item in [
            "session-actions-second:item:favorite",
            "session-actions-second:item:rename",
            "session-actions-second:item:copy-id",
            "session-actions-second:item:reload",
            "session-actions-second:item:archive",
            "session-actions-second:item:delete",
        ] {
            assert!(
                rt.find(item).is_some(),
                "session overflow menu must expose {item}"
            );
        }

        // 1. Toggle Favorite -> PUT /api/workspaces/project/session-favorites/second
        click_and_poll(&mut rt, "session-actions-second:item:favorite");
        poll_until(&mut rt, "favorite-toggle", &|s| {
            crate::shell::session_actions::is_favorite(s, "second")
        });

        // 2. Rename -> open modal, edit title, submit PATCH { title }
        click_and_poll(&mut rt, "session-actions-second:trigger");
        click_and_poll(&mut rt, "session-actions-second:item:rename");
        assert!(rt.find("session-rename-dialog").is_some());
        let select_all = KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                ctrl: !cfg!(target_os = "macos"),
                cmd: true,
                logo: cfg!(target_os = "macos"),
                shift: false,
                alt: false,
            },
        };
        rt.key(select_all.clone());
        settle(&mut rt);
        rt.key_up(select_all);
        let typed = KeyEvent {
            key: Key::Text("Renamed Second".into()),
            mods: Mods::default(),
        };
        rt.key(typed.clone());
        settle(&mut rt);
        rt.key_up(typed);
        click_and_poll(&mut rt, "session-rename-confirm");
        poll_until(&mut rt, "rename-commit", &|s| {
            !crate::shell::session_actions::is_open(s)
                && s.screen.launcher().is_some_and(|l| {
                    l.sessions
                        .iter()
                        .any(|r| r.id == "second" && r.title == "Renamed Second")
                })
        });

        // 3. Delete -> confirm dialog with favorite warning, Cancel aborts, Confirm sends DELETE
        click_and_poll(&mut rt, "session-actions-second:trigger");
        click_and_poll(&mut rt, "session-actions-second:item:delete");
        assert!(rt.find("session-delete-dialog").is_some());
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("This also removes any affected favorites"),
            "deleting a favorited session must display the favorite warning: {tree}"
        );
        click_and_poll(&mut rt, "session-delete-cancel");
        assert!(rt.find("session-delete-dialog").is_none());
        assert!(
            rt.state
                .screen
                .launcher()
                .is_some_and(|l| l.sessions.iter().any(|r| r.id == "second"))
        );

        // 4. Archive -> PATCH { archived: true } hides inactive archived root (SH47),
        // while active archived "session" stays visible.
        click_and_poll(&mut rt, "session-actions-second:trigger");
        click_and_poll(&mut rt, "session-actions-second:item:archive");
        poll_until(&mut rt, "archive-toggle", &|s| {
            crate::shell::session_actions::is_archived(s, "second")
        });
        assert!(
            rt.find("session-row-second").is_none(),
            "archiving an inactive root session must hide it from the unarchived sidebar"
        );
        assert!(
            rt.find("session-row-session").is_some(),
            "active archived session must remain visible in the sidebar"
        );

        // Unarchive "second" on the test backend flag so we can exercise Delete Confirm via the menu.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher()
                && let (Some(b), Some(p)) = (&l.connection, &l.project)
            {
                b.client.set_session_archived_flag(&p.id, "second", false);
            }
        });
        settle(&mut rt);

        click_and_poll(&mut rt, "session-actions-second:trigger");
        click_and_poll(&mut rt, "session-actions-second:item:delete");
        click_and_poll(&mut rt, "session-delete-confirm");
        poll_until(&mut rt, "delete-confirm", &|s| {
            s.screen
                .launcher()
                .is_some_and(|l| l.sessions.iter().all(|r| r.id != "second"))
        });

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = worker.join();

        let calls = recorded.lock().unwrap();
        let want_fav = format!("PUT /api/workspaces/{project_id}/session-favorites/second");
        let want_patch = format!("PATCH /workspaces/{project_id}/instance/api/session/second");
        let want_del = format!("DELETE /workspaces/{project_id}/instance/api/session/second");
        assert!(
            calls
                .iter()
                .any(|(line, body)| line.starts_with(&want_fav)
                    && body.contains("\"favorite\":true")),
            "expected favorite PUT call, got: {calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|(line, body)| line.starts_with(&want_patch)
                    && body.contains("\"title\":\"Renamed Second\"")),
            "expected rename PATCH call, got: {calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|(line, body)| line.starts_with(&want_patch)
                    && body.contains("\"archived\":true")),
            "expected archive PATCH call, got: {calls:?}"
        );
        assert!(
            calls.iter().any(|(line, _)| line.starts_with(&want_del)),
            "expected delete DELETE call, got: {calls:?}"
        );
    }

    #[test]
    fn shell_real_bench_sh3_sh4_sh5_sh6_header_favorites_and_clearable_badges() {
        let mut s = ready_project_state();
        s.phase = Phase::Streaming;
        if let Some(a) = s.agent.as_mut() {
            a.online = true;
            a.running = true;
        }
        crate::shell::session_actions::seed_favorites_for_test(&mut s, &["second"]);
        workspace::fixture_session_marker(
            &mut s,
            "second",
            None,
            workspace::SessionRowStatus::Idle,
        );

        let full_english =
            |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
        let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key =
            Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
        settle(&mut rt);

        // SH3: center header status badge visible while streaming.
        assert!(
            rt.find("session-header-status").is_some(),
            "SH3 header status pill must render while session is working"
        );

        // SH4: header mounts Solid controls without the non-Solid pencil rename trigger.
        assert!(
            rt.find("tab-rename-trigger").is_none(),
            "SH4 non-Solid pencil rename trigger must not appear in session-header"
        );
        for key in [
            "command-palette-toggle",
            "transcript-filters-trigger",
            "connection-status",
        ] {
            assert!(
                rt.find(key).is_some(),
                "SH4 session-header must mount {key}"
            );
        }

        // SH5: favorited session sorts first in both displayed rows and shortcut order (`visible_session_ids`),
        // and renders the pinned blue star on inactive favorite rows.
        assert_eq!(
            crate::shell::sidebar::visible_session_ids(&rt.state),
            vec!["second".to_string(), "session".to_string()],
            "SH5 favorite row must sort first for both display and Ctrl+1..9 shortcuts"
        );
        assert!(
            rt.find("session-favorite-pin-second").is_some(),
            "SH5 inactive favorite row must render always-visible blue star indicator"
        );

        // SH6: Idle pill is clearable on click; Interrupted pill is also clearable on click.
        assert!(
            rt.find("session-status-second").is_some(),
            "SH6 Idle pill must render on second session row"
        );
        click(&mut rt, "session-status-second");
        settle(&mut rt);
        assert!(
            rt.find("session-status-second").is_none(),
            "SH6 clicking clearable Idle pill must clear it"
        );

        rt.update(|s, tx| {
            workspace::fixture_session_marker(
                s,
                "second",
                None,
                workspace::SessionRowStatus::Interrupted,
            );
            tx.instant();
        });
        settle(&mut rt);
        assert!(
            rt.find("session-status-second").is_some(),
            "SH6 Interrupted pill must render"
        );
        click(&mut rt, "session-status-second");
        settle(&mut rt);
        assert!(
            rt.find("session-status-second").is_none(),
            "SH6 clicking clearable Interrupted pill must clear it"
        );
    }

    #[test]
    fn shell_real_bench_sh7_sh9_subsession_tree_and_continuous_paging() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use std::thread;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let page2_hits = Arc::new(AtomicUsize::new(0));
        let page2_hits_srv = page2_hits.clone();

        let worker = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let req_line = head.lines().next().unwrap_or("");
                let payload = if req_line.contains("/session-favorites") {
                    serde_json::to_vec(&serde_json::json!({
                        "source": "srv",
                        "revision": 1,
                        "records": {}
                    }))
                    .unwrap()
                } else if req_line.contains("/worktrees") {
                    serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap()
                } else if req_line.contains("cursor=page2") {
                    // Also test cursor cycle guard: returning cursor "page2" again must halt cleanly.
                    page2_hits_srv.fetch_add(1, Ordering::Relaxed);
                    serde_json::to_vec(&serde_json::json!({
                        "data": [
                            {
                                "id": "root-2",
                                "title": "Second Root",
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": { "created": 100, "updated": 100 }
                            },
                            {
                                "id": "child-1b",
                                "title": "Child Idle",
                                "parentID": "parent-1",
                                "location": { "directory": "/repo" },
                                "time": { "created": 200, "updated": 200 }
                            }
                        ],
                        "cursor": { "next": "page2" }
                    }))
                    .unwrap()
                } else {
                    serde_json::to_vec(&serde_json::json!({
                        "data": [
                            {
                                "id": "parent-1",
                                "title": "Parent Mission",
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": { "created": 300, "updated": 300 }
                            },
                            {
                                "id": "child-1a",
                                "title": "Child Working",
                                "parentID": "parent-1",
                                "location": { "directory": "/repo" },
                                "time": { "created": 250, "updated": 250 }
                            }
                        ],
                        "cursor": { "next": "page2" }
                    }))
                    .unwrap()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });

        let mut s = ready_project_state();
        let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend);
            l.sessions.clear();
        }
        workspace::fixture_session_marker(
            &mut s,
            "child-1a",
            Some("parent-1"),
            workspace::SessionRowStatus::Working,
        );
        workspace::fixture_session_marker(
            &mut s,
            "child-1b",
            Some("parent-1"),
            workspace::SessionRowStatus::Idle,
        );

        let full_english =
            |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
        let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key =
            Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
        rt.update(|s, _| crate::launcher::list(s, false));

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
                let _ = crate::shell::session_actions::poll(s, tx);
            });
            settle(&mut rt);
            if rt.find("session-row-root-2").is_some()
                && !crate::shell::session_actions::is_auto_paging(&rt.state)
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        // SH9: page 2 loaded continuously in background without locking `l.pending`,
        // no manual "more-sessions" gate, and repeating cursor halted after 1 fetch.
        assert!(
            rt.state.screen.launcher().is_some_and(|l| !l.pending),
            "SH9 background auto-paging must never leave launcher pending/locked"
        );
        assert!(
            rt.find("session-row-parent-1").is_some() && rt.find("session-row-root-2").is_some(),
            "SH9 continuous paging must load both page 1 and page 2 roots"
        );
        assert!(
            rt.find("more-sessions").is_none(),
            "SH9 manual more-sessions button must not be rendered"
        );
        assert_eq!(
            page2_hits.load(Ordering::Relaxed),
            1,
            "SH9 cursor cycle guard must halt after observing a repeated cursor once"
        );

        // SH7: parent shows collapsible expander with descendant activity summary.
        assert!(
            rt.find("session-expand-parent-1").is_some(),
            "SH7 parent with sub-sessions must show chevron expander"
        );
        assert!(
            rt.find("session-child-1a").is_none(),
            "SH7 sub-sessions stay collapsed until expanded"
        );
        let tree_collapsed = rt.accessibility_json().to_string();
        assert!(
            tree_collapsed.contains("1 subsession working, 1 subsession idle"),
            "SH7 expander must announce child activity counts: {tree_collapsed}"
        );

        // Expand parent and verify sub-sessions appear in both UI and `visible_session_ids` order.
        click(&mut rt, "session-expand-parent-1");
        settle(&mut rt);
        assert!(
            rt.find("session-child-1a").is_some() && rt.find("session-child-1b").is_some(),
            "SH7 expanding parent must mount sub-session rows"
        );
        assert_eq!(
            crate::shell::sidebar::visible_session_ids(&rt.state),
            vec![
                "parent-1".to_string(),
                "child-1a".to_string(),
                "child-1b".to_string(),
                "root-2".to_string(),
            ],
            "SH7 expanded sub-sessions must match visible_session_ids order"
        );

        // Collapse again.
        click(&mut rt, "session-expand-parent-1");
        settle(&mut rt);
        assert!(
            rt.find("session-child-1a").is_none(),
            "SH7 clicking chevron again must collapse sub-sessions"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = worker.join();
    }

    #[test]
    fn shell_real_bench_sh10_sh11_windows_menus_and_temporary_tab_strip() {
        let mut s = ready_project_state();
        s.workspace = Some(workspace::Ui::new());
        workspace::connected(&mut s);
        let full_english =
            |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
        let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            workspace::opened(
                s,
                &crate::catalog::Project {
                    id: "main-proj".into(),
                    path: "/repo/CodeNomad".into(),
                    temporary: false,
                },
            );
            workspace::new_tab(s, tx);
            let temp_proj = crate::catalog::Project {
                id: "temp-proj".into(),
                path: "/tmp/codenomad-temp-2026-11-28".into(),
                temporary: true,
            };
            workspace::opened(s, &temp_proj);
            if let Some(l) = s.screen.launcher_mut() {
                l.project = Some(temp_proj);
            }
        });
        settle(&mut rt);

        // SH10: on Windows native desktop, exact 5 Solid menus without redundant app-title text,
        // and Edit menu preserves composer focus, enables Cut/Copy/Paste/Select All, and never
        // mutates composer draft when another input outside the composer is focused.
        if cfg!(target_os = "windows") {
            assert!(
                rt.find("app-title").is_none(),
                "SH10 Windows menu bar must omit redundant app-title text before menus"
            );
            for key in [
                "window.menu.file",
                "window.menu.edit",
                "window.menu.view",
                "window.menu.window",
                "window.menu.help",
            ] {
                assert!(
                    rt.find(key).is_some(),
                    "SH10 Windows menu bar must expose {key}"
                );
            }

            // Switch to chat view so the composer is mounted, focus it, select "hello", and
            // click Edit: preserve_focus_on_press keeps focus in the composer so Cut/Copy/Paste/
            // Select All are enabled and Cut removes "hello".
            rt.update(|s, _| s.show_chat());
            settle(&mut rt);
            assert!(
                rt.find("composer").is_some(),
                "SH10 test requires composer to be mounted"
            );
            rt.update(|s, tx| {
                s.draft = rune::edit::TextEdit::new("hello world");
                s.draft.set_selection(0, 5);
                tx.focus("composer", false);
            });
            settle(&mut rt);
            let before_edit = rt
                .elements()
                .into_iter()
                .filter(|el| el.focused || el.path.contains("/composer"))
                .map(|el| (el.path, el.role, el.focusable, el.focused, el.inert))
                .collect::<Vec<_>>();
            let is_disabled = |item: &Value| {
                item["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "disabled"))
            };
            click(&mut rt, "window.menu.edit");
            assert!(
                rt.popup_menu().is_none(),
                "BA14 Windows titlebar menu must render in-window without Win32 TrackPopupMenu"
            );
            let edit_tree = rt.accessibility_json();
            assert!(
                find_node(&edit_tree, "titlebar-menu-popover").is_some(),
                "SH10 in-window Edit menu popover must open"
            );
            for id in [
                "titlebar-menu-cut",
                "titlebar-menu-copy",
                "titlebar-menu-paste",
                "titlebar-menu-select-all",
            ] {
                let item = find_node(&edit_tree, id).unwrap_or_else(|| panic!("missing {id}"));
                assert!(
                    !is_disabled(item),
                    "Edit {id} must be enabled when composer text is selected: {item}; focus={before_edit:?}"
                );
            }
            click(&mut rt, "titlebar-menu-cut");
            assert_eq!(
                rt.state.draft.text, " world",
                "SH10 Edit Cut must remove selected composer text via TextEdit"
            );

            // Sidebar search and the composer both key their text input "input".
            click(&mut rt, "session-search-toggle");
            settle(&mut rt);
            rt.update(|s, tx| {
                s.draft.set_selection(0, s.draft.text.len());
                tx.focus("session-search", false);
            });
            settle(&mut rt);
            click(&mut rt, "window.menu.edit");
            let other_tree = rt.accessibility_json();
            assert!(
                find_node(&other_tree, "titlebar-menu-popover").is_some(),
                "SH10 in-window Edit menu popover must open outside composer"
            );
            for id in [
                "titlebar-menu-cut",
                "titlebar-menu-copy",
                "titlebar-menu-paste",
                "titlebar-menu-select-all",
            ] {
                let item = find_node(&other_tree, id).unwrap_or_else(|| panic!("missing {id}"));
                assert!(
                    !is_disabled(item),
                    "Edit {id} must be enabled when search is focused: {item}"
                );
            }
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::default(),
            });
            settle(&mut rt);
            assert!(
                rt.find("titlebar-menu-popover").is_none(),
                "SH10 Escape must close the in-window Edit menu"
            );
            assert_eq!(
                rt.state.draft.text, " world",
                "SH10 Edit menu outside composer must not mutate composer draft"
            );
        }

        // SH11: temporary workspace tab displays Temporary label (with hourglass icon in theme).
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("Temporary"),
            "SH11 temporary workspace tab must display localized Temporary label: {tree}"
        );
    }

    #[test]
    fn shell_real_bench_sh9_page_error_retry_and_refresh_reset() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use std::thread;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let fail_page2 = Arc::new(AtomicBool::new(true));
        let fail_page2_srv = fail_page2.clone();
        let page2_hits = Arc::new(AtomicUsize::new(0));
        let page2_hits_srv = page2_hits.clone();

        let worker = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let req_line = head.lines().next().unwrap_or("");
                let (status, payload) = if req_line.contains("/session-favorites") {
                    (
                        "200 OK",
                        serde_json::to_vec(&serde_json::json!({
                            "source": "srv",
                            "revision": 1,
                            "records": {}
                        }))
                        .unwrap(),
                    )
                } else if req_line.contains("/worktrees") {
                    (
                        "200 OK",
                        serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap(),
                    )
                } else if req_line.contains("cursor=page2") {
                    page2_hits_srv.fetch_add(1, Ordering::Relaxed);
                    if fail_page2_srv.load(Ordering::Relaxed) {
                        ("500 Internal Server Error", b"{}".to_vec())
                    } else {
                        (
                            "200 OK",
                            serde_json::to_vec(&serde_json::json!({
                                "data": [
                                    {
                                        "id": "root-2",
                                        "title": "Recovered Page 2",
                                        "parentID": null,
                                        "location": { "directory": "/repo" },
                                        "time": { "created": 100, "updated": 100 }
                                    }
                                ],
                                "cursor": { "next": null }
                            }))
                            .unwrap(),
                        )
                    }
                } else {
                    (
                        "200 OK",
                        serde_json::to_vec(&serde_json::json!({
                            "data": [
                                {
                                    "id": "root-1",
                                    "title": "Page 1 Root",
                                    "parentID": null,
                                    "location": { "directory": "/repo" },
                                    "time": { "created": 300, "updated": 300 }
                                }
                            ],
                            "cursor": { "next": "page2" }
                        }))
                        .unwrap(),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });

        let mut s = ready_project_state();
        let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend);
            l.sessions.clear();
        }
        let full_english =
            |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
        let mut rt = Runtime::new(s, full_english, (1280.0, 800.0), Env::new(false, 1.0));
        rt.update(|s, _| crate::launcher::list(s, false));

        // 1. Page 2 fails with 500: page 1 stays intact, error + Retry appear, no spin loop.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
                let _ = crate::shell::session_actions::poll(s, tx);
            });
            settle(&mut rt);
            if rt
                .state
                .screen
                .launcher()
                .is_some_and(|l| l.error.is_some())
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            rt.find("session-row-root-1").is_some(),
            "SH9 page 2 error must preserve already-loaded page 1 rows"
        );
        assert_eq!(
            rt.state.screen.launcher().and_then(|l| l.error),
            Some("rune.list_error"),
            "SH9 page 2 error must expose rune.list_error"
        );
        assert!(
            rt.find("refresh-sessions").is_some(),
            "SH9 page 2 error must expose Retry button"
        );
        assert_eq!(page2_hits.load(Ordering::Relaxed), 1);

        // 2. Recover page 2 and click Retry: listing_epoch resets halt/seen_cursors and loads page 2.
        fail_page2.store(false, Ordering::Relaxed);
        click(&mut rt, "refresh-sessions");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
                let _ = crate::shell::session_actions::poll(s, tx);
            });
            settle(&mut rt);
            if rt.find("session-row-root-2").is_some()
                && !crate::shell::session_actions::is_auto_paging(&rt.state)
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            rt.find("session-row-root-1").is_some() && rt.find("session-row-root-2").is_some(),
            "SH9 Retry after page 2 error must recover both pages"
        );
        assert_eq!(rt.state.screen.launcher().and_then(|l| l.error), None);
        assert_eq!(page2_hits.load(Ordering::Relaxed), 2);

        // 3. Explicit page-1 refresh after paging must reset seen_cursors and load page 2 again.
        rt.update(|s, _| crate::launcher::list(s, false));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
                let _ = crate::shell::session_actions::poll(s, tx);
            });
            settle(&mut rt);
            if page2_hits.load(Ordering::Relaxed) >= 3
                && rt.find("session-row-root-2").is_some()
                && !crate::shell::session_actions::is_auto_paging(&rt.state)
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            rt.find("session-row-root-1").is_some() && rt.find("session-row-root-2").is_some(),
            "SH9 refresh must not falsely trigger cursor cycle guard on page 2"
        );
        assert_eq!(page2_hits.load(Ordering::Relaxed), 3);

        stop.store(true, Ordering::Relaxed);
        let _ = worker.join();
    }

    #[test]
    fn sh14_sh15_single_line_compact_status_badge_and_no_sidebar_worktree_footer() {
        let mut state = ready_project_state();
        state.phase = Phase::Streaming;
        let project = state.screen.launcher().unwrap().project.clone().unwrap();
        let backend = test_backend(&project.id, "session");
        state.screen.launcher_mut().unwrap().connection = Some(backend.clone());
        crate::git::connected(&mut state, &backend);
        crate::git::fixture_worktrees(&mut state);
        crate::shell::session_actions::seed_favorites_for_test(&mut state, &["session", "second"]);
        workspace::fixture_session_marker(
            &mut state,
            "second",
            None,
            workspace::SessionRowStatus::Idle,
        );

        let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let rect_of = |key: &str| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
                .rect
        };

        for id in ["session", "second"] {
            let row_r = rect_of(&format!("session-row-{id}"));
            let title_r = rect_of(&format!("session-{id}"));
            let badge_r = rect_of(&format!("session-status-{id}"));
            let star_r = rect_of(&format!("session-favorite-pin-{id}"));

            assert!(
                (36.0..=40.0).contains(&row_r[3]),
                "single-line desktop row height for {id} must match Solid 36px min-height, got {} (row={row_r:?})",
                row_r[3]
            );
            let title_cy = title_r[1] + title_r[3] * 0.5;
            let badge_cy = badge_r[1] + badge_r[3] * 0.5;
            let star_cy = star_r[1] + star_r[3] * 0.5;
            assert!(
                (title_cy - badge_cy).abs() <= 4.0 && (badge_cy - star_cy).abs() <= 4.0,
                "SH14 title, status badge, and favorite star for {id} must share one horizontal band: title={title_r:?} badge={badge_r:?} star={star_r:?}"
            );
            assert!(
                title_r[0] + title_r[2] <= badge_r[0] + 1.0
                    && badge_r[0] + badge_r[2] <= star_r[0] + 1.0,
                "SH14 order for {id} must be title -> status badge -> favorite star: title={title_r:?} badge={badge_r:?} star={star_r:?}"
            );
            assert!(
                badge_r[2] >= 30.0,
                "SH14 status badge for {id} must keep non-shrinking width: {badge_r:?}"
            );
        }

        // SH15: no invented worktree bar at the foot of the sidebar; session list fills the bottom.
        assert!(rt.find("worktree-sidebar-bar").is_none());
        assert!(rt.find("worktree-create-open").is_none());
        assert!(rt.find("worktree-delete-open").is_none());
        let sidebar_r = rect_of("sessions-sidebar-body");
        let list_r = rect_of("session-list");
        assert!(
            ((sidebar_r[1] + sidebar_r[3]) - (list_r[1] + list_r[3])).abs() <= 2.0,
            "SH15 session-list must extend to the bottom of sessions-sidebar-body: sidebar={sidebar_r:?} list={list_r:?}"
        );
    }

    #[test]
    fn sh18_chevron_only_when_session_has_visible_active_subsessions() {
        let mut state = ready_project_state();
        let project = state.screen.launcher().unwrap().project.clone().unwrap();
        let backend = test_backend(&project.id, "rune-android");
        {
            let l = state.screen.launcher_mut().unwrap();
            l.connection = Some(backend.clone());
            l.sessions = vec![
                crate::catalog::Session {
                    id: "m12".into(),
                    title: "M#12 · portage vers Rune".into(),
                },
                crate::catalog::Session {
                    id: "rune-android".into(),
                    title: "Rune android".into(),
                },
                crate::catalog::Session {
                    id: "leaf".into(),
                    title: "Leaf session".into(),
                },
            ];
        }
        backend.replace_session_children(
            &project,
            [
                codenomad_client::http::ChildSession {
                    id: "m12-child".into(),
                    title: "Active subsession".into(),
                    parent_id: "m12".into(),
                    updated: 200,
                },
                codenomad_client::http::ChildSession {
                    id: "android-archived-child".into(),
                    title: "Archived subsession".into(),
                    parent_id: "rune-android".into(),
                    updated: 150,
                },
            ],
        );
        backend
            .client
            .set_session_archived_flag(&project.id, "android-archived-child", true);

        let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut rt);

        assert!(
            rt.find("session-expand-m12").is_some(),
            "SH18 session with active subsession must render an expand chevron"
        );
        assert!(
            rt.find("session-expand-rune-android").is_none(),
            "SH18 session whose only subsession is archived and inactive must NOT render a chevron"
        );
        assert!(
            rt.find("session-expand-leaf").is_none(),
            "SH18 session with zero subsessions must NOT render a chevron"
        );

        // If an archived subsession is live (working), its parent retains the chevron so it stays reachable.
        rt.update(|s, tx| {
            workspace::fixture_session_marker(
                s,
                "android-archived-child",
                Some("rune-android"),
                workspace::SessionRowStatus::Working,
            );
            tx.instant();
        });
        settle(&mut rt);
        assert!(
            rt.find("session-expand-rune-android").is_some(),
            "SH18 archived child that is actively working keeps its parent expandable"
        );
    }

    #[test]
    fn sh14_sh17_clicking_center_and_title_of_badged_rows_opens_session_and_never_focuses_favorite()
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        use std::thread;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let opened_requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let opened_srv = opened_requests.clone();

        let worker = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let req_line = head.lines().next().unwrap_or("").to_owned();
                if req_line.contains("/instance/api/session/") && req_line.starts_with("GET ") {
                    opened_srv.lock().unwrap().push(req_line.clone());
                }
                let payload = if req_line.contains("/session-favorites") {
                    serde_json::to_vec(&serde_json::json!({
                        "source": "srv",
                        "revision": 1,
                        "records": {
                            "m12": true,
                            "rune-android": true
                        }
                    }))
                    .unwrap()
                } else if req_line.contains("/worktrees") {
                    serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap()
                } else if req_line.contains("/instance/api/session/rune-android") {
                    serde_json::to_vec(&serde_json::json!({
                        "data": {
                            "id": "rune-android",
                            "title": "Rune android",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 100, "updated": 200 }
                        }
                    }))
                    .unwrap()
                } else if req_line.contains("/instance/api/session/m12") {
                    serde_json::to_vec(&serde_json::json!({
                        "data": {
                            "id": "m12",
                            "title": "M#12 · portage vers Rune",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 100, "updated": 180 }
                        }
                    }))
                    .unwrap()
                } else {
                    serde_json::to_vec(&serde_json::json!({ "data": [] })).unwrap()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });

        let mut state = ready_project_state();
        crate::settings::fixture_config(&mut state, &addr, serde_json::json!({}));
        crate::settings::fixture_state(&mut state, serde_json::json!({}));
        let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
        {
            let l = state.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            let mut rows = vec![
                crate::catalog::Session {
                    id: "m12".into(),
                    title: "M#12 · portage vers Rune".into(),
                },
                crate::catalog::Session {
                    id: "rune-android".into(),
                    title: "Rune android".into(),
                },
                crate::catalog::Session {
                    id: "other".into(),
                    title: "Other session".into(),
                },
            ];
            for idx in 0..30 {
                rows.push(crate::catalog::Session {
                    id: format!("extra-{idx}"),
                    title: format!("Extra session {idx}"),
                });
            }
            l.sessions = rows;
        }
        crate::shell::session_actions::seed_favorites_for_test(
            &mut state,
            &["m12", "rune-android"],
        );
        workspace::fixture_session_marker(
            &mut state,
            "m12",
            None,
            workspace::SessionRowStatus::Idle,
        );
        workspace::fixture_session_marker(
            &mut state,
            "rune-android",
            None,
            workspace::SessionRowStatus::Working,
        );
        // Non-favorite badged row must ALSO stay single-line with zero horizontal shift on hover.
        workspace::fixture_session_marker(
            &mut state,
            "other",
            None,
            workspace::SessionRowStatus::Working,
        );

        let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut rt);

        let rect_of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
                .rect
        };
        let click_point = |rt: &mut Runtime<State>, x: f32, y: f32| {
            rt.pointer_move(x, y);
            settle(rt);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(rt);
        };
        let wait_for_choose = |rt: &mut Runtime<State>, target: &str| {
            let needle = format!("/instance/api/session/{target}");
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if opened_requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|r| r.contains(&needle))
                {
                    return true;
                }
                rt.update(|s, tx| {
                    let _ = crate::launcher::poll(s, tx);
                });
                settle(rt);
                thread::sleep(Duration::from_millis(5));
            }
            false
        };

        // 4. Verify single-line desktop geometry (36px min-height) and zero horizontal shift on hover
        //    for BOTH favorite badged rows (`rune-android`, `m12`) and non-favorite badged rows (`other`).
        for (id, is_favorite) in [("rune-android", true), ("m12", true), ("other", false)] {
            let row_before = rect_of(&rt, &format!("session-row-{id}"));
            let title_before = rect_of(&rt, &format!("session-{id}"));
            let badge_before = rect_of(&rt, &format!("session-status-{id}"));
            assert!(
                (36.0..=40.0).contains(&row_before[3]),
                "single-line desktop height for {id} must match Solid 36px min-height, got {}",
                row_before[3]
            );
            if is_favorite {
                let star_before = rect_of(&rt, &format!("session-favorite-pin-{id}"));
                assert!(
                    title_before[0] + title_before[2] <= badge_before[0] + 1.0
                        && badge_before[0] + badge_before[2] <= star_before[0] + 1.0,
                    "SH14/SH17 order must be title -> badge -> star: title={title_before:?} badge={badge_before:?} star={star_before:?}"
                );
            } else {
                assert!(
                    title_before[0] + title_before[2] <= badge_before[0] + 1.0,
                    "SH14/SH17 order must be title -> badge: title={title_before:?} badge={badge_before:?}"
                );
            }
            // Hovering the center of the row must NOT shift title or badge horizontally or mount inline favorite button over center.
            let cx = row_before[0] + row_before[2] * 0.5;
            let cy = row_before[1] + row_before[3] * 0.5;
            rt.pointer_move(cx, cy);
            settle(&mut rt);
            let title_hovered = rect_of(&rt, &format!("session-{id}"));
            let badge_hovered = rect_of(&rt, &format!("session-status-{id}"));
            assert!(
                (title_hovered[2] - title_before[2]).abs() <= 1.0
                    && (badge_hovered[0] - badge_before[0]).abs() <= 1.0,
                "hovering badged row {id} must not crush title or shift badge: before=({title_before:?},{badge_before:?}) hovered=({title_hovered:?},{badge_hovered:?})"
            );
            assert!(
                rt.find(&format!("session-favorite-{id}")).is_none(),
                "hovering badged row {id} must use far-right compact overflow trigger instead of crushing inline favorite button into the row center"
            );
        }

        // 1. Real click at exact center of `Working` ("EN COURS") row opens the session and does NOT focus favorite.
        let working_row = rect_of(&rt, "session-row-rune-android");
        opened_requests.lock().unwrap().clear();
        click_point(
            &mut rt,
            working_row[0] + working_row[2] * 0.5,
            working_row[1] + working_row[3] * 0.5,
        );
        assert!(
            wait_for_choose(&mut rt, "rune-android"),
            "clicking center of Working (EN COURS) session row must open the session, requests={:?}",
            opened_requests.lock().unwrap()
        );
        assert!(
            !rt.elements().iter().any(|el| el.focused
                && el
                    .key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("session-favorite-"))),
            "clicking Working session row must NEVER move focus to Remove from favorites"
        );
        assert!(
            !rt.elements().iter().any(|el| el.focused
                && el
                    .key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("session-actions-"))),
            "clicking Working session row must NEVER bounce focus onto More actions trigger"
        );
        let focused_keys: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|el| el.focused)
            .map(|el| (el.key, el.role, el.path))
            .collect();
        assert!(
            focused_keys
                .iter()
                .any(|(key, _, _)| key.as_deref() == Some("session-rune-android")),
            "clicking Working session row must keep focus on the clicked session row while switching, got focused={focused_keys:?}"
        );
        // Clicking the non-clearable Working status badge itself also selects the session (matching Solid).
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.clear_pending_for_test();
            }
        });
        settle(&mut rt);
        let working_badge = rect_of(&rt, "session-status-rune-android");
        opened_requests.lock().unwrap().clear();
        click_point(
            &mut rt,
            working_badge[0] + working_badge[2] * 0.5,
            working_badge[1] + working_badge[3] * 0.5,
        );
        assert!(
            wait_for_choose(&mut rt, "rune-android"),
            "clicking non-clearable Working status badge must also open the session"
        );

        // 2. Real click directly on the `INACTIF` badge clears the badge WITHOUT opening the session.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.clear_pending_for_test();
            }
        });
        settle(&mut rt);
        let idle_row = rect_of(&rt, "session-row-m12");
        let idle_badge = rect_of(&rt, "session-status-m12");
        assert!(
            idle_badge[0] > idle_row[0] + idle_row[2] * 0.5,
            "INACTIF badge must sit to the right of row center so row-center clicks hit the title: row={idle_row:?} badge={idle_badge:?}"
        );
        opened_requests.lock().unwrap().clear();
        click_point(
            &mut rt,
            idle_badge[0] + idle_badge[2] * 0.5,
            idle_badge[1] + idle_badge[3] * 0.5,
        );
        assert!(
            rt.find("session-status-m12").is_none(),
            "clicking directly on Clear Idle badge must clear the INACTIF badge"
        );
        assert!(
            opened_requests.lock().unwrap().is_empty(),
            "clicking directly on Clear Idle badge must clear the badge without opening the session"
        );

        // 3. Re-seed Idle on `m12` and verify real click at exact center of the `INACTIF` row opens
        //    the session (without moving focus to Remove from favorites), and title click works after clearing too.
        rt.update(|s, _| {
            workspace::fixture_session_marker(s, "m12", None, workspace::SessionRowStatus::Idle);
            if let Some(l) = s.screen.launcher_mut() {
                l.clear_pending_for_test();
            }
        });
        settle(&mut rt);
        let idle_row = rect_of(&rt, "session-row-m12");
        opened_requests.lock().unwrap().clear();
        click_point(
            &mut rt,
            idle_row[0] + idle_row[2] * 0.5,
            idle_row[1] + idle_row[3] * 0.5,
        );
        assert!(
            wait_for_choose(&mut rt, "m12"),
            "clicking center of Idle (INACTIF) session row must open the session, requests={:?}",
            opened_requests.lock().unwrap()
        );
        assert!(
            !rt.elements().iter().any(|el| el.focused
                && el
                    .key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("session-favorite-"))),
            "SH40 clicking center of Idle favorite row must never move focus to Remove from favorites"
        );

        // Clicking title after badge is cleared still opens the session cleanly.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.clear_pending_for_test();
            }
        });
        settle(&mut rt);
        let idle_title = rect_of(&rt, "session-m12");
        opened_requests.lock().unwrap().clear();
        click_point(
            &mut rt,
            idle_title[0] + idle_title[2] * 0.5,
            idle_title[1] + idle_title[3] * 0.5,
        );
        assert!(
            wait_for_choose(&mut rt, "m12"),
            "clicking title after clearing badge must still open the session"
        );
        // SH40: even on an unbadged favorite row (`m12` after clearing Idle), clicking the center
        // of the row opens the session and MUST NOT move keyboard focus to Remove from favorites.
        assert!(
            !rt.elements().iter().any(|el| el.focused
                && el
                    .key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("session-favorite-"))),
            "SH40 clicking an unbadged favorite row must never move focus to Remove from favorites"
        );

        // SH16: selecting the 2nd visible row (`rune-android`) or promoting `m12` above it must
        // NEVER scroll `session-list` down to push `m12` above the top of the viewport.
        let list_rect = rect_of(&rt, "session-list");
        let m12_rect = rect_of(&rt, "session-row-m12");
        let (scroll_y, max_scroll) = rt.state.tool_diff_preferences.session_list_scroll.get();
        assert!(
            max_scroll > 0.0,
            "SH16 test requires a scrollable session-list (max_scroll={max_scroll})"
        );
        assert!(
            scroll_y <= 1.0 && m12_rect[1] >= list_rect[1] - 1.0,
            "SH16 session-list must stay at top without hiding M#12 above viewport: scroll_y={scroll_y} m12={m12_rect:?} list={list_rect:?}"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = worker.join();
    }

    #[test]
    fn streaming_session_keeps_sidebar_switchable_recovers_from_502_and_blocks_active_delete() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use std::thread;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let m12_hits = Arc::new(AtomicUsize::new(0));
        let m12_hits_srv = Arc::clone(&m12_hits);
        let worker = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let req_line = req.lines().next().unwrap_or("");
                let (status, payload) = if req_line.contains("/instance/api/session/m12") {
                    let hit = m12_hits_srv.fetch_add(1, Ordering::SeqCst);
                    if hit == 0 {
                        ("502 Bad Gateway", br#"{"error":"Bad Gateway"}"#.to_vec())
                    } else {
                        (
                            "200 OK",
                            br#"{"data":{"id":"m12","title":"M#12","location":{"directory":"/repo"},"listWorktreeSlug":"root"}}"#.to_vec(),
                        )
                    }
                } else {
                    ("200 OK", br#"{"data":[]}"#.to_vec())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });

        let mut state = ready_project_state();
        let pid = state
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();
        let base_backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
        let streaming_backend = crate::backend::Backend {
            workspace: pid.clone(),
            session: "rune-android".into(),
            ..base_backend.clone()
        };
        {
            let l = state.screen.launcher_mut().unwrap();
            l.connection = Some(base_backend);
            l.sessions = vec![
                crate::catalog::Session {
                    id: "m12".into(),
                    title: "M#12".into(),
                },
                crate::catalog::Session {
                    id: "rune-android".into(),
                    title: "Rune android".into(),
                },
                crate::catalog::Session {
                    id: "other".into(),
                    title: "Other session".into(),
                },
            ];
        }
        let _ = workspace::bound(&mut state, &streaming_backend);
        state.phase = crate::Phase::Streaming;

        let mut rt = Runtime::new(
            state,
            |s, cx| crate::strings::with_locale("fr", || crate::view(s, cx)),
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        let settle = |rt: &mut Runtime<State>| {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        };
        settle(&mut rt);

        fn find_a11y<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
            if tree["key"] == key {
                return Some(tree);
            }
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_a11y(child, key))
        }
        let is_disabled = |rt: &Runtime<State>, key: &str| {
            let tree = rt.accessibility_json();
            let node = find_a11y(&tree, key).unwrap_or_else(|| panic!("missing a11y node {key}"));
            node["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s == "disabled"))
        };

        // Active streaming session (empty draft): sidebar session rows stay enabled,
        // while deleting the active streaming session remains disabled.
        assert!(
            !is_disabled(&rt, "session-m12"),
            "sidebar session rows must NOT be disabled while active session is streaming"
        );
        assert!(
            !is_disabled(&rt, "session-other"),
            "other sidebar session rows must NOT be disabled while active session is streaming"
        );
        assert!(
            crate::shell::session_actions::delete_disabled(&rt.state, "rune-android"),
            "deleting the active streaming session must stay disabled"
        );
        assert!(
            !crate::shell::session_actions::delete_disabled(&rt.state, "m12"),
            "deleting a non-active session remains enabled while another session streams"
        );

        // 1. Click on `m12` hits HTTP 502: `l.pending` resets to false and rows remain clickable.
        let click_m12 = |rt: &mut Runtime<State>| {
            let (x, y) = rt.find("session-m12").expect("session-m12");
            rt.pointer_move(x, y);
            settle(rt);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(rt);
        };
        click_m12(&mut rt);
        let deadline_502 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline_502 {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
            });
            settle(&mut rt);
            if m12_hits.load(Ordering::SeqCst) >= 1 && !rt.state.screen.launcher().unwrap().pending
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            m12_hits.load(Ordering::SeqCst) >= 1,
            "clicking session row while streaming must issue choose request"
        );
        assert!(
            !rt.state.screen.launcher().unwrap().pending,
            "HTTP 502 during choose must clear launcher.pending"
        );
        assert_eq!(
            workspace::active_session(&rt.state),
            Some("rune-android"),
            "HTTP 502 must leave the current session active"
        );
        assert!(
            !is_disabled(&rt, "session-m12"),
            "sidebar session rows must remain clickable after HTTP 502 recovery"
        );

        // 2. With an unsent draft in the streaming session's composer, clicking `m12` succeeds
        //    (HTTP 200), switches active session, resets phase cleanly, and preserves the draft.
        rt.state.draft = rune::edit::TextEdit::new("draft on streaming session");
        settle(&mut rt);
        assert!(
            !is_disabled(&rt, "session-m12"),
            "sidebar session rows must stay enabled while streaming even with an unsent draft"
        );
        click_m12(&mut rt);
        let deadline_200 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline_200 {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
            });
            settle(&mut rt);
            if workspace::active_session(&rt.state) == Some("m12") {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            workspace::active_session(&rt.state),
            Some("m12"),
            "clicking another session while streaming must switch active session"
        );
        assert!(
            rt.state.phase == crate::Phase::Loading,
            "switching away from a streaming session must reset phase cleanly without leaking Streaming"
        );
        let restored = workspace::bound(&mut rt.state, &streaming_backend);
        assert_eq!(
            restored, "draft on streaming session",
            "leaving a streaming session must preserve its unsent composer draft"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = worker.join();
    }

    #[test]
    fn hovering_subsession_keeps_inline_actions_across_launcher_poll() {
        let mut state = ready_project_state();
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let project = state.screen.launcher().unwrap().project.clone().unwrap();
        backend.replace_session_children(
            &project,
            vec![codenomad_client::http::ChildSession {
                id: "child-sub".into(),
                title: "Subagent worker".into(),
                parent_id: "parent-root".into(),
                updated: 200,
            }],
        );
        {
            let l = state.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.sessions = vec![Session {
                id: "parent-root".into(),
                title: "Parent session".into(),
            }];
        }
        let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut rt);

        // Expand parent-root to reveal child-sub.
        click(&mut rt, "session-expand-parent-root");
        settle(&mut rt);
        let child_row = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-row-child-sub"))
            .expect("expanded subsession row")
            .rect;

        // Hover child-sub and pump launcher::poll across frames; hover must NOT be cleared.
        rt.pointer_move(
            child_row[0] + child_row[2] * 0.5,
            child_row[1] + child_row[3] * 0.5,
        );
        settle(&mut rt);
        for _ in 0..4 {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
            });
            settle(&mut rt);
        }
        assert_eq!(
            rt.state
                .screen
                .launcher()
                .and_then(|l| l.hovered_session_row.as_deref()),
            Some("child-sub"),
            "launcher::poll must preserve hovered_session_row for known subsessions"
        );
        let (copy_x, copy_y) = rt
            .find("session-copy-child-sub")
            .expect("hovering a subsession must keep inline Copy ID action mounted");
        rt.pointer_down(copy_x, copy_y);
        rt.pointer_up(copy_x, copy_y);
        settle(&mut rt);
    }

    #[test]
    fn sh45_sh46_subsession_tree_root_archive_propagation_activity_and_many_unfolded_rows() {
        let mut state = ready_project_state();
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let project = state.screen.launcher().unwrap().project.clone().unwrap();

        // Build a parent with 42 unarchived subsessions (2 working, 1 idle, 39 quiet)
        // plus nested grandchildren, and an archived root with one idle child + one working child.
        let mut children = Vec::new();
        for i in 0..42 {
            let id = format!("m12-sub-{i}");
            children.push(codenomad_client::http::ChildSession {
                id: id.clone(),
                title: format!("Worker {i}"),
                parent_id: "m12".into(),
                updated: 1_000 + i as u64,
            });
            if i < 6 {
                children.push(codenomad_client::http::ChildSession {
                    id: format!("m12-grand-{i}"),
                    title: format!("Grandchild {i}"),
                    parent_id: id,
                    updated: 2_000 + i as u64,
                });
            }
        }
        children.push(codenomad_client::http::ChildSession {
            id: "arch-idle-child".into(),
            title: "Archived root idle child".into(),
            parent_id: "arch-root".into(),
            updated: 500,
        });
        children.push(codenomad_client::http::ChildSession {
            id: "arch-live-child".into(),
            title: "Archived root live child".into(),
            parent_id: "arch-root".into(),
            updated: 501,
        });
        children.push(codenomad_client::http::ChildSession {
            id: "arch-live-idle-grand".into(),
            title: "Archived branch idle grandchild".into(),
            parent_id: "arch-live-child".into(),
            updated: 502,
        });
        backend.replace_session_children(&project, children);
        backend
            .client
            .set_session_archived_flag(&project.id, "arch-root", true);

        workspace::fixture_session_marker(
            &mut state,
            "m12-sub-0",
            Some("m12"),
            workspace::SessionRowStatus::Working,
        );
        workspace::fixture_session_marker(
            &mut state,
            "m12-sub-1",
            Some("m12"),
            workspace::SessionRowStatus::Working,
        );
        workspace::fixture_session_marker(
            &mut state,
            "m12-sub-2",
            Some("m12"),
            workspace::SessionRowStatus::Idle,
        );
        workspace::fixture_session_marker(
            &mut state,
            "arch-idle-child",
            Some("arch-root"),
            workspace::SessionRowStatus::Idle,
        );
        workspace::fixture_session_marker(
            &mut state,
            "arch-live-child",
            Some("arch-root"),
            workspace::SessionRowStatus::Working,
        );
        workspace::fixture_session_marker(
            &mut state,
            "arch-live-idle-grand",
            Some("arch-live-child"),
            workspace::SessionRowStatus::Idle,
        );

        {
            let l = state.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.sessions = vec![
                Session {
                    id: "m12".into(),
                    title: "M#12 · portage vers Rune".into(),
                },
                Session {
                    id: "arch-root".into(),
                    title: "Archived parent".into(),
                },
            ];
        }

        let mut rt = Runtime::new(state, english, (1280.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);

        // Before expanding, chevron activity summary counts active/badged descendants (2 working, 1 idle),
        // matching Solid `countDescendantActivity`, while archived root excludes idle on archived branches.
        let tree_collapsed = rt.accessibility_json();
        let m12_exp =
            find_node(&tree_collapsed, "session-expand-m12").expect("m12 expander must be mounted");
        let m12_label = m12_exp["name"].as_str().unwrap_or_default();
        assert!(
            m12_label.contains("2 subsessions working") && m12_label.contains("1 subsession idle"),
            "SH45 chevron must summarize active descendants (2 subsessions working, 1 subsession idle), got: {m12_label}"
        );

        let arch_exp = find_node(&tree_collapsed, "session-expand-arch-root")
            .expect("archived root with a working child remains expandable");
        let arch_label = arch_exp["name"].as_str().unwrap_or_default();
        assert!(
            arch_label.contains("1 subsession working") && !arch_label.contains("idle"),
            "SH45 archived root must propagate archived status and exclude idle counts, got: {arch_label}"
        );

        // Expand arch-root first (before m12 unfolds 42 rows above it and scrolls it off-screen),
        // then expand m12. Archived root hides its non-live idle child (`arch-idle-child`) and
        // idle grandchild (`arch-live-idle-grand`), keeping only the live working child.
        click(&mut rt, "session-expand-arch-root");
        settle(&mut rt);
        click(&mut rt, "session-expand-m12");
        settle(&mut rt);

        let visible_ids = crate::shell::sidebar::visible_session_ids(&rt.state);
        assert!(
            visible_ids.contains(&"m12-sub-0".to_string())
                && visible_ids.contains(&"m12-sub-41".to_string()),
            "unfolding m12 must project all 42 unarchived subsessions"
        );
        assert!(
            visible_ids.contains(&"arch-live-child".to_string()),
            "archived root must keep live working child visible"
        );
        assert!(
            !visible_ids.contains(&"arch-idle-child".to_string()),
            "SH45 archived root must hide non-live idle child"
        );
        assert!(
            !visible_ids.contains(&"arch-live-idle-grand".to_string()),
            "SH45 archived root must propagate archived status to grandchildren"
        );
    }

    #[test]
    fn sh47_hides_archived_roots_keeps_unarchived_subsessions_and_paginates_older_roots() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use std::thread;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();

        let worker = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let payload = if first.contains("cursor=older-page") {
                    serde_json::to_vec(&serde_json::json!({
                        "data": [
                            {
                                "id": "ses_prog",
                                "title": "prog : synchro auto multibackend / dev",
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": { "created": 10, "updated": 400 }
                            },
                            {
                                "id": "ses_backlog",
                                "title": "backlog",
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": { "created": 10, "updated": 300 }
                            },
                            {
                                "id": "ses_memory",
                                "title": "Tidy global CodeNomad agent memory",
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": { "created": 10, "updated": 200 }
                            },
                            {
                                "id": "ses_m26",
                                "title": "M#26 sessions favoris",
                                "parentID": null,
                                "location": { "directory": "/repo" },
                                "time": { "created": 10, "updated": 100 }
                            }
                        ],
                        "cursor": {}
                    }))
                    .unwrap()
                } else if first.contains("/session-favorites") {
                    serde_json::to_vec(&serde_json::json!({
                        "source": "test-srv",
                        "revision": 1,
                        "records": {}
                    }))
                    .unwrap()
                } else {
                    serde_json::to_vec(&serde_json::json!({ "data": [], "cursor": {} })).unwrap()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });

        let mut s = ready_project_state();
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let backend = Backend::unauthenticated(&addr).unwrap();

        // Populate archived roots (12 Mission runs + 2 Rune runs), 3 active Mission runs,
        // Rune android with 2 real unarchived subsessions (SH18), and one archived root with
        // an unarchived subsession that must stay hidden because the branch is not live.
        let mut page1_rows = vec![
            Session {
                id: "ses_android".into(),
                title: "Rune android".into(),
            },
            Session {
                id: "ses_fork".into(),
                title: "Fork: pre-release, release, ect".into(),
            },
        ];
        for i in 1..=3 {
            page1_rows.push(Session {
                id: format!("ses_mission_active_{i}"),
                title: "Mission · Sync serveur Rust · dev".into(),
            });
        }
        let mut children = vec![
            codenomad_client::http::ChildSession {
                id: "ses_run_a".into(),
                title: "Mission run-a Android critique".into(),
                parent_id: "ses_android".into(),
                updated: 900,
            },
            codenomad_client::http::ChildSession {
                id: "ses_run_b".into(),
                title: "Mission run-b Android critique".into(),
                parent_id: "ses_android".into(),
                updated: 850,
            },
        ];
        for i in 1..=12 {
            let id = format!("ses_mission_arch_{i}");
            page1_rows.push(Session {
                id: id.clone(),
                title: "Mission · Sync serveur Rust · dev".into(),
            });
            backend
                .client
                .set_session_archived_flag(&project.id, &id, true);
            children.push(codenomad_client::http::ChildSession {
                id: format!("ses_mission_arch_{i}_sub"),
                title: "Subagent".into(),
                parent_id: id,
                updated: 700,
            });
        }
        for (id, title) in [
            ("ses_rune_arch_1", "Rune · reprise réelle · 3c9ccca2"),
            ("ses_rune_arch_2", "Rune · session neuve · 75c992be"),
        ] {
            page1_rows.push(Session {
                id: id.into(),
                title: title.into(),
            });
            backend
                .client
                .set_session_archived_flag(&project.id, id, true);
        }
        // Archived root with a live working descendant stays visible (matching Solid).
        page1_rows.push(Session {
            id: "ses_arch_live_root".into(),
            title: "Archived With Live Child".into(),
        });
        backend
            .client
            .set_session_archived_flag(&project.id, "ses_arch_live_root", true);
        children.push(codenomad_client::http::ChildSession {
            id: "ses_arch_live_child".into(),
            title: "Running Child".into(),
            parent_id: "ses_arch_live_root".into(),
            updated: 950,
        });
        backend.replace_session_children(&project, children);
        workspace::fixture_session_marker(
            &mut s,
            "ses_arch_live_child",
            None,
            workspace::SessionRowStatus::Working,
        );
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.sessions = page1_rows;
            l.next = Some("older-page".into());
        }

        let mut rt = Runtime::new(s, english, (1280.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);

        // Background auto-pagination loads older roots from page 2 ("older-page").
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = crate::shell::session_actions::poll(s, tx);
            });
            settle(&mut rt);
            if rt
                .state
                .screen
                .launcher()
                .is_some_and(|l| l.next.is_none() && l.sessions.iter().any(|r| r.id == "ses_m26"))
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        let visible = super::visible_session_ids(&rt.state);
        assert_eq!(
            visible,
            vec![
                "ses_android",
                "ses_fork",
                "ses_mission_active_1",
                "ses_mission_active_2",
                "ses_mission_active_3",
                "ses_arch_live_root",
                "ses_prog",
                "ses_backlog",
                "ses_memory",
                "ses_m26",
            ],
            "SH47 must hide inactive archived roots, retain live archived branches, and paginate older active roots"
        );
        // SH18: Rune android retains its chevron and real unarchived subsessions on expand.
        assert!(
            rt.find("session-expand-ses_android").is_some(),
            "SH18 unarchived subsessions under Rune android must keep its expand chevron"
        );
        click(&mut rt, "session-expand-ses_android");
        settle(&mut rt);
        let expanded = super::visible_session_ids(&rt.state);
        assert!(expanded.iter().any(|id| id == "ses_run_a"));
        assert!(expanded.iter().any(|id| id == "ses_run_b"));

        stop.store(true, Ordering::Relaxed);
        let _ = worker.join();
    }

    #[test]
    fn sh47_c_archive_filter_badge_checkboxes_and_bulk_selection_match_legacy() {
        fn french(s: &State, cx: &mut Cx<State>) -> El {
            strings::with_locale("fr", || crate::view(s, cx))
        }

        let mut s = ready_project_state();
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend
            .client
            .set_session_archived_flag(&project.id, "ses_arch_1", true);
        backend
            .client
            .set_session_archived_flag(&project.id, "ses_arch_2", true);
        backend
            .client
            .set_session_archived_flag(&project.id, "ses_active_arch", true);
        let mut active_backend = backend.clone();
        active_backend.workspace = project.id.clone();
        active_backend.session = "ses_active_arch".into();
        workspace::bound(&mut s, &active_backend);
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(backend.clone());
            l.sessions = vec![
                Session {
                    id: "ses_live".into(),
                    title: "Session active".into(),
                },
                Session {
                    id: "ses_active_arch".into(),
                    title: "Session sélectionnée archivée".into(),
                },
                Session {
                    id: "ses_arch_1".into(),
                    title: "Mission · Sync serveur Rust · dev".into(),
                },
                Session {
                    id: "ses_arch_2".into(),
                    title: "Rune · reprise réelle".into(),
                },
            ];
        }

        let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
        settle(&mut rt);

        // 1. Default view (filter bar closed): hides inactive archived rows, keeps selected archived
        //    row AND renders the "ARCHIVÉE" pill badge beside its title; no row checkboxes yet.
        assert_eq!(
            super::visible_session_ids(&rt.state),
            vec!["ses_live", "ses_active_arch"]
        );
        assert!(rt.find("session-select-ses_live").is_none());
        let active_arch_badge = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-archived-ses_active_arch"))
            .expect("selected archived row must render ARCHIVÉE pill badge");
        assert_eq!(active_arch_badge.label.as_deref(), Some("Archivée"));
        let active_arch_title = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-ses_active_arch"))
            .expect("selected archived row title button");
        assert!(
            active_arch_badge.rect[0]
                >= active_arch_title.rect[0] + active_arch_title.rect[2] - 2.0,
            "ARCHIVÉE pill badge must sit to the right of the title"
        );

        // 2. Open search/filter bar -> shows archive filter select ("Sessions non archivées"),
        //    select-all button, and row checkboxes on the left of each row.
        click(&mut rt, "session-search-toggle");
        settle(&mut rt);
        assert!(rt.find("session-archive-filter-trigger").is_some());
        assert!(rt.find("session-select-all").is_some());
        assert_eq!(
            super::visible_session_ids(&rt.state),
            vec!["ses_live"],
            "default Active archive filter shows only unarchived sessions"
        );
        let live_cb = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-select-ses_live"))
            .expect("filter bar active must show row selection checkbox");
        let live_btn = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-ses_live"))
            .expect("live session row");
        assert!(
            live_cb.rect[0] < live_btn.rect[0],
            "row checkbox must sit to the left of the row button"
        );

        // 3. Switch archive filter to Archived ("Sessions archivées") -> shows only archived rows,
        //    each carrying its "ARCHIVÉE" pill badge and left checkbox.
        click(&mut rt, "session-archive-filter-trigger");
        settle(&mut rt);
        let archived_opt = rt
            .elements()
            .into_iter()
            .find(|el| el.role == "option" && el.label.as_deref() == Some("Sessions archivées"))
            .expect("Sessions archivées option in archive filter menu");
        rt.pointer_down(
            archived_opt.rect[0] + archived_opt.rect[2] * 0.5,
            archived_opt.rect[1] + archived_opt.rect[3] * 0.5,
        );
        rt.pointer_up(
            archived_opt.rect[0] + archived_opt.rect[2] * 0.5,
            archived_opt.rect[1] + archived_opt.rect[3] * 0.5,
        );
        settle(&mut rt);
        assert_eq!(
            super::visible_session_ids(&rt.state),
            vec!["ses_active_arch", "ses_arch_1", "ses_arch_2"]
        );
        for id in ["ses_active_arch", "ses_arch_1", "ses_arch_2"] {
            assert!(
                rt.find(&format!("session-archived-{id}")).is_some(),
                "archived row {id} must render ARCHIVÉE pill badge"
            );
            assert!(
                rt.find(&format!("session-select-{id}")).is_some(),
                "archived row {id} must render selection checkbox in filter view"
            );
        }

        // 4. Select a checkbox -> shows bulk Delete + Clear actions; Clear empties selection.
        click(&mut rt, "session-select-ses_arch_1");
        settle(&mut rt);
        assert!(rt.find("session-bulk-delete").is_some());
        assert!(rt.find("session-selection-clear").is_some());
        click(&mut rt, "session-selection-clear");
        settle(&mut rt);
        assert!(rt.find("session-bulk-delete").is_none());

        let (x, y) = rt.find("session-select-ses_arch_1").unwrap();
        let (end_x, end_y) = rt.find("session-select-ses_arch_2").unwrap();
        rt.pointer_down(x, y);
        rt.frame(0.02);
        rt.pointer_move(end_x, end_y);
        rt.frame(0.02);
        rt.pointer_up(end_x, end_y);
        settle(&mut rt);
        assert!(super::session_actions::is_selected(&rt.state, "ses_arch_1"));
        assert!(super::session_actions::is_selected(&rt.state, "ses_arch_2"));
        assert!(!super::session_actions::is_selected(
            &rt.state,
            "ses_active_arch"
        ));
        click(&mut rt, "session-selection-clear");

        // 5. Switch archive filter to All ("Toutes les sessions") -> shows both active & archived,
        //    with ARCHIVÉE badge ONLY on archived rows.
        click(&mut rt, "session-archive-filter-trigger");
        settle(&mut rt);
        let all_opt = rt
            .elements()
            .into_iter()
            .find(|el| el.role == "option" && el.label.as_deref() == Some("Toutes les sessions"))
            .expect("Toutes les sessions option in archive filter menu");
        rt.pointer_down(
            all_opt.rect[0] + all_opt.rect[2] * 0.5,
            all_opt.rect[1] + all_opt.rect[3] * 0.5,
        );
        rt.pointer_up(
            all_opt.rect[0] + all_opt.rect[2] * 0.5,
            all_opt.rect[1] + all_opt.rect[3] * 0.5,
        );
        settle(&mut rt);
        assert_eq!(
            super::visible_session_ids(&rt.state),
            vec!["ses_live", "ses_active_arch", "ses_arch_1", "ses_arch_2"]
        );
        assert!(rt.find("session-archived-ses_live").is_none());
        assert!(rt.find("session-archived-ses_arch_1").is_some());

        // Normal browsing hides inactive archived rows. Reopening retains the filter.
        click(&mut rt, "session-search-toggle");
        settle(&mut rt);
        assert_eq!(
            super::visible_session_ids(&rt.state),
            vec!["ses_live", "ses_active_arch"]
        );
        assert!(rt.find("session-archive-filter-trigger").is_none());
        click(&mut rt, "session-search-toggle");
        assert_eq!(
            super::visible_session_ids(&rt.state),
            vec!["ses_live", "ses_active_arch", "ses_arch_1", "ses_arch_2"]
        );
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn interrupted_badge_recovers_from_session_list_and_honors_saved_clear() {
        use crate::files::test_http::{Http, wait};
        use serde_json::json;

        fn french(s: &State, cx: &mut Cx<State>) -> El {
            strings::with_locale("fr", || crate::view(s, cx))
        }

        let mut s = ready_project_state();
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let load_page = |s: &mut State, idle| {
            let (backend, page) = crate::platform::block_on(async {
                let http = Http::new().await;
                let backend = http.backend.clone();
                let target = project.clone();
                let read = tokio::spawn(async move { backend.sessions(&target, None).await });
                let request = http.accept().await;
                assert!(request.header.starts_with(&format!(
                    "GET /workspaces/{}/instance/api/session?",
                    project.id
                )));
                let row = |id, title, outcome, idle| {
                    json!({
                        "id": id, "title": title, "outcome": outcome,
                        "location": {"directory": project.path},
                        "time": {"created": 1, "idle": idle, "updated": 1500}
                    })
                };
                request
                    .reply(
                        200,
                        json!({"data": [
                            row("ses_ok", "Session normale", "succeeded", 300),
                            row("ses_aborted", "Intégration API", "interrupted", idle),
                            row("ses_unseen", "Tidy global", "interrupted", 600),
                        ]}),
                    )
                    .await;
                let page = wait(read).await.expect("session list task");
                (http.backend, page.expect("native session list"))
            });
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.sessions = page.rows;
        };
        load_page(&mut s, 900);

        let mut rt = Runtime::new(s, french, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut rt);

        assert!(
            rt.find("session-status-ses_ok").is_none(),
            "normal session must not show a status badge"
        );
        let badge = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-status-ses_aborted"))
            .expect("BA30 interrupted session must render status badge");
        assert!(
            badge
                .label
                .as_deref()
                .is_some_and(|l| l.contains("INTERROMPU") || l.contains("Interrompu")),
            "BA30 badge must carry French INTERROMPU label: {:?}",
            badge.label
        );
        // Clearing the badge suppresses the same idle boundary and persists it into the
        // workspace snapshot so it stays hidden after a restart/rehydration, while a newer
        // interruption re-shows it.
        click(&mut rt, "session-status-ses_aborted");
        settle(&mut rt);
        assert!(
            rt.find("session-status-ses_aborted").is_none(),
            "BA30 clicking clearable INTERROMPU badge must dismiss it for the current idle boundary"
        );
        let snapshot = rt.state.workspace.as_mut().unwrap().snapshot();
        let encoded = crate::workspace::encode(&snapshot).expect("encode snapshot");
        let decoded = crate::workspace::decode(&encoded).expect("decode snapshot");
        drop(rt);
        let mut s = ready_project_state();
        let mut restored = crate::workspace::Ui::new();
        restored.fixture_hydrate(decoded);
        s.workspace = Some(restored);
        load_page(&mut s, 900);
        let mut rt = Runtime::new(s, french, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut rt);
        assert!(
            rt.find("session-status-ses_aborted").is_none(),
            "a cleared interruption stays hidden on a fresh connection with the same idle boundary"
        );
        assert!(
            rt.find("session-status-ses_unseen").is_some(),
            "an interruption without a saved clear is recovered from the native list alone"
        );
        rt.update(|s, _| load_page(s, 1200));
        settle(&mut rt);
        assert!(
            rt.find("session-status-ses_aborted").is_some(),
            "BA30 a newer interrupted idle boundary must show the INTERROMPU badge again"
        );
    }

    #[test]
    fn ba31_expand_chevron_mounts_only_for_sessions_with_visible_children() {
        let mut s = ready_project_state();
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.client.record_session_children(
            &project.id,
            vec![
                codenomad_client::http::ChildSession {
                    id: "child_visible".into(),
                    title: "Visible subagent".into(),
                    parent_id: "ses_with_child".into(),
                    updated: 200,
                },
                codenomad_client::http::ChildSession {
                    id: "child_archived".into(),
                    title: "Archived subagent".into(),
                    parent_id: "ses_only_archived_child".into(),
                    updated: 150,
                },
                codenomad_client::http::ChildSession {
                    id: "ses_already_listed".into(),
                    title: "Already listed session".into(),
                    parent_id: "ses_only_emitted_child".into(),
                    updated: 180,
                },
            ],
        );
        backend
            .client
            .set_session_archived_flag(&project.id, "child_archived", true);
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.sessions = vec![
                Session {
                    id: "ses_already_listed".into(),
                    title: "Already listed session".into(),
                },
                Session {
                    id: "ses_with_child".into(),
                    title: "Parent with visible child".into(),
                },
                Session {
                    id: "ses_only_archived_child".into(),
                    title: "Parent with only archived child".into(),
                },
                Session {
                    id: "ses_only_emitted_child".into(),
                    title: "Parent whose only child was already emitted".into(),
                },
                Session {
                    id: "ses_leaf".into(),
                    title: "Leaf session".into(),
                },
            ];
        }

        let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut rt);

        assert!(
            rt.find("session-expand-ses_with_child").is_some(),
            "BA31 session with visible child must render expand chevron"
        );
        assert!(
            rt.find("session-expand-ses_only_archived_child").is_none(),
            "BA31 session whose only children are archived must NOT render an expand chevron"
        );
        assert!(
            rt.find("session-expand-ses_only_emitted_child").is_none(),
            "BA31 session whose only children were already emitted must NOT render an expand chevron"
        );
        assert!(
            rt.find("session-expand-ses_leaf").is_none(),
            "BA31 leaf session with no children must NOT render an expand chevron"
        );
    }

    #[test]
    fn ba14_first_click_on_right_half_of_unhovered_row_switches_session_during_redraw() {
        let mut s = ready_project_state();
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.workspace = project.id.clone();
        backend.session = "ses_m12".into();
        workspace::bound(&mut s, &backend);
        s.phase = Phase::Streaming;
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.sessions = vec![
                Session {
                    id: "ses_m12".into(),
                    title: "M#12 · portage vers Rune".into(),
                },
                Session {
                    id: "ses_yolo".into(),
                    title: "YOLO evolution".into(),
                },
            ];
        }

        let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
        settle(&mut rt);

        let yolo_rect_before = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-ses_yolo"))
            .expect("YOLO evolution select button")
            .rect;

        // 1. Real pointer hover over the title area reveals inline actions without shrinking select_btn.
        let title_x = yolo_rect_before[0] + 60.0;
        let click_y = yolo_rect_before[1] + yolo_rect_before[3] * 0.5;
        rt.pointer_move(title_x, click_y);
        rt.frame(0.016);
        let yolo_rect_hovered = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-ses_yolo"))
            .expect("YOLO evolution select button while hovered")
            .rect;
        assert!(
            (yolo_rect_hovered[2] - yolo_rect_before[2]).abs() <= 1.0,
            "BA14 hovering a row must not shrink select button: before={yolo_rect_before:?} hovered={yolo_rect_hovered:?}"
        );

        // Move pointer off the row so inline actions hide again, then click the right half of the
        // unhovered row while hover + active-session redraw arrive between PointerDown and PointerUp:
        // select_btn must NOT shrink out from under the pointer, so the VERY FIRST click switches session!
        rt.pointer_move(10.0, 10.0);
        rt.frame(0.016);
        let click_x = yolo_rect_before[0] + yolo_rect_before[2] - 24.0;
        rt.pointer_down(click_x, click_y);
        rt.pointer_move(click_x, click_y);
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.focused_session_row = Some("ses_yolo".into());
            }
        });
        rt.frame(0.016);
        let yolo_rect_during = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("session-ses_yolo"))
            .expect("YOLO evolution select button while actions revealed")
            .rect;
        assert!(
            (yolo_rect_during[2] - yolo_rect_before[2]).abs() <= 1.0,
            "BA14 revealing inline actions must not shrink select button under pointer: before={yolo_rect_before:?} during={yolo_rect_during:?}"
        );
        rt.pointer_up(click_x, click_y);
        settle(&mut rt);

        let switched = rt.state.screen.launcher().is_some_and(|l| l.pending)
            || workspace::active_session(&rt.state) == Some("ses_yolo");
        assert!(
            switched,
            "BA14 first click on right half of unhovered row must immediately trigger session switch"
        );
    }

    #[test]
    fn inactive_session_rows_display_permission_input_descendant_and_retrying_countdown_pills() {
        let mut s = ready_project_state();
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.workspace = project.id.clone();
        backend.session = "ses_active".into();
        backend.client.record_session_children(
            &project.id,
            vec![codenomad_client::http::ChildSession {
                id: "ses_child_perm".into(),
                title: "Child awaiting permission".into(),
                parent_id: "ses_parent".into(),
                updated: 500,
            }],
        );
        workspace::bound(&mut s, &backend);
        s.phase = Phase::Ready;
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.sessions = vec![
                Session {
                    id: "ses_active".into(),
                    title: "Active conversation".into(),
                },
                Session {
                    id: "ses_perm".into(),
                    title: "Waiting on permission".into(),
                },
                Session {
                    id: "ses_form".into(),
                    title: "Waiting on input".into(),
                },
                Session {
                    id: "ses_retry".into(),
                    title: "Retrying conversation".into(),
                },
                Session {
                    id: "ses_parent".into(),
                    title: "Parent with waiting child".into(),
                },
            ];
        }

        // Seed inactive session statuses (permission, input, retrying countdown, descendant permission).
        workspace::fixture_session_marker(
            &mut s,
            "ses_perm",
            None,
            workspace::SessionRowStatus::NeedsPermission,
        );
        workspace::fixture_session_marker(
            &mut s,
            "ses_form",
            None,
            workspace::SessionRowStatus::NeedsInput,
        );
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
        agent.test_apply_forms(vec![crate::agent_api::Form {
            id: "form-perm-session".into(),
            owner: crate::agent_api::FormOwner::OtherSession("ses_perm".into()),
            title: "Question".into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
        }]);
        s.agent = Some(agent);
        workspace::fixture_session_marker(
            &mut s,
            "ses_retry",
            None,
            workspace::SessionRowStatus::Retrying {
                seconds: 12,
                attempt: 2,
                message: "Rate limited".into(),
            },
        );
        workspace::fixture_session_marker(
            &mut s,
            "ses_child_perm",
            Some("ses_parent"),
            workspace::SessionRowStatus::NeedsPermission,
        );

        let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(workspace::poll);
        settle(&mut rt);

        let tree = rt.accessibility_json();
        let node_name = |key: &str| {
            find_node(&tree, key)
                .and_then(|n| n["name"].as_str())
                .unwrap_or_default()
                .to_owned()
        };

        assert_eq!(node_name("session-status-ses_perm"), "Needs Permission");
        assert_eq!(node_name("session-status-ses_form"), "Needs Input");

        let retry_label = node_name("session-status-ses_retry");
        assert!(
            retry_label.starts_with("Retrying in ") && retry_label.ends_with('s'),
            "inactive retrying row must display live countdown label: {retry_label}"
        );

        let expand_node =
            find_node(&tree, "session-expand-ses_parent").expect("collapsed parent expander");
        let expand_name = expand_node["name"].as_str().unwrap_or_default();
        assert!(
            expand_name.contains("1 subsession needs input"),
            "collapsed parent expander must reflect descendant permission badge: {expand_name}"
        );

        // Advance past the 12s retry deadline: countdown drops to base "Retrying" label.
        rt.frame(15.0);
        rt.frame(0.016);
        let expired_tree = rt.accessibility_json();
        let expired_retry = find_node(&expired_tree, "session-status-ses_retry")
            .and_then(|n| n["name"].as_str())
            .unwrap_or_default();
        assert_eq!(
            expired_retry, "Retrying",
            "retrying pill must fall back to base Retrying label once countdown reaches 0s"
        );
    }
}
