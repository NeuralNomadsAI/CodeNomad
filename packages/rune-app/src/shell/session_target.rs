//! Shared active-session read target resolution for on-demand session reads
//! (context usage inspector, session JSON export and session background jobs).
use crate::{
    State,
    backend::Backend,
    shell::{blocked_by_higher_modal, launcher_replaces_project},
    workspace,
};

#[derive(Clone, Copy)]
pub(crate) struct TargetRef<'a> {
    connection: &'a Backend,
    workspace: &'a str,
    session: &'a str,
}

impl<'a> TargetRef<'a> {
    pub(crate) fn connection(&self) -> &'a Backend {
        self.connection
    }

    pub(crate) fn workspace(&self) -> &'a str {
        self.workspace
    }

    pub(crate) fn session(&self) -> &'a str {
        self.session
    }

    pub(crate) fn matches(&self, bound: &Backend) -> bool {
        self.connection.base == bound.base
            && self.workspace == bound.workspace
            && self.session == bound.session
            && self.connection.client.same_connection(&bound.client)
    }

    pub(crate) fn to_backend(&self) -> Backend {
        let mut backend = self.connection.clone();
        if backend.workspace != self.workspace {
            backend.workspace = self.workspace.to_owned();
        }
        if backend.session != self.session {
            backend.session = self.session.to_owned();
        }
        backend
    }
}

fn is_ordinary_session_id(session_id: &str) -> bool {
    !session_id.is_empty() && !session_id.starts_with("ses_cn_schedule_")
}

fn usable_bound<'a>(
    backend: &'a Backend,
    active_sid: Option<&str>,
    project_id: Option<&str>,
    launcher_conn: Option<&Backend>,
) -> Option<TargetRef<'a>> {
    if backend.workspace.is_empty()
        || !is_ordinary_session_id(&backend.session)
        || backend.client.attestation_revoked()
    {
        return None;
    }
    if active_sid.is_some_and(|sid| sid != backend.session) {
        return None;
    }
    if let Some(pid) = project_id
        && pid != backend.workspace
    {
        return None;
    }
    if let Some(conn) = launcher_conn
        && (conn.client.attestation_revoked()
            || conn.base != backend.base
            || !conn.client.same_connection(&backend.client))
    {
        return None;
    }
    Some(TargetRef {
        connection: backend,
        workspace: &backend.workspace,
        session: &backend.session,
    })
}

fn resolve(s: &State) -> Option<TargetRef<'_>> {
    if s.screen.is_launcher()
        || launcher_replaces_project(s)
        || blocked_by_higher_modal(s)
        || crate::chat::reader::placement_pending(s)
        || crate::launcher::pending_selection(s).is_some()
    {
        return None;
    }
    let launcher = s.screen.launcher();
    if launcher.is_some_and(|l| l.project.is_none() || l.connection.is_none()) {
        return None;
    }
    let active_sid = if s.workspace.is_some() {
        Some(workspace::active_session(s)?)
    } else {
        None
    };
    let project_id = launcher.and_then(|l| l.project.as_ref().map(|p| p.id.as_str()));
    let launcher_conn = launcher.and_then(|l| l.connection.as_ref());

    if let Some(target) = s
        .transcript_display
        .messages
        .backend()
        .and_then(|b| usable_bound(b, active_sid, project_id, launcher_conn))
    {
        return Some(target);
    }
    if let Some(target) = s
        .composer
        .picker
        .backend()
        .and_then(|b| usable_bound(b, active_sid, project_id, launcher_conn))
    {
        return Some(target);
    }
    let workspace = project_id?;
    let session = active_sid?;
    let connection = launcher_conn?;
    if workspace.is_empty()
        || !is_ordinary_session_id(session)
        || connection.client.attestation_revoked()
    {
        return None;
    }
    Some(TargetRef {
        connection,
        workspace,
        session,
    })
}

pub(crate) fn has_active_session_read_target(s: &State) -> bool {
    resolve(s).is_some()
}

pub(crate) fn matches_active_session_read_target(s: &State, bound: &Backend) -> bool {
    resolve(s).is_some_and(|target| target.matches(bound))
}

pub(crate) fn active_session_read_target_ref(s: &State) -> Option<TargetRef<'_>> {
    resolve(s)
}

pub(crate) fn active_session_read_target(s: &State) -> Option<Backend> {
    resolve(s).map(|target| target.to_backend())
}
