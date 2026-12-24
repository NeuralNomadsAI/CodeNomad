//! Forks in flight. They outlive the conversation they were asked in: OpenCode copies every message
//! before it answers, and the application stays usable meanwhile.
use super::{ReturnFocus, can_fork};
use crate::{State, backend::Backend, platform};
use codenomad_client::{Receiver, TryRecvError, bounded};
use rune::Tx;

#[derive(Default)]
pub(crate) struct Forks(Vec<Fork>);

struct Fork {
    source: Backend,
    message: String,
    returned: Receiver<codenomad_client::history::Result<String>>,
    /// The navigation ticket at the click: the copy opens only if nothing navigated since.
    navigation: u64,
    return_focus: ReturnFocus,
}

fn same_conversation(left: &Backend, right: &Backend) -> bool {
    left.base == right.base && left.workspace == right.workspace && left.session == right.session
}

impl Forks {
    pub(super) fn running(&self, backend: &Backend, message: &str) -> bool {
        self.0
            .iter()
            .any(|fork| fork.message == message && same_conversation(&fork.source, backend))
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> usize {
        self.0.len()
    }
}

pub(super) fn start(s: &mut State, message: String, return_focus: ReturnFocus) {
    if !can_fork(s) {
        return;
    }
    let Some(backend) = s.transcript_display.messages.backend.clone() else {
        return;
    };
    if s.forks.running(&backend, &message) {
        return;
    }
    // Forking navigates: a notification clicked or a history search opened before it must not
    // open afterwards, while a click after it still wins.
    crate::timeline::search::cancel_destination(s);
    let navigation = s.notifications.supersede_navigation();
    let (done, returned) = bounded(1);
    s.forks.0.push(Fork {
        source: backend.clone(),
        message: message.clone(),
        returned,
        navigation,
        return_focus,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let _ = done.send(backend.fork_after_message(&message).await).await;
        wake();
    });
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut settled = Vec::new();
    let mut index = 0;
    while index < s.forks.0.len() {
        match s.forks.0[index].returned.try_recv() {
            Err(TryRecvError::Empty) => index += 1,
            result => settled.push((s.forks.0.remove(index), result.ok())),
        }
    }
    let changed = !settled.is_empty();
    for (fork, result) in settled {
        if s.screen.is_launcher() {
            continue;
        }
        let here = s
            .transcript_display
            .messages
            .backend
            .as_ref()
            .is_some_and(|backend| same_conversation(&fork.source, backend));
        match result {
            // Elsewhere, or after a newer navigation, the copy stays in the session list.
            Some(Ok(id)) if here => crate::launcher::choose_after(s, id, fork.navigation, tx),
            // Closing the source's project ends the request while OpenCode may still be copying.
            Some(Err(_))
                if s.workspace
                    .as_ref()
                    .is_none_or(|ui| ui.contains_project(&fork.source.workspace)) =>
            {
                let scope = s.input_scope.clone();
                s.transcript_display.messages.set_error(
                    &scope,
                    "sessionView.alerts.forkFailed.title",
                    "sessionView.alerts.forkFailed.message",
                    Some(fork.return_focus).filter(|_| here),
                );
            }
            _ => (),
        }
    }
    changed
}
