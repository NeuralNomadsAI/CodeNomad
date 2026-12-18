//! Browser-automation hold authority and project-ownership checks for floating previews.
use super::super::{active_backend, active_tab_key, native_browser_hold, release_session_owner};
use super::Detached;
use crate::{State, backend::Backend};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabHoldState {
    Live,
    Suspended,
    Closed,
}

struct AuthorityUpdate {
    backend: Option<Backend>,
    live: bool,
    connection: Option<Backend>,
}

enum Authority {
    Close,
    Suspend,
    Keep,
    Update(Box<AuthorityUpdate>),
}

impl Authority {
    fn update(backend: Option<Backend>, live: bool, connection: Option<Backend>) -> Self {
        Self::Update(Box::new(AuthorityUpdate {
            backend,
            live,
            connection,
        }))
    }
}

fn owner_tab_left_project(s: &State, detached: &Detached) -> bool {
    match detached.workspace_id.as_deref() {
        Some(ws_id) => {
            if s.screen.launcher().is_some_and(|l| {
                l.project.as_ref().map(|project| project.id.as_str()) != Some(ws_id)
            }) {
                return true;
            }
            s.files
                .as_ref()
                .is_some_and(|ui| ui.stopped && ui.workspace_id() == ws_id)
        }
        None => s.screen.is_launcher(),
    }
}

fn inactive_server_unauthenticated(s: &State, detached: &Detached) -> bool {
    let Some(confirmed) = detached.backend.as_ref() else {
        return false;
    };
    let Some(launcher) = s.screen.launcher() else {
        return false;
    };
    let same_server = launcher.connection.as_ref().is_some_and(|conn| {
        conn.client.same_connection(&confirmed.client) || conn.base == confirmed.base
    }) || (launcher.local_connection()
        && codenomad_client::http::is_loopback_http_url(&confirmed.base));
    same_server && (launcher.authentication_required || launcher.connection.is_none())
}

/// Keeps the floating session's browser hold on the binding last confirmed for it, revalidated
/// while its tab is the active one: the tab's binding for the session confirms (or reacquires)
/// it, the same connection showing another conversation keeps it, lost authority (offline,
/// reconnecting, unauthenticated, another connection) suspends it, and leaving or stopping the
/// owning tab's project closes the floating preview.
pub(in crate::preview) fn sync_authority(s: &mut State) {
    let current = authority(s);
    match current {
        Authority::Close => {
            if let Some(detached) = super::take(s) {
                release_session_owner(s, &detached.session_id, &detached.tab_key);
            }
        }
        Authority::Suspend => {
            let Some(detached) = &mut s.preview.detached else {
                return;
            };
            detached.hold_live = false;
        }
        Authority::Update(update) => {
            let AuthorityUpdate {
                backend,
                live,
                connection,
            } = *update;
            let Some(detached) = &mut s.preview.detached else {
                return;
            };
            detached.backend = backend;
            detached.hold_live = live;
            if let Some(connection) = connection {
                detached.connection = Some(connection);
            }
        }
        Authority::Keep => {}
    }
}

/// The floating binding's current authority from either its active tab or its inactive tab state.
fn authority(s: &State) -> Authority {
    let Some(detached) = s.preview.detached.as_ref() else {
        return Authority::Keep;
    };
    if detached.tab_key != active_tab_key(s) {
        return match s.workspace.as_ref().map_or(TabHoldState::Live, |ui| {
            ui.inactive_tab_hold_state(&detached.tab_key, detached.workspace_id.as_deref())
        }) {
            TabHoldState::Closed => Authority::Close,
            TabHoldState::Suspended => Authority::Suspend,
            TabHoldState::Live => {
                if inactive_server_unauthenticated(s, detached) {
                    Authority::Suspend
                } else {
                    Authority::Keep
                }
            }
        };
    }
    if owner_tab_left_project(s, detached) {
        return Authority::Close;
    }
    let matching_connection = active_backend(s).filter(|conn| {
        detached
            .workspace_id
            .as_deref()
            .is_none_or(|ws_id| conn.workspace == ws_id)
    });
    match native_browser_hold::target(s) {
        Some(binding) if binding.session == detached.session_id => {
            Authority::update(Some(binding), true, matching_connection)
        }
        Some(binding) => {
            let kept = detached.backend.as_ref().is_some_and(|confirmed| {
                confirmed.client.same_connection(&binding.client)
                    && confirmed.base == binding.base
                    && confirmed.workspace == binding.workspace
            });
            Authority::update(detached.backend.clone(), kept, matching_connection)
        }
        None => {
            let live = detached.backend.as_ref().is_some_and(|confirmed| {
                s.workspace
                    .iter()
                    .flat_map(|ui| ui.browser_projects(s))
                    .any(|(key, backend)| {
                        key == detached.tab_key
                            && backend.workspace == confirmed.workspace
                            && backend.base == confirmed.base
                            && backend.client.same_connection(&confirmed.client)
                    })
            });
            Authority::update(detached.backend.clone(), live, matching_connection)
        }
    }
}

/// The agent's binding for the floating session, judged at the moment a request is admitted
/// or answered, so authority lost earlier in the same turn refuses it.
pub(in crate::preview) fn hold_target(s: &State) -> Option<Backend> {
    let detached = s.preview.detached.as_ref()?;
    match authority(s) {
        Authority::Close | Authority::Suspend => None,
        Authority::Update(update) => update.backend.filter(|_| update.live),
        Authority::Keep => detached.backend.clone().filter(|_| detached.hold_live),
    }
}
