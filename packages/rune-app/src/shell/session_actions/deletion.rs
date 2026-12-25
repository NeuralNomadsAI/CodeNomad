//! A confirmed deletion until OpenCode's word on it. The conversation is in no list of the project
//! it was confirmed in, the shown one is left at once, and nothing is erased before the answer, so
//! a refusal only has to forget the deletion here.
use super::{DeleteOutcome, actions::apply_deleted_session};
use crate::{
    State,
    backend::Backend,
    catalog::Project,
    launcher, platform,
    shell::notifications::{self, Category},
    strings::{locale, t},
    workspace::{self, ProjectScope},
};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    session_actions::{DeleteRefused, is_unauthorized},
};
use rune::Tx;
use rune_theme_codenomad::catalogue;
use std::{collections::HashSet, time::Duration};

/// Unrelated conversations of a bulk deletion deleted at once: a browser holds six connections to
/// one host.
const LANES: usize = 3;
/// A conversation nobody can tell about is read again this far apart, doubling up to `LAST_ASK`.
const FIRST_ASK: Duration = Duration::from_secs(3);
const LAST_ASK: Duration = Duration::from_secs(30);

/// One confirmed deletion.
pub(super) struct Deletion {
    pub(super) id: String,
    /// The conversation and the sub-conversations it takes along.
    pub(super) hidden: Vec<String>,
    /// The server and project it was confirmed in. Another project's lists never read it.
    pub(super) owner: ProjectScope,
    pub(super) project: Project,
    pub(super) backend: Backend,
    pub(super) title: String,
    pub(super) batch: Option<Batch>,
    /// The directory, title and archived state a bulk deletion was confirmed on.
    pub(super) confirmed: Option<(String, String, bool)>,
    pub(super) stage: Stage,
}

/// A bulk deletion, and inside it the selected conversation heading one family.
#[derive(Clone, PartialEq)]
pub(super) struct Batch {
    pub(super) number: u64,
    pub(super) family: String,
}

pub(super) enum Stage {
    /// Behind a deletion of its family, or waiting for a lane.
    Waiting,
    /// The DELETE is out.
    Sent(Receiver<DeleteOutcome>),
    /// No answer to be had: the conversation is read again, this long after the last try.
    Asking(Receiver<DeleteOutcome>, Duration),
    /// OpenCode says it is deleted; what it left here is still to erase.
    Gone,
}

impl State {
    /// Whether this conversation of the shown project, or one above it, is being deleted. Every
    /// list leaves it out.
    pub(crate) fn being_deleted(&self, id: &str) -> bool {
        let deletions = &self.session_actions.deletions;
        if deletions.is_empty() {
            return false;
        }
        let Some((l, scope)) = self.screen.launcher().and_then(|l| Some((l, scope_of(l)?))) else {
            return false;
        };
        let mine = || deletions.iter().filter(|d| d.owner.same_scope(&scope));
        if mine().any(|d| d.hidden.iter().any(|hidden| hidden == id)) {
            return true;
        }
        // A sub-conversation that appears after the confirmation goes with its parent.
        let family = l.connection.as_ref().zip(l.project.as_ref());
        let mut seen = HashSet::new();
        let mut current = id.to_owned();
        while seen.insert(current.clone()) {
            if mine().any(|d| d.id == current) {
                return true;
            }
            let Some(parent) = family.and_then(|(b, p)| b.session_parent_id(p, &current)) else {
                break;
            };
            current = parent;
        }
        false
    }
}

/// The server and project the launcher shows.
pub(super) fn scope_of(l: &launcher::Launcher) -> Option<ProjectScope> {
    let folder = l.project.as_ref()?.path.clone();
    Some(ProjectScope::of(l.backend_scope(), folder))
}

fn shown(s: &State, owner: &ProjectScope) -> bool {
    s.screen
        .launcher()
        .and_then(scope_of)
        .is_some_and(|scope| scope.same_scope(owner))
}

pub(super) fn any_shown(s: &State) -> bool {
    s.session_actions
        .deletions
        .iter()
        .any(|d| shown(s, &d.owner))
}

/// Moves a deletion to the connection that serves its project now: the shown one, else its tab's.
fn reconnect(s: &State, deletion: &mut Deletion) {
    let now = if shown(s, &deletion.owner) {
        super::active_scope(s).map(|(backend, project, _)| (backend, project))
    } else {
        workspace::project_binding(s, &deletion.owner).flatten()
    };
    if let Some((backend, project)) = now {
        deletion.backend = backend;
        deletion.project = project;
    }
}

/// Sends what may go. In a bulk deletion a family goes one conversation at a time,
/// sub-conversations first, and `LANES` families at once.
pub(super) fn start(s: &mut State) {
    let mut at = 0;
    while at < s.session_actions.deletions.len() {
        let all = &s.session_actions.deletions;
        let next = &all[at];
        let held = !matches!(next.stage, Stage::Waiting)
            || next.batch.as_ref().is_some_and(|batch| {
                let behind = all[..at].iter().any(|d| d.batch.as_ref() == Some(batch));
                let sent = all.iter().filter(|d| {
                    matches!(d.stage, Stage::Sent(_))
                        && d.batch.as_ref().is_some_and(|b| b.number == batch.number)
                });
                behind || sent.count() >= LANES
            });
        if held {
            at += 1;
            continue;
        }
        let mut next = s.session_actions.deletions.remove(at);
        reconnect(s, &mut next);
        if abandoned(s, &next) {
            // Not sent, nor is what waited behind it: their rows come back without a word.
            if let Some(batch) = &next.batch {
                s.session_actions
                    .deletions
                    .retain(|d| d.batch.as_ref() != Some(batch));
            }
            if shown(s, &next.owner) {
                workspace::schedule_catalogue_refresh(s);
            }
            continue;
        }
        let (done, outcome) = bounded(1);
        next.stage = Stage::Sent(outcome);
        let (backend, project) = (next.backend.clone(), next.project.clone());
        let (id, confirmed) = (next.id.clone(), next.confirmed.clone());
        let wake = s.wake.clone();
        platform::spawn(async move {
            let _ = done
                .send(delete(&backend, &project, &id, confirmed).await)
                .await;
            wake();
        });
        s.session_actions.deletions.insert(at, next);
        at += 1;
    }
}

/// Settles what came back, sends what waited for it and reports what failed.
pub(super) fn poll(s: &mut State, tx: &mut Tx, unauthorized: &mut Option<Backend>) -> bool {
    let mut changed = false;
    let mut kept = Vec::new();
    // Families and whole batches that send nothing more.
    let mut stopped = Vec::new();
    let mut signed_out = Vec::new();
    let mut failed = Vec::new();
    let mut read_list = false;
    for mut deletion in std::mem::take(&mut s.session_actions.deletions) {
        let received = match &deletion.stage {
            Stage::Sent(outcome) | Stage::Asking(outcome, _) => Some(outcome.try_recv()),
            Stage::Waiting | Stage::Gone => None,
        };
        let outcome = match received {
            Some(Ok(outcome)) => outcome,
            Some(Err(TryRecvError::Closed)) => DeleteOutcome::Failed,
            Some(Err(TryRecvError::Empty)) | None => {
                kept.push(deletion);
                continue;
            }
        };
        changed = true;
        match outcome {
            DeleteOutcome::Deleted => {
                deletion.stage = Stage::Gone;
                kept.push(deletion);
            }
            DeleteOutcome::Unknown => {
                reconnect(s, &mut deletion);
                if abandoned(s, &deletion) {
                    // Forgotten without a word: the next list read tells.
                    read_list |= shown(s, &deletion.owner);
                    stopped.extend(deletion.batch);
                } else {
                    ask_again(s, &mut deletion);
                    kept.push(deletion);
                }
            }
            DeleteOutcome::Unauthorized => {
                signed_out.extend(deletion.batch.map(|b| b.number));
                unauthorized.get_or_insert(deletion.backend);
            }
            DeleteOutcome::Failed => {
                read_list |= shown(s, &deletion.owner);
                match deletion.batch {
                    Some(batch) => {
                        *s.session_actions
                            .batch_failures
                            .entry(batch.number)
                            .or_default() += 1;
                        stopped.push(batch);
                    }
                    None => failed.push(deletion.title),
                }
            }
        }
    }
    // What waited behind a deletion that did not happen is not sent: its row comes back.
    kept.retain(|d| {
        !matches!(d.stage, Stage::Waiting)
            || d.batch
                .as_ref()
                .is_none_or(|b| !stopped.contains(b) && !signed_out.contains(&b.number))
    });
    s.session_actions.deletions = kept;
    while let Some(at) = s
        .session_actions
        .deletions
        .iter()
        .position(|d| matches!(d.stage, Stage::Gone))
    {
        let mut gone = s.session_actions.deletions.remove(at);
        reconnect(s, &mut gone);
        if shown(s, &gone.owner) {
            apply_deleted_session(
                s,
                &gone.backend,
                &gone.project.id,
                &gone.id,
                gone.hidden,
                tx,
            );
        } else {
            forget_elsewhere(s, gone);
        }
    }
    start(s);
    if read_list {
        // The list read settles what a failure leaves open.
        workspace::schedule_catalogue_refresh(s);
    }
    if s.session_actions.delete_refresh_pending && !any_shown(s) {
        s.session_actions.delete_refresh_pending = false;
        if let Some(l) = s.screen.launcher_mut() {
            l.search_results.invalidate();
        }
        workspace::schedule_catalogue_refresh(s);
    }
    for title in failed {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            Some(title).filter(|title| !title.is_empty()),
            t("sessionList.delete.error"),
            true,
        );
    }
    report_batches(s);
    changed
}

/// One notice for a bulk deletion, once all of its own deletions have ended.
fn report_batches(s: &mut State) {
    let actions = &mut s.session_actions;
    let mut ended = Vec::new();
    actions.batch_failures.retain(|number, failed| {
        let under_way = actions
            .deletions
            .iter()
            .any(|d| d.batch.as_ref().is_some_and(|b| b.number == *number));
        if !under_way {
            ended.push(*failed);
        }
        under_way
    });
    for failed in ended {
        let count = failed.to_string();
        let message = catalogue::format(
            locale(),
            if failed == 1 {
                "sessionList.bulkDelete.error.one"
            } else {
                "sessionList.bulkDelete.error.other"
            },
            &[("count", &count)],
        );
        notifications::emit_outcome(s, Category::Sessions, None, message, true);
    }
}

/// A deletion confirmed in a project that is not shown: what it left there is erased, and no
/// list, focus or jump of the shown one moves.
fn forget_elsewhere(s: &mut State, deletion: Deletion) {
    let Deletion {
        hidden,
        owner,
        project,
        backend,
        ..
    } = deletion;
    for id in &hidden {
        s.session_snapshots.remove_session(&project.id, id);
        s.saved_form_drafts.remove_session(&project.id, id);
        backend.client.remove_session_archived_flag(&project.id, id);
        backend.client.remove_session_node(&project.id, id);
    }
    let key = (backend.base.clone(), project.id);
    if let Some(saved) = s.session_actions.expanded_by_project.get_mut(&key) {
        saved.expanded.retain(|id| !hidden.contains(id));
    }
    workspace::forget_deleted_in(s, &owner, &hidden, &(&backend).into());
}

/// The row after `root` which stays, else the one before.
pub(super) fn neighbor<'a>(
    visible: &'a [String],
    root: &str,
    stays: impl Fn(&str) -> bool,
) -> Option<&'a String> {
    let at = visible.iter().position(|id| id == root)?;
    visible[at + 1..]
        .iter()
        .chain(visible[..at].iter().rev())
        .find(|id| stays(id))
}

/// Takes the screen, else the focus, off what is going away: to the row after `root` in `visible`
/// (the list as it stood with `root` in it), else the one before, else any other.
pub(super) fn leave(
    s: &mut State,
    root: &str,
    visible: &[String],
    gone: &HashSet<&str>,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    let stays = |id: &str| !gone.contains(id) && !s.being_deleted(id);
    let neighbor = neighbor(visible, root, stays)
        .or_else(|| visible.iter().find(|id| stays(id)))
        .cloned()
        .or_else(|| {
            let l = s.screen.launcher()?;
            let mut rows = l.sessions.iter().chain(&l.linked.rows);
            rows.find(|r| stays(&r.id)).map(|r| r.id.clone())
        });
    let left = workspace::active_session(s)
        .filter(|id| !stays(id))
        .map(str::to_owned);
    // The conversation being opened is going away too.
    let dropped = s
        .screen
        .launcher()
        .and_then(launcher::Launcher::opening)
        .is_some_and(|id| !stays(id));
    if dropped {
        launcher::cancel_opening(s, tx);
    }
    if left.is_none() && !dropped {
        if let Some(target) = neighbor {
            tx.return_focus(format!("session-{target}"), tx.focus_visible());
        } else if let Some(target) = return_focus
            && crate::shell::sidebar::parse_row_focus_id(&target)
                .is_none_or(|id| !gone.contains(id) && !s.being_deleted(id))
        {
            tx.return_focus(target, tx.focus_visible());
        }
        return;
    }
    // Already on the way to a conversation that stays.
    if s.screen
        .launcher()
        .is_some_and(launcher::Launcher::has_pending_selection)
    {
        return;
    }
    let switched = if let Some(next) = neighbor {
        launcher::choose(s, next.clone(), tx);
        let mut switched = s.screen.launcher().is_some_and(|l| l.pending);
        if !switched && let Some(left) = &left {
            detach(s, left);
            if s.screen.launcher().is_some_and(|l| !l.pending) {
                launcher::choose(s, next, tx);
                switched = s.screen.launcher().is_some_and(|l| l.pending);
            }
        }
        switched
    } else {
        left.is_some() && launcher::close_session(s, tx)
    };
    if let Some(left) = left
        && !switched
        && workspace::active_session(s) == Some(left.as_str())
    {
        detach(s, &left);
    }
}

fn detach(s: &mut State, session_id: &str) {
    let _ = workspace::unselect_session(s, session_id);
    s.notifications.supersede_navigation();
    crate::timeline::search::close(s);
    s.attachments.cancel();
    s.composer.picker.reset();
    s.composer.device.cancel();
    s.commands = None;
    s.incoming = None;
    s.reader = None;
    s.agent = None;
    s.attachments = Default::default();
    s.composer = Default::default();
    s.transcript_display.messages = Default::default();
    s.transcript_display.pictures.unbind();
    s.transcript_display.usage_family = Default::default();
    s.status_permissions.detach();
    s.status_services.attach(None);
    s.panel_scripts.bind(None);
    s.status_usage.invalidate();
    s.history_detached = false;
    s.stream_offline = false;
    s.messages.clear();
    s.chat_title.clear();
    s.draft = rune::edit::TextEdit::new("");
    s.phase = crate::Phase::Ready;
    s.show_launcher();
    if let Some(files) = &mut s.files {
        files.close_reader();
        files.online(false);
    }
    s.input_scope = std::rc::Rc::new(());
}

async fn delete(
    backend: &Backend,
    project: &Project,
    id: &str,
    confirmed: Option<(String, String, bool)>,
) -> DeleteOutcome {
    let sent = match &confirmed {
        Some((directory, title, archived)) => {
            backend
                .delete_matching_session(project, id, directory, title, *archived)
                .await
        }
        None => backend.delete_session(project, id).await,
    };
    match sent {
        Ok(()) => DeleteOutcome::Deleted,
        Err(err) if is_unauthorized(err.as_ref()) => DeleteOutcome::Unauthorized,
        Err(err) if err.is::<DeleteRefused>() => DeleteOutcome::Failed,
        // A lost or unclear answer: the conversation itself tells.
        Err(_) => ask(backend, project, id).await,
    }
}

async fn ask(backend: &Backend, project: &Project, id: &str) -> DeleteOutcome {
    match backend.session_is_gone(project, id).await {
        Ok(true) => DeleteOutcome::Deleted,
        Ok(false) => DeleteOutcome::Failed,
        Err(err) if is_unauthorized(err.as_ref()) => DeleteOutcome::Unauthorized,
        Err(_) => DeleteOutcome::Unknown,
    }
}

fn ask_again(s: &State, deletion: &mut Deletion) {
    let delay = match deletion.stage {
        Stage::Asking(_, last) => (last * 2).min(LAST_ASK),
        _ => FIRST_ASK,
    };
    let (done, outcome) = bounded(1);
    deletion.stage = Stage::Asking(outcome, delay);
    let (backend, project, id) = (
        deletion.backend.clone(),
        deletion.project.clone(),
        deletion.id.clone(),
    );
    let wake = s.wake.clone();
    platform::spawn(async move {
        codenomad_client::runtime::sleep(delay).await;
        let _ = done.send(ask(&backend, &project, &id).await).await;
        wake();
    });
}

/// Nothing will tell any more: the project is closed, or another server answers at its address.
/// A revoked attestation only lasts until the server is checked again, so it abandons nothing.
fn abandoned(s: &State, deletion: &Deletion) -> bool {
    !shown(s, &deletion.owner) && workspace::project_binding(s, &deletion.owner).is_none()
        || deletion.backend.client.server_identity_mismatch()
}
