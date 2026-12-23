//! Admission of the directories a request names, then the session record read.
use std::sync::{Arc, OnceLock};

use tokio::sync::Semaphore;

use super::{Admission, ListSlot};
use crate::opencode::upstream_error;
use crate::{Error, not_found};

// Hold the admission slot across the entire `message.list` admission phase (query/header
// checks, `session.get`, session location identity, and `media_directory`/placement inventory),
// moving the owned permit into `spawn_blocking` probes so cancellation never frees a slot
// while a detached filesystem worker is still executing.
pub(super) async fn list_slot(cx: Admission<'_>) -> Result<ListSlot, Error> {
    let Admission { app, workspace, endpoint, principal, list_deadline, message_list } = cx;
    static LIST_ADMISSION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let list_admission_slots = || Arc::clone(LIST_ADMISSION_SLOTS.get_or_init(|| Arc::new(Semaphore::new(4))));
    Ok(if message_list {
        Some(Arc::new(match list_admission_slots().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                permit = tokio::time::timeout_at(list_deadline, list_admission_slots().acquire_owned()) => {
                    permit.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
                }
            },
        }))
    } else {
        None
    })
}
