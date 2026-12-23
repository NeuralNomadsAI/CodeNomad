//! Async request dispatch adapters for session automations.

use super::model::ShellOutputs;
use crate::{backend::Backend, platform};
use codenomad_client::{
    Receiver, Sender,
    automations::{
        self, Action, AutomationDraft, DeleteDoneOutcome, EditOutcome, ListOutcome,
        MutationOutcome, SessionAutomation,
    },
    bounded,
};

pub(super) type ReadFlight = (Sender<()>, Receiver<ListOutcome>, Option<ShellOutputs>);
pub(super) type MutationFlight = (String, Action, Receiver<MutationOutcome>);

pub(super) fn spawn_list(
    backend: Backend,
    reads: &crate::platform::reads::Reads,
    wake: &rune::Waker,
    flight_outputs: Option<ShellOutputs>,
) -> ReadFlight {
    let (cancel_tx, cancel_rx) = bounded(1);
    let (out_tx, rx) = bounded(1);
    let gate = reads.clone();
    let wake = wake.clone();
    let workspace = backend.workspace.clone();
    let session = backend.session.clone();
    platform::spawn(async move {
        let Some(_permit) = gate.background(&cancel_rx).await else {
            return;
        };
        let Some(outcome) = platform::reads::cancellable(
            &cancel_rx,
            automations::list(&backend, &workspace, &session),
        )
        .await
        else {
            return;
        };
        if cancel_rx.try_recv().is_err() {
            let _ = out_tx.send(outcome).await;
            wake();
        }
    });
    (cancel_tx, rx, flight_outputs)
}

pub(super) fn spawn_mutate(
    backend: Backend,
    id: String,
    action: Action,
    wake: &rune::Waker,
) -> MutationFlight {
    let (tx, rx) = bounded(1);
    let wake = wake.clone();
    let workspace = backend.workspace.clone();
    let session = backend.session.clone();
    let automation_id = id.clone();
    platform::spawn(async move {
        let outcome =
            automations::mutate(&backend, &workspace, &session, &automation_id, action).await;
        let _ = tx.send(outcome).await;
        wake();
    });
    (id, action, rx)
}

pub(super) fn spawn_edit(
    backend: Backend,
    before: SessionAutomation,
    after: AutomationDraft,
    wake: &rune::Waker,
) -> Receiver<EditOutcome> {
    let (tx, rx) = bounded(1);
    let wake = wake.clone();
    let workspace = backend.workspace.clone();
    let session = backend.session.clone();
    platform::spawn(async move {
        let outcome = automations::edit(&backend, &workspace, &session, &before, &after).await;
        let _ = tx.send(outcome).await;
        wake();
    });
    rx
}

pub(super) fn spawn_delete_done(
    backend: Backend,
    done_ids: Vec<String>,
    wake: &rune::Waker,
) -> Receiver<DeleteDoneOutcome> {
    let (tx, rx) = bounded(1);
    let wake = wake.clone();
    let workspace = backend.workspace.clone();
    let session = backend.session.clone();
    platform::spawn(async move {
        let outcome = automations::delete_done(&backend, &workspace, &session, &done_ids).await;
        let _ = tx.send(outcome).await;
        wake();
    });
    rx
}
