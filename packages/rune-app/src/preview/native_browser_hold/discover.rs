//! The project tabs that can show a conversation's preview, and the lease an agent asks for one of them,
//! whatever conversation the tab displays. Nothing is selected or focused.
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{PreviewKey, sync};
use crate::{State, platform::automation::PreviewHooks};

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
    let connected = !session.is_empty()
        && s.workspace
            .iter()
            .flat_map(|ui| ui.browser_projects(s))
            .any(|(key, project)| key == tab && project.workspace == workspace);
    if !connected {
        return false;
    }
    let page = PreviewKey::new(tab, session);
    let requested = &mut s.preview.native_browser_hold.1;
    requested.retain(|(known, _)| *known != page);
    requested.push((page, Instant::now() + REQUEST));
    sync(s);
    s.preview
        .native_browser_hold
        .0
        .iter()
        .filter(|(key, _)| key == tab)
        .filter_map(|(_, hold)| hold.0.as_ref())
        .any(|active| active.backend.session == session)
}
