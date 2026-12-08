use super::{Blocked, Cursor, Kind, OutlineIdentityChanged, Scan};
use crate::{
    backend::{Backend, HistoryFence},
    history::Result,
};

#[derive(Debug)]
pub struct OutlineJumpTimeout;

impl std::fmt::Display for OutlineJumpTimeout {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("user message outline lookup timed out; retry to resume")
    }
}
impl std::error::Error for OutlineJumpTimeout {}

/// Retains one candidate and the validated continuation, without keeping outline pages.
pub struct OutlineJump {
    backend: Backend,
    fence: HistoryFence,
    placement: Option<String>,
    anchor: Option<String>,
    previous: bool,
    progress: Progress,
}

#[derive(Default)]
struct Progress {
    cursor: Option<Cursor>,
    pages: usize,
    anchor_seen: bool,
    candidate: Option<String>,
}

impl Backend {
    pub fn outline_jump(&self, anchor: Option<String>, previous: bool) -> OutlineJump {
        OutlineJump {
            backend: self.clone(),
            fence: self.history_fence(),
            placement: None,
            anchor,
            previous,
            progress: Progress::default(),
        }
    }
}

impl OutlineJump {
    pub fn is_current(&self) -> bool {
        self.fence.is_current()
    }

    pub async fn read(&mut self) -> Result<Option<String>> {
        let current = || {
            self.fence
                .is_current()
                .then_some(())
                .ok_or(Blocked::Conflict)
        };
        let result: Result<Option<String>> = async {
            current()?;
            let (placement, _) = self.backend.outline_session(None).await?;
            current()?;
            if self
                .placement
                .as_ref()
                .is_some_and(|prior| prior != &placement)
            {
                return Err(OutlineIdentityChanged.into());
            }
            self.placement = Some(placement.clone());
            loop {
                let page = self
                    .backend
                    .read_outline_page(
                        self.progress.cursor,
                        &[],
                        (&placement, None),
                        None,
                        &current,
                    )
                    .await?
                    .ok_or(Blocked::Conflict)?;
                let mut scan = Scan {
                    cursor: self.progress.cursor,
                    pages: self.progress.pages,
                    ..Scan::default()
                };
                let complete = scan.accept_with(page, None)?.is_some();
                for entry in scan.entries {
                    if self.anchor.as_ref() == Some(&entry.id) {
                        if self.progress.anchor_seen {
                            return Err("duplicate user-message jump anchor".into());
                        }
                        self.progress.anchor_seen = true;
                    } else if entry.kind == Kind::User
                        && self.previous != self.progress.anchor_seen
                        && (self.previous || self.progress.candidate.is_none())
                    {
                        self.progress.candidate = Some(entry.id);
                    }
                }
                self.progress.cursor = scan.cursor;
                self.progress.pages = scan.pages;
                if complete {
                    return Ok(self.progress.candidate.take());
                }
            }
        }
        .await;
        match result {
            Err(error)
                if self.is_current()
                    && error.downcast_ref::<reqwest::Error>().is_some_and(|error| {
                        error.is_timeout()
                            || error.status() == Some(reqwest::StatusCode::GATEWAY_TIMEOUT)
                    }) =>
            {
                Err(OutlineJumpTimeout.into())
            }
            other => {
                self.progress = Progress::default();
                self.placement = None;
                other
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn revoked_history_discards_the_candidate_and_cursor_before_another_read() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let backend = Backend::unauthenticated("http://127.0.0.1:1").unwrap();
                let mut jump = backend.outline_jump(None, true);
                jump.progress.cursor = Some(Cursor {
                    after: 12,
                    through: 24,
                });
                jump.progress.candidate = Some("previous".into());
                backend.client.record_transport_drop("outline-jump", true);
                let error = jump.read().await.unwrap_err();
                assert!(matches!(
                    error.downcast_ref::<Blocked>(),
                    Some(Blocked::Conflict)
                ));
                assert!(jump.progress.cursor.is_none());
                assert!(jump.progress.candidate.is_none());
            });
    }
}
