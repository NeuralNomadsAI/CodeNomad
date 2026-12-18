use super::DraftSnapshot;
use crate::{State, backend::Backend, history::Row, platform};
use codenomad_client::{Receiver, Sender, backend::HistoryFence};

pub(in crate::chat) fn draft_snapshot(
    draft: &rune::TextEdit,
    composer: &crate::composer::Owner,
) -> DraftSnapshot {
    (
        draft.text.to_string(),
        composer.draft.attachments.clone(),
        composer.shell_mode,
    )
}

pub(crate) async fn read_revert(
    backend: &Backend,
    fence: &HistoryFence,
    cancelled: &Receiver<()>,
) -> codenomad_client::history::Result<Option<String>> {
    if !fence.is_current() {
        return Err("message action scope expired".into());
    }
    let boundary = platform::reads::cancellable(cancelled, backend.staged_revert())
        .await
        .ok_or("message read cancelled")??;
    if cancelled.is_closed() || !fence.is_current() {
        return Err("message action scope expired".into());
    }
    Ok(boundary)
}

pub(super) async fn stage_prompt(
    backend: &Backend,
    row: &Row,
    fence: &HistoryFence,
    cancelled: &Receiver<()>,
    reads: &platform::reads::Reads,
) -> codenomad_client::history::Result<(String, String)> {
    let text = platform::reads::cancellable(cancelled, async {
        let _slot = if row.truncated_user_digest().is_some() {
            Some(
                reads
                    .visible(cancelled)
                    .await
                    .ok_or("message read cancelled")?,
            )
        } else {
            None
        };
        if !fence.is_current() {
            return Err("message action scope expired".into());
        }
        backend.user_message_text(row).await
    })
    .await
    .ok_or("message read cancelled")??;
    backend
        .stage_message_revert(&row.id, fence, cancelled)
        .await?;
    if cancelled.is_closed() || !fence.placement_current() {
        return Err("message action scope expired".into());
    }
    Ok((row.id.clone(), text))
}

pub(crate) fn undo_last(
    s: &mut State,
    backend: &Backend,
    (cancel, cancelled): (Sender<()>, Receiver<()>),
) -> impl Future<Output = codenomad_client::history::Result<Option<(String, String)>>> + use<> {
    let rows = s.messages.clone();
    let reads = s.reads.clone();
    let backend = backend.clone();
    let fence = backend.history_fence();
    let owner = &mut s.transcript_display.messages;
    let confirmed = owner.confirmed_revert().map(str::to_owned);
    owner.track_revert_read(cancel);
    async move {
        let boundary = read_revert(&backend, &fence, &cancelled).await?;
        if confirmed.is_some() && confirmed != boundary {
            return Err("revert boundary changed".into());
        }
        // A broker-filtered window can omit the confirmed boundary entirely.
        let end = match boundary {
            None => rows.len(),
            Some(id) => match rows.iter().position(|row| row.id == id) {
                Some(index) => index,
                None if confirmed.is_some() => rows.len(),
                None => return Err("unconfirmed revert boundary outside history".into()),
            },
        };
        let Some(row) = rows[..end]
            .iter()
            .rfind(|row| row.role == "user" && !row.id.is_empty())
        else {
            return Ok(None);
        };
        stage_prompt(&backend, row, &fence, &cancelled, &reads)
            .await
            .map(Some)
    }
}
