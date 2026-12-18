use super::super::{
    COPY_BUDGET, Children, CopyKey, CopyRevocation, ReportCopy, ReportCopyKey, ToolCopyKey,
};
use super::CopySource;
use super::fetch::{copy_child_steps_bounded, with_timeout};
use crate::State;
use codenomad_client::bounded;

impl Children {
    pub(in crate::chat) fn copy_prompt(
        s: &mut State,
        row: crate::history::Row,
        digest: [u8; 32],
        tx: &mut rune::Tx,
    ) {
        let key = CopyKey::Prompt {
            id: row.id.clone(),
            digest,
        };
        if Self::commit_ready_copy(s, &key, tx)
            || matches!(&s.transcript_display.children.report_copy,
                ReportCopy::Loading { key: current, guard, .. }
                    if current == &key && guard.current(s, &key))
        {
            return;
        }
        let Some(backend) = s.transcript_display.messages.backend().cloned() else {
            s.transcript_display.children.cancel_copy();
            return;
        };
        let source = CopySource::Prompt {
            fence: Box::new(backend.history_fence()),
            session: backend.session.clone(),
            directory: backend.session_directory.clone(),
        };
        let (out, rx) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        Self::begin_copy(s, tx, key, source, None, cancel, rx);
        let reads = s.reads.clone();
        let wake = s.wake.clone();
        crate::platform::spawn(async move {
            crate::platform::reads::cancellable(&cancelled, async {
                let text = with_timeout(COPY_BUDGET, async {
                    let _slot = reads.visible(&cancelled).await?;
                    backend.user_message_text(&row).await.ok()
                })
                .await;
                if out.send(text).await.is_ok() {
                    wake();
                }
            })
            .await;
        });
    }

    pub(in crate::chat::tools) fn copy_report(
        s: &mut State,
        key: ReportCopyKey,
        tx: &mut rune::Tx,
    ) {
        let lease = s.transcript_display.children.card_lease(&key.key);
        let copy_key = CopyKey::Report(key.clone());
        let Some((watch_rx, settlement)) = s
            .transcript_display
            .children
            .backend
            .as_ref()
            .and_then(|b| b.watch_child(&key.parent))
        else {
            s.transcript_display.children.report_copy = ReportCopy::Failed { key: copy_key };
            return;
        };
        let rev_before = settlement.revocation_gen();
        let Some((cancel, rx)) =
            Self::fetch_report(s, &key, Some((settlement.clone(), rev_before)))
        else {
            s.transcript_display.children.report_copy = ReportCopy::Failed { key: copy_key };
            return;
        };
        let revocation = CopyRevocation {
            _rx: watch_rx,
            settlement,
            rev_before,
        };
        Self::begin_copy(
            s,
            tx,
            copy_key,
            CopySource::Child(revocation),
            lease,
            cancel,
            rx,
        );
    }

    pub(in crate::chat::tools) fn copy_tool_section(
        s: &mut State,
        key: ToolCopyKey,
        tx: &mut rune::Tx,
    ) {
        let lease = s.transcript_display.children.card_lease(&key.key);
        let copy_key = CopyKey::ToolSection(key.clone());
        if matches!(&s.transcript_display.children.report_copy, ReportCopy::Loading { key: current, .. } if current == &copy_key)
        {
            return;
        }
        let Some((watch_rx, settlement)) = s
            .transcript_display
            .children
            .backend
            .as_ref()
            .and_then(|b| b.watch_child(&key.child))
        else {
            s.transcript_display.children.report_copy = ReportCopy::Failed { key: copy_key };
            return;
        };
        let rev_before = settlement.revocation_gen();
        let Some((cancel, rx)) =
            Self::fetch_tool_section(s, &key, Some((settlement.clone(), rev_before)))
        else {
            s.transcript_display.children.report_copy = ReportCopy::Failed { key: copy_key };
            return;
        };
        let revocation = CopyRevocation {
            _rx: watch_rx,
            settlement,
            rev_before,
        };
        Self::begin_copy(
            s,
            tx,
            copy_key,
            CopySource::Child(revocation),
            lease,
            cancel,
            rx,
        );
    }

    pub(in crate::chat::tools) fn copy_steps(
        s: &mut State,
        key: String,
        parent: Option<String>,
        child: String,
        tx: &mut rune::Tx,
    ) {
        let lease = s.transcript_display.children.card_lease(&key);
        let copy_key = CopyKey::Steps {
            key,
            parent: parent.clone(),
            child: child.clone(),
        };
        if matches!(&s.transcript_display.children.report_copy, ReportCopy::Loading { key: current, .. } if current == &copy_key)
        {
            return;
        }
        let Some(backend) = s.transcript_display.children.backend.clone() else {
            s.transcript_display.children.report_copy = ReportCopy::Failed { key: copy_key };
            return;
        };
        let Some((watch_rx, settlement)) = backend.watch_child(&child) else {
            s.transcript_display.children.report_copy = ReportCopy::Failed { key: copy_key };
            return;
        };
        let rev_before = settlement.revocation_gen();
        let task_settlement = settlement.clone();
        let revocation = CopyRevocation {
            _rx: watch_rx,
            settlement,
            rev_before,
        };
        let (out, rx) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        Self::begin_copy(
            s,
            tx,
            copy_key,
            CopySource::Child(revocation),
            lease,
            cancel,
            rx,
        );
        let wake = s.wake.clone();
        let reads = s.reads.clone();
        crate::platform::spawn(async move {
            crate::platform::reads::cancellable(&cancelled, async {
                let expected_parent = parent.as_deref().unwrap_or(&backend.session);
                let body = with_timeout(
                    COPY_BUDGET,
                    copy_child_steps_bounded(
                        &backend,
                        &reads,
                        &cancelled,
                        &child,
                        expected_parent,
                        &task_settlement,
                        rev_before,
                    ),
                )
                .await;
                if out.send(body).await.is_ok() {
                    wake();
                }
            })
            .await;
        });
    }
}
