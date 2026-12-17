use codenomad_client::live_voice::LiveVoiceTranscriptRole;

use super::{LiveVoice, TranscriptRole, TranscriptRow};

const MAX_TRANSCRIPT_ROWS: usize = 96;
const MAX_ROW_CHARS: usize = 4096;

impl LiveVoice {
    pub(super) fn append_row(
        &mut self,
        role: TranscriptRole,
        text: String,
        finalized: bool,
        item_id: Option<String>,
    ) {
        let clipped: String = text.chars().take(MAX_ROW_CHARS).collect();
        let id = self.next_row_id;
        self.next_row_id = self.next_row_id.wrapping_add(1);
        self.transcript.push(TranscriptRow {
            id,
            role,
            text: clipped,
            finalized,
            item_id,
        });
        while self.transcript.len() > MAX_TRANSCRIPT_ROWS {
            self.transcript.remove(0);
        }
    }

    pub(super) fn apply_transcript(
        &mut self,
        role: LiveVoiceTranscriptRole,
        text: String,
        finalized: bool,
        item_id: Option<String>,
        replace: bool,
    ) {
        let role = match role {
            LiveVoiceTranscriptRole::User => TranscriptRole::User,
            LiveVoiceTranscriptRole::Assistant => TranscriptRole::Assistant,
        };
        if let Some(iid) = item_id.as_deref()
            && let Some(row) = self
                .transcript
                .iter_mut()
                .rev()
                .find(|r| r.item_id.as_deref() == Some(iid) && r.role == role)
        {
            if replace {
                row.text = text.chars().take(MAX_ROW_CHARS).collect();
            } else if !text.is_empty() {
                let remaining = MAX_ROW_CHARS.saturating_sub(row.text.chars().count());
                if remaining > 0 {
                    row.text.extend(text.chars().take(remaining));
                }
            }
            if finalized {
                row.finalized = true;
            }
            return;
        }
        if item_id.is_none()
            && let Some(last) = self.transcript.last_mut()
            && last.role == role
            && !last.finalized
            && last.item_id.is_none()
        {
            if replace {
                last.text = text.chars().take(MAX_ROW_CHARS).collect();
            } else if !text.is_empty() {
                let remaining = MAX_ROW_CHARS.saturating_sub(last.text.chars().count());
                if remaining > 0 {
                    last.text.extend(text.chars().take(remaining));
                }
            }
            if finalized {
                last.finalized = true;
            }
            return;
        }
        if text.trim().is_empty() && finalized {
            return;
        }
        self.append_row(role, text, finalized, item_id);
        self.order_transcript();
    }

    pub(super) fn order_item(&mut self, id: String, previous: Option<Option<String>>) {
        let Some(rt) = &mut self.runtime else {
            return;
        };
        let order = &mut rt.item_order;
        let current = order.iter().position(|item| item == &id);
        if let Some(index) = current {
            if previous.is_none() {
                return;
            }
            order.remove(index);
        }
        let index = match previous {
            None => order.len(),
            Some(None) => 0,
            Some(Some(prev)) => match order.iter().position(|item| item == &prev) {
                Some(i) => i + 1,
                None => {
                    let index = current.unwrap_or(order.len());
                    order.insert(index, prev);
                    index + 1
                }
            },
        };
        order.insert(index, id);
        order.drain(..order.len().saturating_sub(MAX_TRANSCRIPT_ROWS));
        self.order_transcript();
    }

    // Order can arrive before or after the text. Leave local markers and unlinked rows in place
    // unless a late transcript belongs ahead of a row already on screen.
    fn order_transcript(&mut self) {
        let Some(rt) = &self.runtime else {
            return;
        };
        let mut before = self.transcript.len();
        for id in rt.item_order.iter().rev() {
            if let Some(index) = self
                .transcript
                .iter()
                .position(|r| r.item_id.as_ref() == Some(id))
            {
                if index > before {
                    self.transcript[before..=index].rotate_right(1);
                } else {
                    before = index;
                }
            }
        }
    }
}
