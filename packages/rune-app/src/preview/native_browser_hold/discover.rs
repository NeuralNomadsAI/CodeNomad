//! The project tabs that can show a conversation's preview, and the lease an agent asks for one of them,
//! whatever conversation the tab displays. Nothing is selected or focused.
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::reconcile::scoped_backend;
use super::{PreviewKey, sync};
use crate::{State, backend::Backend, platform::automation::PreviewHooks};

/// How long an asked tab is held before the preview opened there, if any, keeps it.
const REQUEST: Duration = Duration::from_secs(90);

pub(crate) fn automation_hooks() -> PreviewHooks {
    PreviewHooks {
        tabs,
        hold: request,
        hold_for: REQUEST,
    }
}

/// The connected project tabs of the server's `workspaces`.
pub(super) fn tabs(s: &State, session: &str, workspaces: &[&str]) -> Vec<Value> {
    let active = super::super::active_tab_key(s);
    s.workspace
        .iter()
        .flat_map(|ui| ui.browser_projects(s))
        .filter(|(_, project)| workspaces.contains(&project.workspace.as_str()))
        .map(|(tab, project)| {
            let page = PreviewKey::new(tab, session);
            json!({
                "tab": tab,
                "workspace": project.workspace,
                "active": tab == active,
                "hasPreview": super::super::native_browser_views::retains_target(s, &page),
            })
        })
        .collect()
}

/// Holds `session` for the tab of that project. False when the tab is gone or cannot take it.
pub(super) fn request(s: &mut State, session: &str, tab: &str, workspace: &str) -> bool {
    let asked = s
        .workspace
        .iter()
        .flat_map(|ui| ui.browser_projects(s))
        .find(|(key, project)| *key == tab && project.workspace == workspace)
        .map(|(_, project)| scoped_backend(&project, session));
    let Some(asked) = asked.filter(|_| !session.is_empty()) else {
        return false;
    };
    let other = |(known, backend, _): &(String, Backend, Instant)| {
        known != tab || backend.session != session
    };
    s.preview.native_browser_hold.1.retain(other);
    let until = Instant::now() + REQUEST;
    s.preview
        .native_browser_hold
        .1
        .push((tab.to_owned(), asked, until));
    sync(s);
    let held = s
        .preview
        .native_browser_hold
        .0
        .iter()
        .filter(|(key, _)| key == tab)
        .filter_map(|(_, hold)| hold.0.as_ref())
        .any(|active| active.backend.session == session);
    if !held {
        // A refused request must not take the lease later.
        s.preview.native_browser_hold.1.retain(other);
    }
    held
}
