//! A confirmed deletion until OpenCode's word on it: the conversation is in no list, the shown one
//! is left at once, and nothing is erased, so a refusal only has to forget it here.
use super::DeleteOutcome;
use crate::{State, backend::Backend, catalog::Project, launcher, platform, workspace};
use codenomad_client::{Receiver, Sender, Wake, bounded, session_actions::is_unauthorized};
use rune::Tx;
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Unrelated conversations deleted at once: a browser holds six connections to one host.
const LANES: usize = 3;
const ASK_AGAIN: Duration = Duration::from_secs(3);

/// One deletion under way, as `poll` follows it.
pub(super) struct Write {
    pub(super) id: String,
    pub(super) project: Project,
    pub(super) title: String,
    pub(super) bulk: bool,
    pub(super) backend: Backend,
    pub(super) outcome: Receiver<DeleteOutcome>,
}

/// One deletion to send.
pub(super) struct Request {
    pub(super) id: String,
    /// The directory, title and archived state a bulk deletion was confirmed on.
    pub(super) confirmed: Option<(String, String, bool)>,
    pub(super) done: Sender<DeleteOutcome>,
}

impl State {
    /// Whether this conversation, or one above it, is being deleted. Every list leaves it out.
    pub(crate) fn being_deleted(&self, id: &str) -> bool {
        let actions = &self.session_actions;
        if actions.deleting.is_empty() {
            return false;
        }
        if actions
            .deleting_subtrees
            .values()
            .any(|ids| ids.iter().any(|hidden| hidden == id))
        {
            return true;
        }
        // A sub-conversation that appears after the confirmation goes with its parent.
        let family = self
            .screen
            .launcher()
            .and_then(|l| l.connection.as_ref().zip(l.project.as_ref()));
        let mut seen = HashSet::new();
        let mut current = id.to_owned();
        while seen.insert(current.clone()) {
            if actions.deleting.contains(&current) {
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
    let neighbor = visible
        .iter()
        .position(|id| id == root)
        .and_then(|at| {
            visible[at + 1..]
                .iter()
                .chain(visible[..at].iter().rev())
                .find(|id| stays(id))
        })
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
    if let Some(left) = left {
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
            if !switched {
                detach(s, &left);
                if s.screen.launcher().is_some_and(|l| !l.pending) {
                    launcher::choose(s, next, tx);
                    switched = s.screen.launcher().is_some_and(|l| l.pending);
                }
            }
            switched
        } else {
            launcher::close_session(s, tx)
        };
        if !switched && workspace::active_session(s) == Some(left.as_str()) {
            detach(s, &left);
        }
    } else if let Some(target) = neighbor {
        tx.return_focus(format!("session-{target}"), tx.focus_visible());
    } else if let Some(target) = return_focus
        && crate::shell::sidebar::parse_row_focus_id(&target)
            .is_none_or(|id| !gone.contains(id) && !s.being_deleted(id))
    {
        tx.return_focus(target, tx.focus_visible());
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

/// Sends the families side by side. Inside one, in order (sub-conversations first), and what
/// follows a deletion that did not happen is not sent.
pub(super) fn send(backend: Backend, project: Project, families: Vec<Vec<Request>>, wake: Wake) {
    let lanes = families.len().min(LANES);
    let queue = Arc::new(Mutex::new(VecDeque::from(families)));
    let signed_out = Arc::new(AtomicBool::new(false));
    for _ in 0..lanes {
        let (backend, project, wake) = (backend.clone(), project.clone(), wake.clone());
        let (queue, signed_out) = (queue.clone(), signed_out.clone());
        platform::spawn(async move {
            loop {
                let Some(family) = queue.lock().unwrap().pop_front() else {
                    break;
                };
                let mut stopped = false;
                for request in family {
                    let outcome = if stopped || signed_out.load(Ordering::Relaxed) {
                        DeleteOutcome::Aborted
                    } else {
                        delete(&backend, &project, &request).await
                    };
                    stopped |= !matches!(outcome, DeleteOutcome::Deleted);
                    if matches!(outcome, DeleteOutcome::Unauthorized) {
                        signed_out.store(true, Ordering::Relaxed);
                    }
                    let _ = request.done.send(outcome).await;
                    wake();
                }
            }
        });
    }
}

async fn delete(backend: &Backend, project: &Project, request: &Request) -> DeleteOutcome {
    let id = &request.id;
    let sent = match &request.confirmed {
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
        // A refusal and a lost answer look alike from here: the conversation itself tells.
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

/// The server or OpenCode is lost: the conversation is read again, over the current connection
/// when it serves the same project, until one of them answers.
pub(super) fn ask_again(s: &State, write: &mut Write) {
    if let Some((backend, project, _)) = super::active_scope(s)
        && project.id == write.project.id
    {
        write.backend = backend;
    }
    let (done, outcome) = bounded(1);
    write.outcome = outcome;
    let (backend, project, id) = (
        write.backend.clone(),
        write.project.clone(),
        write.id.clone(),
    );
    let wake = s.wake.clone();
    platform::spawn(async move {
        codenomad_client::runtime::sleep(ASK_AGAIN).await;
        let _ = done.send(ask(&backend, &project, &id).await).await;
        wake();
    });
}
