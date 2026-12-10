//! Publish root sessions independently; each linked location owns its native cursor.
use crate::{
    State,
    catalog::Session,
    history::Result,
    platform::{self, reads},
};
use codenomad_client::{Receiver, Sender, bounded};
use std::{
    collections::{HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
};

const MAX_BROWSED_SESSIONS: usize = 2_000;
fn cursor_hash(cursor: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    cursor.hash(&mut hash);
    hash.finish()
}
#[derive(Clone, Default)]
pub(crate) struct Pages {
    pub rows: Vec<Session>,
    remaining: VecDeque<Location>,
}
#[derive(Clone, Default)]
struct Location {
    directory: String,
    cursor: Option<String>,
    seen: HashSet<u64>,
    synthetic_target: bool,
}
impl Pages {
    fn keep(&mut self, rows: Vec<Session>, ids: &mut HashSet<String>) -> bool {
        for row in rows {
            if ids.insert(row.id.clone()) {
                if self.rows.len() == MAX_BROWSED_SESSIONS {
                    return false;
                }
                self.rows.push(row);
            }
        }
        true
    }
}
struct LinkedReply {
    pages: Pages,
    complete: bool,
    target_verified: bool,
    unauthorized: bool,
}
type LinkedJob = (String, u64, Sender<()>, Receiver<Result<LinkedReply>>);

#[derive(Default)]
pub(crate) struct Linked {
    pub rows: Vec<Session>,
    pub pages: Option<Pages>,
    job: Option<LinkedJob>,
    pub failed: bool,
    force_reload: bool,
}
impl Linked {
    pub fn pending(&self) -> bool {
        self.job.is_some()
    }
    pub(crate) fn mark_reload(&mut self) {
        self.job = None;
        self.pages = None;
        self.force_reload = true;
    }
    pub(crate) fn replace_with_authoritative(&mut self) {
        self.job = None;
        self.rows.clear();
        self.pages = Some(Pages::default());
        self.failed = false;
        self.force_reload = false;
    }
}

pub(super) fn load(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return;
    }
    let reads = s.reads.clone();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.authentication_required {
        return;
    }
    let (Some(backend), Some(project)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let project_id = project.id.clone();
    let connection_generation = l.connection_generation;
    let force = std::mem::take(&mut l.linked.force_reload);
    let target = l.creation_uncertain_linked.clone();
    let resume = (!force && target.is_none())
        .then(|| {
            l.linked
                .pages
                .as_ref()
                .filter(|pages| l.linked.failed && !pages.remaining.is_empty())
                .cloned()
        })
        .flatten();
    let wake = l.wake.clone();
    let (cancel, cancelled) = bounded(1);
    let (out, input) = bounded(1);
    l.linked.job = Some((project_id, connection_generation, cancel, input));
    l.linked.failed = false;
    platform::spawn(async move {
        let read = async {
            let mut pages = match resume {
                Some(pages) => pages,
                None => {
                    let Some(_slot) = reads.background(&cancelled).await else {
                        return;
                    };
                    let dirs = match backend.linked_session_directories(&project).await {
                        Ok(dirs) => dirs,
                        Err(err) => {
                            drop(_slot);
                            let _ = out.send(Err(err)).await;
                            wake();
                            return;
                        }
                    };
                    drop(_slot);
                    let mut remaining: VecDeque<Location> = dirs
                        .into_iter()
                        .map(|directory| Location {
                            directory,
                            ..Default::default()
                        })
                        .collect();
                    if let Some(target_dir) = target.as_deref() {
                        if let Some(pos) = remaining.iter().position(|loc| {
                            codenomad_client::same_server_path(&loc.directory, target_dir)
                        }) {
                            if pos > 0
                                && let Some(priority) = remaining.remove(pos)
                            {
                                remaining.push_front(priority);
                            }
                        } else {
                            remaining.push_front(Location {
                                directory: target_dir.to_owned(),
                                synthetic_target: true,
                                ..Default::default()
                            });
                        }
                    }
                    Pages {
                        rows: Vec::new(),
                        remaining,
                    }
                }
            };
            let mut ids = pages.rows.iter().map(|row| row.id.clone()).collect();
            let mut target_verified = false;
            let mut deferred_target: Option<Location> = None;
            let mut unauthorized = false;
            for _ in 0..1000 {
                let Some(mut location) = pages.remaining.pop_front() else {
                    break;
                };
                let matches_target = target.as_deref().is_some_and(|target_dir| {
                    codenomad_client::same_server_path(&location.directory, target_dir)
                });
                let Some(_slot) = reads.background(&cancelled).await else {
                    return;
                };
                let page_res = backend
                    .linked_session_page(&project, &location.directory, location.cursor.as_deref())
                    .await;
                drop(_slot);
                let page = match page_res {
                    Ok(page) => page,
                    Err(err) => {
                        if codenomad_client::session_actions::is_unauthorized(err.as_ref()) {
                            pages.remaining.push_front(location);
                            unauthorized = true;
                            break;
                        }
                        if location.synthetic_target {
                            if err.is::<codenomad_client::catalog::LocationUnavailable>() {
                                let mut workspace = backend.clone();
                                workspace.workspace.clone_from(&project.id);
                                let Some(_slot) = reads.background(&cancelled).await else {
                                    return;
                                };
                                let wt_res = workspace.git_worktrees(true).await;
                                drop(_slot);
                                if let Err(wt_err) = &wt_res
                                    && (codenomad_client::session_actions::is_unauthorized(
                                        wt_err.as_ref(),
                                    ) || wt_err
                                        .downcast_ref::<codenomad_client::git::Refusal>()
                                        .is_some_and(|r| r.status == 401))
                                {
                                    pages.remaining.push_front(location);
                                    unauthorized = true;
                                    break;
                                }
                                let target_absent = wt_res.ok().is_some_and(|trees| {
                                    matches!(
                                        trees.repository,
                                        codenomad_client::git::Repository::Git
                                            | codenomad_client::git::Repository::Uninitialized
                                    ) && !trees.trees.iter().any(|tree| {
                                        !tree.missing
                                            && (codenomad_client::same_server_path(
                                                &tree.directory,
                                                &location.directory,
                                            ) || tree.service_directory.as_deref().is_some_and(
                                                |service| {
                                                    codenomad_client::same_server_path(
                                                        service,
                                                        &location.directory,
                                                    )
                                                },
                                            ))
                                    })
                                });
                                if target_absent {
                                    let Some(_slot) = reads.background(&cancelled).await else {
                                        return;
                                    };
                                    let retry_res = backend
                                        .linked_session_page(
                                            &project,
                                            &location.directory,
                                            location.cursor.as_deref(),
                                        )
                                        .await;
                                    drop(_slot);
                                    match retry_res {
                                        Ok(page) => page,
                                        Err(retry_err)
                                            if codenomad_client::session_actions::is_unauthorized(
                                                retry_err.as_ref(),
                                            ) =>
                                        {
                                            pages.remaining.push_front(location);
                                            unauthorized = true;
                                            break;
                                        }
                                        Err(retry_err)
                                            if retry_err.is::<codenomad_client::catalog::LocationUnavailable>() =>
                                        {
                                            target_verified = true;
                                            continue;
                                        }
                                        Err(_) => {
                                            deferred_target = Some(location);
                                            continue;
                                        }
                                    }
                                } else {
                                    deferred_target = Some(location);
                                    continue;
                                }
                            } else {
                                deferred_target = Some(location);
                                continue;
                            }
                        } else {
                            pages.remaining.push_front(location);
                            break;
                        }
                    }
                };
                let kept_all = pages.keep(page.rows, &mut ids);
                if matches_target && (kept_all && page.next.is_none() || !kept_all) {
                    target_verified = true;
                }
                if !kept_all {
                    pages.remaining.push_front(location);
                    break;
                }
                if let Some(next) = page.next {
                    if location.seen.len() >= 1000 || !location.seen.insert(cursor_hash(&next)) {
                        pages.remaining.push_front(location);
                        break;
                    }
                    location.cursor = Some(next);
                    if matches_target {
                        pages.remaining.push_front(location);
                    } else {
                        pages.remaining.push_back(location);
                    }
                }
            }
            if let Some(location) = deferred_target {
                pages.remaining.push_front(location);
            }
            let complete = pages.remaining.is_empty();
            if target.is_none() {
                target_verified = complete;
            }
            let _ = out
                .send(Ok(LinkedReply {
                    pages,
                    complete,
                    target_verified,
                    unauthorized,
                }))
                .await;
            wake();
        };
        reads::cancellable(&cancelled, read).await;
    });
}

pub(super) fn poll(s: &mut State) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overflowing_page_preserves_the_retained_rows_and_its_cursor() {
        let mut pages = Pages::default();
        pages.remaining.push_back(Location {
            cursor: Some("opaque".into()),
            ..Default::default()
        });
        let rows = (0..=MAX_BROWSED_SESSIONS)
            .map(|id| Session {
                id: id.to_string(),
                title: String::new(),
            })
            .collect();
        assert!(!pages.keep(rows, &mut HashSet::new()));
        assert_eq!(pages.rows.len(), MAX_BROWSED_SESSIONS);
        assert_eq!(pages.remaining[0].cursor.as_deref(), Some("opaque"));
    }

    #[test]
    fn capped_error_free_refresh_clears_linked_creation_uncertain() {
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let deleted = Session {
            id: "existing".into(),
            title: "Existing".into(),
        };
        {
            let l = s.screen.launcher_mut().unwrap();
            l.linked.rows.push(deleted);
            let mut stale = Pages::default();
            stale.remaining.push_back(Location {
                directory: "/wt-other".into(),
                cursor: Some("stale".into()),
                ..Default::default()
            });
            l.linked.pages = Some(stale);
            l.linked.mark_reload();
            assert!(
                l.linked.rows.len() == 1 && l.linked.rows[0].id == "existing",
                "mark_reload must retain previous display snapshot"
            );
            assert!(
                l.linked.pages.is_none(),
                "mark_reload must discard stale pagination cursors"
            );
            assert!(l.linked.force_reload);
        }
        let (cancel, _cancelled) = bounded(1);
        let (out, input) = bounded(1);
        {
            let l = s.screen.launcher_mut().unwrap();
            l.creation_uncertain = true;
            l.creation_uncertain_linked = Some("/wt-target".into());
            l.error = Some("rune.create_error");
            l.linked.force_reload = false;
            let conn_gen = l.connection_generation;
            l.linked.job = Some((String::new(), conn_gen, cancel, input));
        }
        let mut pages = Pages::default();
        pages.rows.push(Session {
            id: "fresh".into(),
            title: "Fresh".into(),
        });
        pages.remaining.push_back(Location {
            directory: "/wt-target".into(),
            cursor: Some("next".into()),
            ..Default::default()
        });
        // Partial refresh before verifying the target worktree keeps creation locked, preserves
        // retained rows in the display snapshot, and keeps the pagination accumulator clean.
        assert!(
            out.try_send(Ok(LinkedReply {
                pages: pages.clone(),
                complete: false,
                target_verified: false,
                unauthorized: false,
            }))
            .is_ok()
        );
        assert!(poll(&mut s));
        let l = s.screen.launcher().unwrap();
        assert!(l.creation_uncertain);
        assert!(l.creation_uncertain_linked.is_some());
        assert!(
            l.linked.rows.iter().any(|row| row.id == "existing"),
            "partial refresh must preserve previously retained display rows"
        );
        assert!(
            l.linked
                .pages
                .as_ref()
                .is_some_and(|p| p.rows.iter().all(|row| row.id != "existing")),
            "pagination accumulator must stay uncontaminated by retained display rows"
        );

        // Once the target worktree's first page is verified, creation unlocks even if capped overall.
        let (cancel, _cancelled) = bounded(1);
        let (out, input) = bounded(1);
        let conn_gen = s.screen.launcher().unwrap().connection_generation;
        s.screen.launcher_mut().unwrap().linked.job =
            Some((String::new(), conn_gen, cancel, input));
        assert!(
            out.try_send(Ok(LinkedReply {
                pages: pages.clone(),
                complete: false,
                target_verified: true,
                unauthorized: false,
            }))
            .is_ok()
        );
        assert!(poll(&mut s));
        let l = s.screen.launcher().unwrap();
        assert!(!l.creation_uncertain);
        assert!(l.creation_uncertain_linked.is_none());
        assert_eq!(l.error, None);
        assert!(l.linked.failed);

        // Completing the resumed pagination replaces the display snapshot, purging deleted rows.
        let (cancel, _cancelled) = bounded(1);
        let (out, input) = bounded(1);
        let conn_gen = s.screen.launcher().unwrap().connection_generation;
        s.screen.launcher_mut().unwrap().linked.job =
            Some((String::new(), conn_gen, cancel, input));
        let mut completed = pages;
        completed.remaining.clear();
        assert!(
            out.try_send(Ok(LinkedReply {
                pages: completed,
                complete: true,
                target_verified: true,
                unauthorized: false,
            }))
            .is_ok()
        );
        assert!(poll(&mut s));
        let l = s.screen.launcher().unwrap();
        assert!(!l.linked.failed);
        assert_eq!(
            l.linked
                .rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["fresh"]
        );
    }

    #[test]
    fn full_cache_does_not_verify_target_first_page() {
        let mut pages = Pages::default();
        let mut ids = HashSet::new();
        let filler: Vec<Session> = (0..MAX_BROWSED_SESSIONS)
            .map(|id| Session {
                id: format!("old-{id}"),
                title: String::new(),
            })
            .collect();
        assert!(pages.keep(filler, &mut ids));
        let target_rows = vec![Session {
            id: "target-new".into(),
            title: "New".into(),
        }];
        // Even with non-empty pages.rows, a full cache cannot admit the target page.
        assert!(!pages.keep(target_rows, &mut ids));
        assert_eq!(pages.rows.len(), MAX_BROWSED_SESSIONS);
        assert!(pages.rows.iter().all(|row| row.id != "target-new"));
    }

    #[test]
    fn stale_connection_or_auth_required_fences_cancels_and_recovers_linked_poll() {
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let mut stale_pages = Pages::default();
        stale_pages.rows.push(Session {
            id: "stale-linked".into(),
            title: "Stale".into(),
        });

        // In-flight job with older connection_generation is cancelled immediately while Empty
        // and schedules a clean reload on recovery.
        let (cancel, cancelled) = bounded(1);
        let (_out, input) = bounded(1);
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection_generation = 2;
            l.linked.job = Some((String::new(), 1, cancel, input));
        }
        assert!(poll(&mut s));
        assert!(
            matches!(
                cancelled.try_recv(),
                Err(codenomad_client::TryRecvError::Closed)
            ),
            "fenced job must drop its cancel sender immediately without waiting for completion"
        );
        let l = s.screen.launcher().unwrap();
        assert!(!l.linked.pending());
        assert!(l.linked.rows.is_empty());
        assert!(
            l.linked.force_reload,
            "fenced empty-pages job must schedule reload instead of stranding"
        );

        // With partial remaining pages, fencing by authentication_required preserves cursor resume
        // via `failed = true` and drops any ready reply.
        let (cancel, cancelled) = bounded(1);
        let (out, input) = bounded(1);
        {
            let l = s.screen.launcher_mut().unwrap();
            l.linked.force_reload = false;
            let mut partial = Pages::default();
            partial.remaining.push_back(Location {
                directory: "/wt-a".into(),
                cursor: Some("cur-1".into()),
                ..Default::default()
            });
            l.linked.pages = Some(partial);
            l.authentication_required = true;
            let conn_gen = l.connection_generation;
            l.linked.job = Some((String::new(), conn_gen, cancel, input));
        }
        assert!(
            out.try_send(Ok(LinkedReply {
                pages: stale_pages,
                complete: true,
                target_verified: true,
                unauthorized: false,
            }))
            .is_ok()
        );
        assert!(poll(&mut s));
        assert!(matches!(
            cancelled.try_recv(),
            Err(codenomad_client::TryRecvError::Closed)
        ));
        let l = s.screen.launcher().unwrap();
        assert!(!l.linked.pending());
        assert!(l.linked.rows.is_empty());
        assert!(
            l.linked.failed,
            "partial linked job must keep Retry/resume armed"
        );

        // TryRecvError::Closed unwedges `pending()` and surfaces Retry.
        let (cancel, _cancelled) = bounded(1);
        let (out, input) = bounded(1);
        drop(out);
        {
            let l = s.screen.launcher_mut().unwrap();
            l.authentication_required = false;
            l.linked.failed = false;
            let conn_gen = l.connection_generation;
            l.linked.job = Some((String::new(), conn_gen, cancel, input));
        }
        assert!(poll(&mut s));
        let l = s.screen.launcher().unwrap();
        assert!(!l.linked.pending());
        assert!(l.linked.failed);
    }

    #[test]
    fn linked_session_page_401_breaks_immediately_and_preserves_cursor() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let session_hits = Arc::new(AtomicUsize::new(0));
        let hits = Arc::clone(&session_hits);
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                if first.contains("/worktrees") {
                    let body = r#"{"isGitRepo":true,"worktrees":[{"directory":"/repo"},{"directory":"/wt-a"},{"directory":"/wt-b"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if first.contains("/instance/api/session") {
                    let hit = hits.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"error":"unauthorized"}"#;
                    let resp = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    if hit >= 1 {
                        break;
                    }
                }
            }
        });

        let base = format!("http://{addr}/");
        let backend = crate::backend::Backend::unauthenticated(&base).unwrap();
        let project = crate::catalog::Project {
            id: "ws-401".into(),
            path: "/repo".into(),
            temporary: false,
        };

        // 1) Normal linked worktree 401 breaks before hitting /wt-b and preserves /wt-a.
        let mut s = crate::init();
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.connection = Some(backend.clone());
        launcher.project = Some(project.clone());
        s.screen = crate::Screen::Launcher(Box::new(launcher));
        load(&mut s);
        let (_cancel, rx) = {
            let l = s.screen.launcher_mut().unwrap();
            let (_, _, cancel, rx) = l.linked.job.take().unwrap();
            (cancel, rx)
        };
        let reply = loop {
            match rx.try_recv() {
                Ok(res) => break res.expect("page 401 returns LinkedReply with unauthorized"),
                Err(codenomad_client::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(codenomad_client::TryRecvError::Closed) => panic!("linked job closed"),
            }
        };
        assert!(reply.unauthorized);
        assert!(!reply.complete);
        assert_eq!(reply.pages.remaining[0].directory, "/wt-a");
        assert_eq!(session_hits.load(Ordering::SeqCst), 1);

        // 2) Synthetic target 401 also breaks immediately with unauthorized=true and preserves target.
        let mut s2 = crate::init();
        let mut launcher2 = crate::launcher::Launcher::fixture();
        launcher2.connection = Some(backend);
        launcher2.project = Some(project);
        launcher2.creation_uncertain_linked = Some("/wt-synthetic".into());
        s2.screen = crate::Screen::Launcher(Box::new(launcher2));
        load(&mut s2);
        let (_cancel2, rx2) = {
            let l = s2.screen.launcher_mut().unwrap();
            let (_, _, cancel, rx) = l.linked.job.take().unwrap();
            (cancel, rx)
        };
        let reply2 = loop {
            match rx2.try_recv() {
                Ok(res) => break res.expect("synthetic target 401 returns LinkedReply"),
                Err(codenomad_client::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(codenomad_client::TryRecvError::Closed) => panic!("linked job closed"),
            }
        };
        assert!(reply2.unauthorized);
        assert!(!reply2.complete);
        assert!(!reply2.target_verified);
        assert_eq!(reply2.pages.remaining[0].directory, "/wt-synthetic");
        assert_eq!(session_hits.load(Ordering::SeqCst), 2);
        let _ = server.join();
    }

    #[test]
    fn chat_screen_reloads_linked_when_sidebar_visible() {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let mut rt = rune::Runtime::new(
            state,
            crate::view,
            (1200.0, 800.0),
            rune::Env::new(false, 1.0),
        );
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        rt.update(|s, _tx| {
            let mut launcher = crate::launcher::Launcher::fixture();
            launcher.connection =
                Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
            launcher.project = Some(crate::catalog::Project {
                id: "ws-chat".into(),
                path: "/repo".into(),
                temporary: false,
            });
            launcher.linked.force_reload = true;
            s.screen = crate::Screen::Chat {
                launcher: Some(Box::new(launcher)),
            };

            // Hidden sidebar on Screen::Chat defers linked reload.
            s.shell.wanted = [Some([false, false]); 2];
            assert!(!s.shell.visible(0));
            assert!(!poll(s));
            assert!(!s.screen.launcher().unwrap().linked.pending());

            // Visible sidebar on Screen::Chat launches the reload.
            s.shell.wanted = [Some([true, false]); 2];
            assert!(s.shell.visible(0));
            assert!(poll(s));
            assert!(s.screen.launcher().unwrap().linked.pending());
            // Drop job cleanly so background task cancels immediately.
            s.screen.launcher_mut().unwrap().linked.job = None;
        });
    }
}
