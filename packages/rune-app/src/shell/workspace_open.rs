use crate::{
    State,
    platform::workspace_open::{self, LocalPathKeep, LocalPathResult, WorkspaceTarget},
    shell::{notifications, shortcuts},
    strings::locale,
    workspace,
};
use codenomad_client::{Receiver, Sender, bounded};
use rune_theme_codenomad::catalogue;
use std::sync::Arc;

struct LocalPathFallback {
    backend: crate::backend::Backend,
    directory: String,
    path: String,
    line_target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
}

struct PendingFallback {
    target: LocalPathFallback,
    reader_before: Option<(String, String)>,
    web_preview_before: bool,
}

struct LocalPathOutcome {
    generation: u64,
    seq: u64,
    path: String,
    language: String,
    result: Result<LocalPathResult, String>,
    fallback: Option<PendingFallback>,
}

#[cfg(test)]
type LocalOpenHook = Box<dyn FnMut(&str, LocalPathKeep) -> Option<Result<LocalPathResult, String>>>;

#[cfg(test)]
struct HeldLocalOpen {
    generation: u64,
    seq: u64,
    path: String,
    language: String,
    fallback: Option<PendingFallback>,
}

pub(crate) struct Host {
    owner: Arc<()>,
    generation: u64,
    local_open_seq: u64,
    out: Sender<(u64, Option<String>, String)>,
    incoming: Receiver<(u64, Option<String>, String)>,
    local_out: Sender<LocalPathOutcome>,
    local_incoming: Receiver<LocalPathOutcome>,
    copy_out: Sender<(bool, String)>,
    copy_incoming: Receiver<(bool, String)>,
    #[cfg(test)]
    local_open_hook: Option<LocalOpenHook>,
    #[cfg(test)]
    held_local_open: Option<HeldLocalOpen>,
}

impl Default for Host {
    fn default() -> Self {
        let (out, incoming) = bounded(8);
        let (local_out, local_incoming) = bounded(16);
        let (copy_out, copy_incoming) = bounded(8);
        Self {
            owner: Arc::new(()),
            generation: 0,
            local_open_seq: 0,
            out,
            incoming,
            local_out,
            local_incoming,
            copy_out,
            copy_incoming,
            #[cfg(test)]
            local_open_hook: None,
            #[cfg(test)]
            held_local_open: None,
        }
    }
}

impl Host {
    pub(crate) const fn open_local_path_fn(
        &self,
    ) -> fn(
        &mut State,
        String,
        LocalPathKeep,
        Option<(
            crate::backend::Backend,
            String,
            String,
            Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
        )>,
    ) {
        open_local_path
    }

    pub(crate) fn can_open_worktree(&self, s: &State) -> bool {
        local_project_backend(s).is_some()
    }

    pub(crate) fn copy_path(&self, path: &str, wake: &codenomad_client::Wake, tx: &mut rune::Tx) {
        workspace_open::copy_path(
            path,
            self.copy_out.clone(),
            wake.clone(),
            |copied, message| (copied, message),
            tx,
        );
    }

    pub(crate) fn cancel(&mut self) {
        self.owner = Arc::new(());
        self.generation = self.generation.wrapping_add(1);
        while self.incoming.try_recv().is_ok() {}
        while self.local_incoming.try_recv().is_ok() {}
        let (copy_out, copy_incoming) = bounded(8);
        self.copy_out = copy_out;
        self.copy_incoming = copy_incoming;
    }
}

fn current_reader_target(s: &State) -> Option<(String, String)> {
    s.files.as_ref().and_then(|ui| {
        ui.reader
            .target()
            .map(|target| (target.directory.clone(), target.path.clone()))
    })
}

pub(crate) fn available() -> bool {
    workspace_open::AVAILABLE
}

fn local_project_backend(
    s: &State,
) -> Option<(crate::backend::Backend, codenomad_client::catalog::Project)> {
    if !available() || !shortcuts::has_project(s) {
        return None;
    }
    let (backend, project) = s.screen.launcher().and_then(|l| {
        if !l.local_connection() || l.authentication_required {
            return None;
        }
        Some((l.connection.clone()?, l.project.clone()?))
    })?;
    if s.workspace.is_some()
        && workspace::active_workspace(s).is_none_or(|(_, saved)| saved.backend_id.is_some())
    {
        return None;
    }
    Some((backend, project))
}

pub(crate) fn can_open(s: &State) -> bool {
    let Some((_, project)) = local_project_backend(s) else {
        return false;
    };
    crate::git::conversation_checkout(s, &project.id, &project.path).is_some()
}

pub(crate) fn open(s: &mut State, target: WorkspaceTarget) -> bool {
    let Some((mut backend, project)) = local_project_backend(s) else {
        return false;
    };
    let Some((slug, expected_dir)) =
        crate::git::conversation_checkout(s, &project.id, &project.path)
    else {
        return false;
    };
    backend.workspace = project.id.clone();
    let owner = Arc::downgrade(&s.workspace_open.owner);
    let generation = s.workspace_open.generation;
    let out = s.workspace_open.out.clone();
    let wake = s.wake.clone();
    let language = locale().to_owned();
    crate::platform::spawn(async move {
        if let Err(error) =
            workspace_open::open_workspace(backend, slug, expected_dir, target, owner.clone()).await
        {
            if owner.strong_count() == 0 {
                return;
            }
            let title = catalogue::format(&language, "commands.openWorkspace.failed.title", &[]);
            let message = error.localized(&language);
            if out.try_send((generation, Some(title), message)).is_ok() {
                wake();
            }
        }
    });
    true
}

pub(crate) fn open_worktree_folder(s: &mut State, slug: String, expected_dir: String) -> bool {
    if slug.trim().is_empty() || expected_dir.trim().is_empty() {
        return false;
    }
    let Some((mut backend, project)) = local_project_backend(s) else {
        return false;
    };
    backend.workspace = project.id.clone();
    let owner = Arc::downgrade(&s.workspace_open.owner);
    let generation = s.workspace_open.generation;
    let out = s.workspace_open.out.clone();
    let wake = s.wake.clone();
    let language = locale().to_owned();
    crate::platform::spawn(async move {
        if workspace_open::open_workspace(
            backend,
            slug,
            Some(expected_dir),
            WorkspaceTarget::Folder,
            owner.clone(),
        )
        .await
        .is_err()
        {
            if owner.strong_count() == 0 {
                return;
            }
            let message = catalogue::format(
                &language,
                "instanceShell.worktree.openInFileManager.error",
                &[],
            );
            if out.try_send((generation, None, message)).is_ok() {
                wake();
            }
        }
    });
    true
}

fn open_local_path(
    s: &mut State,
    path: String,
    keep: LocalPathKeep,
    fallback: Option<(
        crate::backend::Backend,
        String,
        String,
        Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
    )>,
) {
    s.workspace_open.local_open_seq = s.workspace_open.local_open_seq.wrapping_add(1);
    let seq = s.workspace_open.local_open_seq;
    let generation = s.workspace_open.generation;
    let language = locale().to_owned();
    let pending_fallback =
        fallback.map(|(backend, directory, path, line_target)| PendingFallback {
            target: LocalPathFallback {
                backend,
                directory,
                path,
                line_target,
            },
            reader_before: current_reader_target(s),
            web_preview_before: crate::preview::is_showing_for_active_session(s),
        });

    #[cfg(test)]
    if let Some(mut hook) = s.workspace_open.local_open_hook.take() {
        let immediate = hook(&path, keep);
        s.workspace_open.local_open_hook = Some(hook);
        match immediate {
            Some(result) => {
                if s.workspace_open
                    .local_out
                    .try_send(LocalPathOutcome {
                        generation,
                        seq,
                        path,
                        language,
                        result,
                        fallback: pending_fallback,
                    })
                    .is_ok()
                {
                    (s.wake)();
                }
            }
            None => {
                s.workspace_open.held_local_open = Some(HeldLocalOpen {
                    generation,
                    seq,
                    path,
                    language,
                    fallback: pending_fallback,
                });
            }
        }
        return;
    }

    let owner = Arc::downgrade(&s.workspace_open.owner);
    let out = s.workspace_open.local_out.clone();
    let wake = s.wake.clone();
    crate::platform::spawn(async move {
        let result = workspace_open::open_local_path(path.clone(), keep, owner.clone()).await;
        if owner.strong_count() == 0 {
            return;
        }
        if out
            .try_send(LocalPathOutcome {
                generation,
                seq,
                path,
                language,
                result,
                fallback: pending_fallback,
            })
            .is_ok()
        {
            wake();
        }
    });
}

pub(crate) fn poll(s: &mut State) -> bool {
    let mut changed = false;
    let current = s.workspace_open.generation;
    while let Ok((generation, title, message)) = s.workspace_open.incoming.try_recv() {
        if generation != current {
            continue;
        }
        notifications::emit_outcome(s, notifications::Category::Files, title, message, true);
        changed = true;
    }
    let mut local_outcomes = Vec::new();
    while let Ok(outcome) = s.workspace_open.local_incoming.try_recv() {
        if outcome.generation == current {
            local_outcomes.push(outcome);
        }
    }
    for outcome in local_outcomes {
        match outcome.result {
            Ok(LocalPathResult::Opened) => {}
            Ok(LocalPathResult::Kept) => {
                if let Some(pending) = outcome.fallback {
                    let reader_unchanged = current_reader_target(s) == pending.reader_before;
                    let web_opened_meanwhile = !pending.web_preview_before
                        && crate::preview::is_showing_for_active_session(s);
                    if outcome.seq == s.workspace_open.local_open_seq
                        && reader_unchanged
                        && !web_opened_meanwhile
                    {
                        changed |= crate::files::open_session_path_at(
                            s,
                            &pending.target.backend,
                            pending.target.directory,
                            pending.target.path,
                            pending.target.line_target,
                        );
                    }
                } else {
                    let shown = crate::chat::links::display_path(&outcome.path);
                    let message = catalogue::format(
                        &outcome.language,
                        "markdown.link.openMissing",
                        &[("path", &shown)],
                    );
                    notifications::emit_outcome(
                        s,
                        notifications::Category::Files,
                        None,
                        message,
                        true,
                    );
                    changed = true;
                }
            }
            Ok(LocalPathResult::Missing) => {
                let shown = crate::chat::links::display_path(&outcome.path);
                let message = catalogue::format(
                    &outcome.language,
                    "markdown.link.openMissing",
                    &[("path", &shown)],
                );
                notifications::emit_outcome(s, notifications::Category::Files, None, message, true);
                changed = true;
            }
            Err(detail) => {
                let message = catalogue::format(
                    &outcome.language,
                    "instanceShell.filesShell.toast.openError",
                    &[("message", &detail)],
                );
                notifications::emit_outcome(s, notifications::Category::Files, None, message, true);
                changed = true;
            }
        }
    }
    while let Ok((copied, message)) = s.workspace_open.copy_incoming.try_recv() {
        notifications::emit_outcome(s, notifications::Category::Copy, None, message, !copied);
        changed = true;
    }
    changed
}

#[cfg(test)]
pub(crate) fn set_local_open_hook_for_test(
    s: &mut State,
    hook: impl FnMut(&str, LocalPathKeep) -> Option<Result<LocalPathResult, String>> + 'static,
) {
    s.workspace_open.local_open_hook = Some(Box::new(hook));
}

#[cfg(test)]
pub(crate) fn release_held_local_open_for_test(
    s: &mut State,
    result: Result<LocalPathResult, String>,
) {
    if let Some(held) = s.workspace_open.held_local_open.take() {
        let _ = s.workspace_open.local_out.try_send(LocalPathOutcome {
            generation: held.generation,
            seq: held.seq,
            path: held.path,
            language: held.language,
            result,
            fallback: held.fallback,
        });
    }
}

#[cfg(test)]
pub(crate) fn inject_error_for_test(
    s: &State,
    generation: u64,
    title: impl Into<String>,
    message: impl Into<String>,
) {
    let _ = s
        .workspace_open
        .out
        .try_send((generation, Some(title.into()), message.into()));
}

#[cfg(test)]
pub(crate) fn generation_for_test(s: &State) -> u64 {
    s.workspace_open.generation
}
