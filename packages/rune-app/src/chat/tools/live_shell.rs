//! Incremental live output reads for expanded root running shell/bash tool cards.
//!
//! Root session cards only: child-session cards can run in another directory, and
//! composer `!` shell commands are left unchanged. Reads continue while the card is scrolled
//! away or folded in a tool group: one small request a second, only while a command runs.
use super::{Tool, shell, tool_key};
use crate::{
    Phase, State,
    backend::Backend,
    content::Part,
    history::Row,
    platform,
    settings::{self, TranscriptRow},
};
use codenomad_client::{
    Receiver, Sender, TryRecvError,
    background_shells::{ShellOutput, ShellOutputError, append_shell_output, tail_shell_output},
    bounded,
    history::valid_id,
};
use rune::Tx;
use std::collections::VecDeque;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

const POLL_INTERVAL_SECS: f64 = 1.0;
const MAX_ERROR_BACKOFF_SECS: f64 = 30.0;
const PAGE_LIMIT_BYTES: usize = 128 * 1024;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_CARDS: usize = 8;

type OutputReadFlight = (Sender<()>, Receiver<Result<ShellOutput, ShellOutputError>>);

#[derive(Default)]
struct Entry {
    key: String,
    shell_id: String,
    output: String,
    cursor: u64,
    version: u64,
    read: Option<OutputReadFlight>,
    next_at: f64,
    failures: u32,
    unavailable: bool,
}

impl Entry {
    fn cancel_read(&mut self) {
        self.read = None;
        self.failures = 0;
        self.next_at = 0.0;
    }

    fn drain_read(&mut self, now: f64) -> bool {
        let Some(outcome) = self.read.as_ref().map(|(_, rx)| rx.try_recv()) else {
            return false;
        };
        match outcome {
            Ok(Ok(chunk)) => {
                self.read = None;
                self.failures = 0;
                self.cursor = chunk.cursor;
                self.next_at = now + POLL_INTERVAL_SECS;
                if !chunk.output.is_empty() {
                    let (next_out, _) =
                        append_shell_output(&self.output, &chunk.output, MAX_OUTPUT_BYTES);
                    if next_out != self.output {
                        self.output = next_out;
                        self.version = self.version.wrapping_add(1);
                        return true;
                    }
                }
            }
            Ok(Err(ShellOutputError::Unavailable)) => {
                self.read = None;
                self.unavailable = true;
            }
            Ok(Err(ShellOutputError::Transient)) => {
                self.read = None;
                self.failures = self.failures.saturating_add(1);
                let shift = self.failures.clamp(1, 5);
                self.next_at =
                    now + (POLL_INTERVAL_SECS * (1u64 << shift) as f64).min(MAX_ERROR_BACKOFF_SECS);
            }
            Err(TryRecvError::Closed) => {
                self.read = None;
                self.next_at = now + POLL_INTERVAL_SECS;
            }
            Err(TryRecvError::Empty) => {}
        }
        false
    }
}

#[derive(Default)]
pub(in crate::chat) struct LiveShells {
    bind_gen: u64,
    entries: VecDeque<Entry>,
}

fn can_poll(s: &State) -> bool {
    crate::timeline::conversation_shown(s)
        && !s.history_detached
        && !s.stream_offline
        && matches!(s.phase, Phase::Ready | Phase::Streaming)
}

fn valid_session_dir(b: &Backend) -> Option<&str> {
    valid_id(&b.workspace)
        .then(|| b.session_directory.as_deref())
        .flatten()
        .filter(|d| !d.trim().is_empty() && !d.contains('\0'))
}

fn card_output_expanded(s: &State, message: &str, tool: &Tool, key: &str) -> bool {
    let active = crate::chat::search_hit::query(
        s,
        message,
        codenomad_client::search::Kind::Tool,
        tool.part_index,
    )
    .is_some_and(|q| q.active);
    let default = settings::transcript_mode(s, TranscriptRow::tool(&tool.name)) == "expanded";
    active || s.transcript_display.expanded(key, default)
}

fn find_tool<'a>(messages: &'a [Row], key: &str) -> Option<&'a Tool> {
    let rest = key.strip_prefix("tool-")?;
    messages.iter().rev().find_map(|row| {
        rest.strip_prefix(&row.id)?
            .starts_with(':')
            .then(|| {
                row.parts.iter().find_map(|part| match part {
                    Part::Tool(t) if tool_key(&row.id, &t.id) == key => Some(t.as_ref()),
                    _ => None,
                })
            })
            .flatten()
    })
}

fn spawn_read(
    backend: &Backend,
    dir: &str,
    shell_id: &str,
    cursor: u64,
    reads: &platform::reads::Reads,
    wake: &rune::Waker,
) -> OutputReadFlight {
    let (cancel_tx, cancel_rx) = bounded(1);
    let (out_tx, rx) = bounded(1);
    let (backend, dir, shell_id) = (backend.clone(), dir.to_owned(), shell_id.to_owned());
    let (reads, wake) = (reads.clone(), wake.clone());
    platform::spawn(async move {
        let Some(_permit) = reads.visible(&cancel_rx).await else {
            return;
        };
        let Some(outcome) = platform::reads::cancellable(
            &cancel_rx,
            backend.background_shell_output(&dir, &shell_id, cursor, Some(PAGE_LIMIT_BYTES)),
        )
        .await
        else {
            return;
        };
        if cancel_rx.try_recv().is_err() {
            let _ = out_tx
                .send(outcome.map_err(|err| ShellOutputError::from_error(&err)))
                .await;
            wake();
        }
    });
    (cancel_tx, rx)
}

impl LiveShells {
    pub(in crate::chat) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(in crate::chat) fn text(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.key == key && !e.output.is_empty())
            .map(|e| e.output.as_str())
    }

    /// The newest live text that fits the card's display `limit` with its command. The card shows
    /// the start of a longer text, which would hide everything that arrives after it.
    pub(super) fn tail(&self, key: &str, tool: &Tool, limit: usize) -> Option<&str> {
        let command = shell::output(tool)
            .iter()
            .flat_map(|part| part.encode_utf16())
            .count();
        let text = self.text(key)?;
        // A byte count never understates UTF-16 units; 2 leaves room for the separating newline.
        let tail = tail_shell_output(text, limit.saturating_sub(command + 2));
        Some(match tail.split_once('\n') {
            Some((_, lines)) if tail.len() < text.len() && !lines.trim().is_empty() => lines,
            _ => tail,
        })
    }

    pub(in crate::chat) fn card_version(&self, key: &str) -> Option<u64> {
        self.entries
            .iter()
            .find(|e| e.key == key && !e.output.is_empty())
            .map(|e| e.version)
    }

    pub(in crate::chat) fn retained_bytes(&self) -> usize {
        self.entries.iter().fold(0usize, |total, e| {
            total
                .saturating_add(e.key.len())
                .saturating_add(e.shell_id.len())
                .saturating_add(e.output.len())
                .saturating_add(size_of::<Entry>())
        })
    }

    pub(in crate::chat) fn reconcile_authoritative(&mut self, messages: &[Row]) {
        self.reconcile(messages, true);
    }

    fn reconcile(&mut self, messages: &[Row], authoritative: bool) -> bool {
        let mut dropped_text = false;
        self.entries.retain_mut(|e| {
            let keep = match find_tool(messages, &e.key) {
                Some(tool) if tool.status == "running" && tool.ended.is_none() => {
                    shell::native_output(tool).is_empty()
                        && shell::shell_id(tool) == Some(e.shell_id.as_str())
                }
                Some(tool) => {
                    e.cancel_read();
                    // Keep last live text across pending backfill (`Fit::Settled`) until
                    // final output or an authoritative message/sync arrives.
                    !authoritative
                        && tool.error.is_empty()
                        && shell::native_output(tool).is_empty()
                        && !e.output.is_empty()
                }
                None => false,
            };
            if !keep {
                dropped_text |= !e.output.is_empty();
            }
            keep
        });
        dropped_text
    }

    fn ensure_entry(&mut self, key: String, shell_id: String) -> &mut Entry {
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            if self.entries[pos].shell_id != shell_id {
                self.entries[pos] = Entry {
                    key,
                    shell_id,
                    ..Entry::default()
                };
            }
            return &mut self.entries[pos];
        }
        self.entries.push_back(Entry {
            key,
            shell_id,
            ..Entry::default()
        });
        let last = self.entries.len() - 1;
        &mut self.entries[last]
    }

    pub(in crate::chat) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
        let bind_gen = s.transcript_display.pictures.bind_gen();
        let backend_dir = can_poll(s)
            .then(|| s.transcript_display.pictures.backend())
            .flatten()
            .and_then(|b| valid_session_dir(b).map(|d| (b.clone(), d.to_owned())));
        let mut eligible = Vec::new();
        if backend_dir.is_some() {
            for row in s.messages.iter().rev() {
                for part in &row.parts {
                    let Part::Tool(tool) = part else { continue };
                    let Some(shell_id) = (shell::matches(tool)
                        && tool.status == "running"
                        && tool.ended.is_none()
                        && shell::native_output(tool).is_empty())
                    .then(|| shell::shell_id(tool))
                    .flatten() else {
                        continue;
                    };
                    let key = tool_key(&row.id, &tool.id);
                    if eligible.len() < MAX_CARDS && card_output_expanded(s, &row.id, tool, &key) {
                        eligible.push((key, shell_id.to_owned()));
                    }
                }
            }
        }
        let (reads, wake) = (s.reads.clone(), s.wake.clone());
        let mut changed = false;
        {
            let live = &mut s.transcript_display.live_shells;
            if live.bind_gen != bind_gen {
                changed |= live.entries.iter().any(|e| !e.output.is_empty());
                live.entries.clear();
                live.bind_gen = bind_gen;
            }
            changed |= live.reconcile(&s.messages, false);
            if let Some((backend, directory)) = backend_dir {
                for entry in &mut live.entries {
                    if !eligible.iter().any(|(key, _)| key == &entry.key) {
                        entry.cancel_read();
                    }
                }
                let added = eligible
                    .iter()
                    .filter(|(key, _)| !live.entries.iter().any(|e| key == &e.key))
                    .count();
                while live.entries.len() + added > MAX_CARDS
                    && let Some(idle) = live
                        .entries
                        .iter()
                        .position(|e| !eligible.iter().any(|(key, _)| key == &e.key))
                    && let Some(evicted) = live.entries.remove(idle)
                {
                    changed |= !evicted.output.is_empty();
                }
                let mut earliest_due: Option<f64> = None;
                for (key, shell_id) in eligible {
                    let entry = live.ensure_entry(key, shell_id);
                    if entry.unavailable {
                        continue;
                    }
                    changed |= entry.drain_read(now);
                    if entry.unavailable || entry.read.is_some() {
                        continue;
                    }
                    if now >= entry.next_at {
                        entry.read = Some(spawn_read(
                            &backend,
                            &directory,
                            &entry.shell_id,
                            entry.cursor,
                            &reads,
                            &wake,
                        ));
                    } else {
                        earliest_due =
                            Some(earliest_due.map_or(entry.next_at, |d| d.min(entry.next_at)));
                    }
                }
                if let Some(due) = earliest_due {
                    tx.wake_at(due);
                }
            } else {
                for entry in &mut live.entries {
                    entry.cancel_read();
                }
            }
        }
        if changed {
            s.transcript_display.note_in_place_row_update();
            s.transcript_display.note_group_neutral_delta();
            s.transcript_display
                .reading_mut()
                .note_content_layout_change();
            s.revision += 1;
        }
        changed
    }
}
