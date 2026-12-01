use crate::{
    State,
    platform::workspace_open::{self, WorkspaceTarget},
    shell::{notifications, shortcuts},
    strings::locale,
    workspace,
};
use codenomad_client::{Receiver, Sender, bounded};
use rune_theme_codenomad::catalogue;
use std::sync::Arc;

pub(crate) struct Host {
    owner: Arc<()>,
    generation: u64,
    out: Sender<(u64, Option<String>, String)>,
    incoming: Receiver<(u64, Option<String>, String)>,
    copy_out: Sender<(notifications::Category, bool, String)>,
    copy_incoming: Receiver<(notifications::Category, bool, String)>,
}

impl Default for Host {
    fn default() -> Self {
        let (out, incoming) = bounded(8);
        let (copy_out, copy_incoming) = bounded(8);
        Self {
            owner: Arc::new(()),
            generation: 0,
            out,
            incoming,
            copy_out,
            copy_incoming,
        }
    }
}

impl Host {
    pub(crate) fn cancel(&mut self) {
        self.owner = Arc::new(());
        self.generation = self.generation.wrapping_add(1);
        while self.incoming.try_recv().is_ok() {}
        let (copy_out, copy_incoming) = bounded(8);
        self.copy_out = copy_out;
        self.copy_incoming = copy_incoming;
    }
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

pub(crate) fn can_open_worktree(s: &State) -> bool {
    local_project_backend(s).is_some()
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

pub(crate) fn copy_path(s: &State, path: &str, tx: &mut rune::Tx) {
    workspace_open::copy_path(path, s.workspace_open.copy_out.clone(), s.wake.clone(), tx);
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
    while let Ok((category, copied, message)) = s.workspace_open.copy_incoming.try_recv() {
        notifications::emit_outcome(s, category, None, message, !copied);
        changed = true;
    }
    changed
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
