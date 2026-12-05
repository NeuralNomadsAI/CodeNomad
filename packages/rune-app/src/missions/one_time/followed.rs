use crate::{missions::detail::CancelToken, platform};
use codenomad_client::{
    Receiver, Wake,
    backend::Backend,
    bounded,
    catalog::Session,
    missions::{MAX_WATCHED_CONVERSATIONS, WatchedSourcePage},
    runtime::timeout,
};
use std::time::Duration;

#[derive(Default)]
pub(in crate::missions) struct Followed {
    pub open: bool,
    pub selected: Vec<Session>,
    pub page: Option<WatchedSourcePage>,
    pub failed: bool,
    flight: Option<(CancelToken, Receiver<SourceResult>)>,
    more: bool,
}

enum SourceResult {
    Page(Option<WatchedSourcePage>),
    Verified(Session, Option<bool>),
}

impl Followed {
    pub fn loading(&self) -> bool {
        self.flight.is_some()
    }

    pub fn cancel(&mut self) {
        self.flight = None;
    }

    pub fn load(&mut self, backend: &Backend, project: Option<&str>, wake: &Wake, more: bool) {
        if self.loading() {
            return;
        }
        let continuation = if more {
            let Some(page) = &self.page else { return };
            let Some(next) = &page.next else { return };
            Some((page.scope.clone(), next.clone()))
        } else {
            None
        };
        let (out, incoming) = bounded(1);
        let (cancel, signal) = CancelToken::new();
        self.flight = Some((cancel, incoming));
        self.failed = false;
        self.more = more;
        let backend = backend.clone();
        let project = project.map(str::to_owned);
        let wake = wake.clone();
        platform::spawn(async move {
            let result = signal
                .run(
                    backend.mission_watched_sources(
                        project.as_deref(),
                        continuation
                            .as_ref()
                            .map(|(scope, cursor)| (scope, cursor.as_str())),
                    ),
                )
                .await;
            if let Some(result) = result
                && !signal.is_cancelled()
                && out.send(SourceResult::Page(result.ok())).await.is_ok()
            {
                wake();
            }
        });
    }

    pub fn poll(&mut self) -> bool {
        let Some(result) = self
            .flight
            .as_ref()
            .and_then(|(_, inbox)| inbox.try_recv().ok())
        else {
            return false;
        };
        self.flight = None;
        match result {
            SourceResult::Page(Some(page)) => {
                if self
                    .page
                    .as_ref()
                    .is_some_and(|prior| !page.scope.same_location(&prior.scope))
                {
                    self.selected.clear();
                }
                self.page = Some(page);
            }
            SourceResult::Verified(row, Some(true)) => self.selected.push(row),
            SourceResult::Verified(row, Some(false)) => {
                if let Some(page) = &mut self.page {
                    page.rows.retain(|candidate| candidate.id != row.id);
                }
                self.failed = true;
            }
            SourceResult::Page(None) | SourceResult::Verified(_, None) => self.failed = true,
        }
        true
    }

    pub fn resume_needed(&self) -> Option<bool> {
        (self.open && !self.loading() && !self.failed && self.page.is_none()).then_some(self.more)
    }

    pub fn toggle(&mut self, id: &str, backend: &Backend, wake: &Wake) {
        if let Some(pos) = self.selected.iter().position(|row| row.id == id) {
            self.selected.remove(pos);
            return;
        }
        if self.loading() || self.selected.len() >= MAX_WATCHED_CONVERSATIONS {
            return;
        }
        let Some(page) = &self.page else { return };
        let Some(row) = page.rows.iter().find(|row| row.id == id).cloned() else {
            return;
        };
        let scope = page.scope.clone();
        let backend = backend.clone();
        let wake = wake.clone();
        let (out, incoming) = bounded(1);
        let (cancel, signal) = CancelToken::new();
        self.flight = Some((cancel, incoming));
        self.failed = false;
        platform::spawn(async move {
            let verify = timeout(
                Duration::from_secs(30),
                backend.mission_watch_source(&scope, &row.id),
            );
            if let Some(result) = signal.run(verify).await
                && !signal.is_cancelled()
                && out
                    .send(SourceResult::Verified(row, result.and_then(Result::ok)))
                    .await
                    .is_ok()
            {
                wake();
            }
        });
    }

    pub fn exceeds_budget(&self, objective: &str) -> bool {
        self.page.as_ref().is_some_and(|page| {
            !page.scope.has_input_budget(
                objective.trim(),
                &self
                    .selected
                    .iter()
                    .map(|row| row.id.as_str())
                    .collect::<Vec<_>>(),
            )
        })
    }
}
