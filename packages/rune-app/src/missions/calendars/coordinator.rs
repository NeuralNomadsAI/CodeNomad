use crate::{missions::detail::CancelToken, platform, platform::reads::Reads};
use codenomad_client::{
    Receiver, Wake,
    backend::Backend,
    bounded,
    catalog::{Project, Session, Sessions},
    history::Result,
};

#[derive(Default)]
pub(in crate::missions) struct CoordinatorChoice {
    pub existing: bool,
    pub picker_open: bool,
    pub rows: Vec<Session>,
    pub selected: Option<Session>,
    pub failed: bool,
    project: Option<Project>,
    cursor: Option<String>,
    flight: Option<(CancelToken, Receiver<Result<(Project, Sessions)>>)>,
}

impl CoordinatorChoice {
    pub fn selected_id(&self) -> Option<&str> {
        self.selected.as_ref().map(|session| session.id.as_str())
    }

    pub fn needs_selection(&self) -> bool {
        self.existing && self.selected.is_none()
    }

    pub fn select(&mut self, id: &str) {
        if self.existing
            && let Some(row) = self.rows.iter().find(|row| row.id == id)
        {
            self.selected = Some(row.clone());
        }
        self.picker_open = false;
    }

    pub fn use_existing(&mut self, existing: bool) {
        self.existing = existing;
        if !existing {
            self.selected = None;
            self.cancel();
        }
    }

    pub fn busy(&self) -> bool {
        self.flight.is_some()
    }

    pub fn has_more(&self) -> bool {
        self.cursor.is_some()
    }

    pub fn cancel(&mut self) {
        self.picker_open = false;
        if let Some((cancel, _)) = self.flight.take() {
            cancel.cancel();
        }
    }

    pub fn invalidate(&mut self) {
        self.cancel();
        self.project = None;
        self.cursor = None;
        self.rows.clear();
        self.failed = false;
    }

    pub fn load(&mut self, backend: &Backend, reads: &Reads, wake: &Wake) {
        if !self.existing || self.busy() {
            return;
        }
        let (cancel, signal) = CancelToken::new();
        let (out, incoming) = bounded(1);
        self.flight = Some((cancel, incoming));
        self.failed = false;
        let project = self.project.clone();
        let cursor = self.cursor.clone();
        let backend = backend.clone();
        let reads = reads.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let result = signal
                .with_background(&reads, async {
                    let project = match project {
                        Some(project) => project,
                        None => backend
                            .projects()
                            .await?
                            .into_iter()
                            .find(|project| project.id == backend.workspace)
                            .ok_or("Mission calendar workspace unavailable")?,
                    };
                    let sessions = backend.sessions(&project, cursor.as_deref()).await?;
                    Ok((project, sessions))
                })
                .await;
            if let Some(result) = result
                && out.send(result).await.is_ok()
            {
                wake();
            }
        });
    }

    pub fn poll(&mut self) -> bool {
        let Some(result) = self.flight.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) else {
            return false;
        };
        self.flight = None;
        match result {
            Ok((project, mut page)) => {
                page.rows.retain(|row| !row.id.starts_with("ses_cn_goal_"));
                self.rows = page.rows;
                self.cursor = page.next.filter(|next| Some(next) != self.cursor.as_ref());
                self.project = Some(project);
            }
            Err(_) => self.failed = true,
        }
        true
    }
}
