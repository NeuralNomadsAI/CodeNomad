use super::{LinkedReply, MAX_BROWSED_SESSIONS, load};
use crate::State;
use std::collections::HashSet;

pub(in crate::launcher) fn poll(s: &mut State) -> bool {
    let visible = s.screen.is_launcher() || s.shell.visible(0);
    #[cfg(target_arch = "wasm32")]
    let pairing_required = crate::platform::pairing::required(s);
    #[cfg(not(target_arch = "wasm32"))]
    let pairing_required = false;
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some((job_project, job_conn_gen, _, r)) = l.linked.job.as_ref() {
        let project_matches = l
            .project
            .as_ref()
            .map_or(job_project.is_empty(), |p| p.id == *job_project);
        let still_current = !pairing_required
            && !l.authentication_required
            && *job_conn_gen == l.connection_generation
            && project_matches;
        if !still_current {
            l.linked.job = None;
            if project_matches {
                if l.linked
                    .pages
                    .as_ref()
                    .is_some_and(|p| !p.remaining.is_empty())
                {
                    l.linked.failed = true;
                } else {
                    l.linked.force_reload = true;
                }
            }
            changed = true;
        } else {
            match r.try_recv() {
                Ok(result) => {
                    l.linked.job = None;
                    match result {
                        Ok(LinkedReply {
                            pages,
                            complete,
                            target_verified,
                            unauthorized,
                        }) => {
                            if complete {
                                l.linked.rows = pages.rows.clone();
                            } else {
                                let mut display = pages.rows.clone();
                                let mut seen: HashSet<String> =
                                    display.iter().map(|row| row.id.clone()).collect();
                                for row in &l.linked.rows {
                                    if display.len() == MAX_BROWSED_SESSIONS {
                                        break;
                                    }
                                    if seen.insert(row.id.clone()) {
                                        display.push(row.clone());
                                    }
                                }
                                l.linked.rows = display;
                            }
                            l.linked.pages = Some(pages);
                            l.linked.failed = !complete;
                            l.bump_sessions_revision();
                            if target_verified && l.creation_uncertain_linked.is_some() {
                                l.creation_uncertain = false;
                                l.creation_uncertain_linked = None;
                                if l.error == Some("rune.create_error") {
                                    l.error = None;
                                }
                            }
                            #[cfg(target_arch = "wasm32")]
                            if unauthorized {
                                crate::platform::pairing::observe(s);
                            }
                            #[cfg(not(target_arch = "wasm32"))]
                            let _ = unauthorized;
                        }
                        Err(err) => {
                            l.linked.failed = true;
                            #[cfg(target_arch = "wasm32")]
                            if codenomad_client::session_actions::is_unauthorized(err.as_ref()) {
                                crate::platform::pairing::observe(s);
                            }
                            #[cfg(not(target_arch = "wasm32"))]
                            let _ = err;
                        }
                    }
                    return true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    l.linked.job = None;
                    l.linked.failed = true;
                    return true;
                }
                Err(codenomad_client::TryRecvError::Empty) => return false,
            }
        }
    }
    let Some(l) = s.screen.launcher() else {
        return changed;
    };
    if visible
        && !pairing_required
        && !l.authentication_required
        && l.connection.is_some()
        && l.project.is_some()
        && !l.pending
        && !l.linked.pending()
        && (l.linked.force_reload || (l.linked.pages.is_none() && !l.linked.failed))
    {
        load(s);
        return true;
    }
    changed
}
