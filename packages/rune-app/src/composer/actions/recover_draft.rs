use crate::{State, platform};
use codenomad_client::{Receiver, prompt_recovery::DraftCheck, runtime};
use rune::Tx;
use std::rc::Rc;

#[derive(Default)]
pub(super) struct Check {
    pending: Option<Pending>,
    result: Option<(String, DraftCheck)>,
}

struct Pending {
    id: String,
    scope: Rc<()>,
    running_revision: u64,
    reply: Receiver<DraftCheck>,
}

fn prompt_post_pending(s: &State, id: &str) -> bool {
    s.composer.pending()
        || s.workspace
            .as_ref()
            .is_some_and(|ui| ui.prompt_post_pending(id))
}

pub(in crate::composer) fn receipt(s: &State) -> Option<String> {
    s.composer.unconfirmed_id().map(str::to_owned).or_else(|| {
        s.workspace
            .as_ref()
            .and_then(|ui| ui.pending_prompt_ids().into_iter().next())
    })
}

pub(in crate::composer) fn enabled(s: &State, id: &str) -> bool {
    !prompt_post_pending(s, id) && s.composer.draft_check.pending.is_none()
}

pub(in crate::composer) fn status(s: &State, id: &str) -> Option<&'static str> {
    let check = &s.composer.draft_check;
    if check.pending.as_ref().is_some_and(|p| p.id == id) {
        return Some("promptInput.send.keepDraftChecking");
    }
    let (_, result) = check.result.as_ref().filter(|(attempt, _)| attempt == id)?;
    Some(match result {
        DraftCheck::Running => "promptInput.send.keepDraftRunning",
        DraftCheck::Found => "promptInput.send.keepDraftFound",
        DraftCheck::Failed => "promptInput.send.keepDraftFailed",
        DraftCheck::MissingWhileIdle => return None,
    })
}

pub(in crate::composer) fn start(s: &mut State, id: &str, tx: &mut Tx) {
    if receipt(s).as_deref() != Some(id) || !enabled(s, id) {
        return;
    }
    s.composer.draft_check.result = None;
    let Some(backend) = s.composer.picker.backend().cloned() else {
        show_result(s, id.to_owned(), DraftCheck::Failed, tx);
        return;
    };
    let (done, reply) = codenomad_client::bounded(1);
    s.composer.draft_check.pending = Some(Pending {
        id: id.into(),
        scope: s.input_scope.clone(),
        running_revision: s.composer.running_revision,
        reply,
    });
    let id = id.to_owned();
    let wake = s.wake.clone();
    platform::spawn(async move {
        if let Some(result) = runtime::until_closed(&done, backend.check_prompt_draft(&id)).await {
            let _ = done.try_send(result);
            wake();
        }
    });
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    crate::composer::shortcuts::clear_idle_escape_abort(s);
    let Some(pending) = &s.composer.draft_check.pending else {
        return false;
    };
    if !s.current_scope(&pending.scope) || receipt(s).as_deref() != Some(&pending.id) {
        s.composer.draft_check.pending = None;
        return true;
    }
    let outcome = match pending.reply.try_recv() {
        Ok(result) => result,
        Err(codenomad_client::TryRecvError::Empty) => return false,
        Err(codenomad_client::TryRecvError::Closed) => DraftCheck::Failed,
    };
    let id = pending.id.clone();
    let activity_current = s.composer.running_revision == pending.running_revision;
    s.composer.draft_check.pending = None;
    if outcome == DraftCheck::MissingWhileIdle && !prompt_post_pending(s, &id) {
        let release = s.workspace_hooks.composer().release_prompt;
        release(s, &id);
        s.composer.finish_unconfirmed(&id, false);
        if s.composer.is_optimistic(&id) {
            s.composer.clear_optimistic(Some(&id));
            crate::chat::reader::settle_bookmark(s, &id, None);
            s.messages.retain(|row| row.id != id);
            s.transcript_display.note_session_candidates_changed();
            s.revision += 1;
        }
        if activity_current && s.phase.running() {
            s.phase = super::send::optimistic_phase(&s.phase, false);
        }
        crate::composer::capture_workspace(s);
        tx.focus("composer", false);
        rune_theme_codenomad::layout::announce_alert(
            tx,
            crate::strings::t("promptInput.send.keepDraftWarning"),
        );
    } else {
        show_result(
            s,
            id,
            if outcome == DraftCheck::MissingWhileIdle {
                DraftCheck::Failed
            } else {
                outcome
            },
            tx,
        );
    }
    true
}

fn show_result(s: &mut State, id: String, result: DraftCheck, tx: &mut Tx) {
    s.composer.draft_check.result = Some((id.clone(), result));
    if let Some(key) = status(s, &id) {
        rune_theme_codenomad::layout::announce_alert(tx, crate::strings::t(key));
    }
}

#[cfg(test)]
#[test]
fn a_new_running_observation_wins_over_the_pending_idle_check() {
    use crate::{Phase, transport::Event};
    let mut s = crate::init();
    let id = "msg_unconfirmed";
    s.phase = Phase::Streaming;
    s.composer
        .restore_unconfirmed(super::UnconfirmedPrompt::locked(id.into()));
    let (done, reply) = codenomad_client::bounded(1);
    s.composer.draft_check.pending = Some(Pending {
        id: id.into(),
        scope: s.input_scope.clone(),
        running_revision: s.composer.running_revision,
        reply,
    });
    let (events, incoming) = codenomad_client::bounded(1);
    s.incoming = Some(incoming);
    done.try_send(DraftCheck::MissingWhileIdle).unwrap();
    events
        .try_send(Event::ObservedRunning {
            running: true,
            version: 1,
        })
        .unwrap();
    crate::chat::events::poll_chat(&mut s, 8);

    assert!(poll(&mut s, &mut Tx::default()));
    assert_eq!(s.composer.unconfirmed_id(), None);
    assert!(matches!(s.phase, Phase::Streaming));
}
