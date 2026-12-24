use super::forms::GlobalFormsScan;
use super::pending_accumulator::{
    PendingRequestsBatchOutcome, PendingRequestsOutcome, PendingScanAccumulator,
    split_pending_request_batches_capped,
};
use crate::backend::{Backend, read_json_limited};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

impl Backend {
    async fn pending_requests_batch(
        &self,
        batch: &[String],
        deadline: crate::runtime::Instant,
        server_timeout: &AtomicBool,
    ) -> PendingRequestsBatchOutcome {
        let now = crate::runtime::Instant::now();
        let timeout = deadline.saturating_duration_since(now);
        if timeout.is_zero() {
            return PendingRequestsBatchOutcome::Failed { timed_out: true };
        }
        let query: Vec<(&str, &str)> = batch
            .iter()
            .map(|dir| ("directories", dir.as_str()))
            .collect();
        let response = match self
            .client
            .get(format!(
                "{}api/workspaces/{}/pending-requests",
                self.base, self.workspace
            ))
            .query(&query)
            .timeout(timeout)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(err) => {
                let timed_out = err.is_timeout()
                    || deadline
                        .saturating_duration_since(crate::runtime::Instant::now())
                        .is_zero();
                return PendingRequestsBatchOutcome::Failed { timed_out };
            }
        };
        let status = response.status();
        if matches!(status.as_u16(), 404 | 405 | 501) {
            return PendingRequestsBatchOutcome::Unsupported;
        }
        if status.as_u16() == 503 {
            let body = read_json_limited(response, 4096).await.unwrap_or_default();
            let timed_out = body["code"] == "timeout";
            server_timeout.fetch_or(timed_out, Relaxed);
            return PendingRequestsBatchOutcome::Failed { timed_out };
        }
        if !status.is_success() {
            return PendingRequestsBatchOutcome::Failed { timed_out: false };
        }
        let Ok(mut body) = read_json_limited(response, 4 * 1024 * 1024).await else {
            let timed_out = deadline
                .saturating_duration_since(crate::runtime::Instant::now())
                .is_zero();
            return PendingRequestsBatchOutcome::Failed { timed_out };
        };
        if body["supported"] == false {
            return PendingRequestsBatchOutcome::Unsupported;
        }
        if body["supported"] != true {
            return PendingRequestsBatchOutcome::Failed { timed_out: false };
        }
        let Some(Value::Array(entries)) = body.get_mut("directories").map(Value::take) else {
            return PendingRequestsBatchOutcome::Failed { timed_out: false };
        };
        PendingRequestsBatchOutcome::Entries(entries)
    }

    pub(super) async fn pending_requests_global_forms(
        &self,
        directories: &[String],
        all_dirs_fit: bool,
        deadline: crate::runtime::Instant,
    ) -> PendingRequestsOutcome {
        const PENDING_REQUESTS_CONCURRENCY: usize = 4;
        const MAX_SPLIT_RPCS: usize = 32;
        const MAX_CONSECUTIVE_SINGLETON_FAILURES: usize = 4;
        const MAX_SINGLE_BATCH_TIMEOUT: Duration = Duration::from_secs(5);
        const MIN_SINGLE_BATCH_TIMEOUT: Duration = Duration::from_millis(250);
        if directories.is_empty() {
            return PendingRequestsOutcome::Unsupported;
        }
        let saved = self.client.pending_scan_state(&self.workspace);
        let start_offset = saved.cursor % directories.len();
        let mut learned_batch_size = saved.max_batch_size;
        let ordered: Vec<String> = if start_offset == 0 {
            directories.to_vec()
        } else {
            directories[start_offset..]
                .iter()
                .chain(&directories[..start_offset])
                .cloned()
                .collect()
        };

        // Reconstruct any carried-forward unfinished splits from the previous sweep (filtering
        // removed worktrees and re-chunking to `learned_batch_size` if known), then interleave
        // them with fresh rotated batches so a persistently slow split can never starve later worktrees.
        let mut carried_dirs: Vec<String> = Vec::new();
        let mut carried_queue: std::collections::VecDeque<(usize, Vec<String>, bool)> =
            std::collections::VecDeque::new();
        for split in saved.pending_splits {
            let mut filtered: Vec<String> = Vec::new();
            for dir in split {
                let Some(canonical) = ordered
                    .iter()
                    .find(|known| crate::same_server_path(known, &dir))
                else {
                    continue;
                };
                if !carried_dirs
                    .iter()
                    .any(|seen| crate::same_server_path(seen, canonical))
                {
                    carried_dirs.push(canonical.clone());
                    filtered.push(canonical.clone());
                }
            }
            if !filtered.is_empty() {
                for chunk in split_pending_request_batches_capped(&filtered, learned_batch_size) {
                    let pos = ordered
                        .iter()
                        .position(|d| crate::same_server_path(d, &chunk[0]))
                        .unwrap_or(0);
                    carried_queue.push_back((pos, chunk, true));
                }
            }
        }
        let remaining_ordered: Vec<(usize, String)> = ordered
            .iter()
            .enumerate()
            .filter(|(_, dir)| {
                !carried_dirs
                    .iter()
                    .any(|seen| crate::same_server_path(seen, dir))
            })
            .map(|(idx, dir)| (idx, dir.clone()))
            .collect();
        let mut fresh_queue: std::collections::VecDeque<(usize, Vec<String>, bool)> =
            std::collections::VecDeque::new();
        if !remaining_ordered.is_empty() {
            let rem_dirs: Vec<String> = remaining_ordered.iter().map(|(_, d)| d.clone()).collect();
            let mut cursor = 0usize;
            for chunk in split_pending_request_batches_capped(&rem_dirs, learned_batch_size) {
                let start_pos = remaining_ordered
                    .get(cursor)
                    .map(|(pos, _)| *pos)
                    .unwrap_or(0);
                cursor += chunk.len();
                fresh_queue.push_back((start_pos, chunk, false));
            }
        }
        let mut pending_batches: std::collections::VecDeque<(usize, Vec<String>, bool)> =
            std::collections::VecDeque::with_capacity(carried_queue.len() + fresh_queue.len());
        let fresh_first = learned_batch_size.is_none();
        while !carried_queue.is_empty() || !fresh_queue.is_empty() {
            if fresh_first {
                if let Some(item) = fresh_queue.pop_front() {
                    pending_batches.push_back(item);
                }
                if let Some(item) = carried_queue.pop_front() {
                    pending_batches.push_back(item);
                }
            } else {
                if let Some(item) = carried_queue.pop_front() {
                    pending_batches.push_back(item);
                }
                if let Some(item) = fresh_queue.pop_front() {
                    pending_batches.push_back(item);
                }
            }
        }
        let Some((first_start, first_batch, first_was_split)) = pending_batches.pop_front() else {
            return PendingRequestsOutcome::Unsupported;
        };

        // A server that ran out of time itself would not answer a smaller batch sooner: its
        // answer spends the sweep's budget, and what is unread waits for the next sweep.
        let server_timeout = AtomicBool::new(false);
        let batch_rpc_deadline = move |has_other_work: bool| -> crate::runtime::Instant {
            let now = crate::runtime::Instant::now();
            let remaining = deadline.saturating_duration_since(now);
            if !has_other_work || remaining.is_zero() {
                return deadline;
            }
            let cap = (remaining / 3)
                .max(MIN_SINGLE_BATCH_TIMEOUT)
                .min(MAX_SINGLE_BATCH_TIMEOUT)
                .min(remaining);
            now + cap
        };

        let first_has_other = !pending_batches.is_empty() || first_batch.len() > 1;
        let first_outcome = self
            .pending_requests_batch(
                &first_batch,
                batch_rpc_deadline(first_has_other),
                &server_timeout,
            )
            .await;
        let mut deadline = deadline;
        if server_timeout.load(Relaxed) {
            deadline = crate::runtime::Instant::now();
        }
        if matches!(first_outcome, PendingRequestsBatchOutcome::Unsupported) {
            // Preserve the numeric scan cursor so the legacy `/form` fallback continues rotating
            // past the first 16 worktrees across successive unsupported probes.
            self.client.clear_pending_splits(&self.workspace);
            return PendingRequestsOutcome::Unsupported;
        }

        let mut acc = PendingScanAccumulator::new(&self.session, all_dirs_fit);
        // Depth-first stack of failed multi-directory batches so we drill ONE oversized batch
        // all the way down to a readable size (down to singletons in log2(16)*2 = 8 RPCs)
        // instead of burning the split budget on size-8 halves across different batches.
        let mut split_stack: Vec<(usize, Vec<String>)> = Vec::new();
        let mut split_rpcs = 0usize;
        let mut consecutive_singleton_failures = 0usize;
        // Smallest sub-batch size where BOTH halves failed — distinguishes a systematic batch
        // payload limit (e.g. 4 MiB cap) from a single broken worktree inside a healthy batch.
        let mut min_both_failed_len: Option<usize> = None;

        let rechunk_queues =
            |limit: usize,
             stack: &mut Vec<(usize, Vec<String>)>,
             queue: &mut std::collections::VecDeque<(usize, Vec<String>, bool)>| {
                // Move remaining stack entries into smaller chunks at the front of `queue` so the
                // concurrent wave loop processes them immediately at the learned working size.
                let mut drained_stack = Vec::new();
                while let Some((st, batch)) = stack.pop() {
                    let mut offset = 0usize;
                    for chunk in split_pending_request_batches_capped(&batch, Some(limit)) {
                        let c_len = chunk.len();
                        drained_stack.push((st + offset, chunk, true));
                        offset += c_len;
                    }
                }
                for item in drained_stack.into_iter().rev() {
                    queue.push_front(item);
                }
                let old_queue: Vec<_> = queue.drain(..).collect();
                for (st, batch, from_split) in old_queue {
                    if batch.len() > limit {
                        let mut offset = 0usize;
                        for chunk in split_pending_request_batches_capped(&batch, Some(limit)) {
                            let c_len = chunk.len();
                            queue.push_back((st + offset, chunk, from_split));
                            offset += c_len;
                        }
                    } else {
                        queue.push_back((st, batch, from_split));
                    }
                }
            };

        let first_budget_exhausted = deadline
            .saturating_duration_since(crate::runtime::Instant::now())
            .is_zero();
        let mut stopped_early = false;
        let mut defer_splits_until_main_done = false;
        let mut carried_unsplit: Vec<(usize, Vec<String>)> = Vec::new();
        match first_outcome {
            PendingRequestsBatchOutcome::Entries(_) => {
                acc.record_attempted(&first_batch);
                acc.ingest_batch(first_start, first_outcome);
            }
            PendingRequestsBatchOutcome::Failed { timed_out: true } if first_budget_exhausted => {
                stopped_early = true;
                acc.all_ok = false;
                acc.first_incomplete_pos = Some(
                    acc.first_incomplete_pos
                        .map_or(first_start, |p| p.min(first_start)),
                );
                if first_was_split {
                    carried_unsplit.push((first_start, first_batch.clone()));
                }
            }
            PendingRequestsBatchOutcome::Failed { timed_out } if first_batch.len() > 1 => {
                split_stack.push((first_start, first_batch.clone()));
                if timed_out && !pending_batches.is_empty() {
                    defer_splits_until_main_done = true;
                }
            }
            PendingRequestsBatchOutcome::Failed { .. } => {
                consecutive_singleton_failures += 1;
                acc.record_attempted(&first_batch);
                acc.ingest_batch(first_start, first_outcome);
            }
            PendingRequestsBatchOutcome::Unsupported => unreachable!(),
        }

        let mut run_main = !stopped_early;
        loop {
            while !defer_splits_until_main_done
                && !split_stack.is_empty()
                && split_rpcs + 2 <= MAX_SPLIT_RPCS
                && consecutive_singleton_failures < MAX_CONSECUTIVE_SINGLETON_FAILURES
                && acc.out.len() < 128
                && !deadline
                    .saturating_duration_since(crate::runtime::Instant::now())
                    .is_zero()
            {
                let Some((sub_start, batch)) = split_stack.pop() else {
                    break;
                };
                let mid = batch.len() / 2;
                let left = batch[..mid].to_vec();
                let right = batch[mid..].to_vec();
                let halves = vec![(sub_start, left), (sub_start + mid, right)];
                split_rpcs += 2;
                let has_more_after =
                    !pending_batches.is_empty() || !split_stack.is_empty() || mid > 1;
                let rpc_deadline = batch_rpc_deadline(has_more_after);
                let wave: Vec<_> = halves
                    .iter()
                    .map(|(_, sub)| self.pending_requests_batch(sub, rpc_deadline, &server_timeout))
                    .collect();
                let outcomes = crate::runtime::join_all(wave).await;
                if server_timeout.load(Relaxed) {
                    deadline = crate::runtime::Instant::now();
                }
                let split_budget_exhausted = deadline
                    .saturating_duration_since(crate::runtime::Instant::now())
                    .is_zero();
                let mut tightened_to: Option<usize> = None;
                let mut failed_halves: Vec<(usize, Vec<String>)> = Vec::new();
                let mut failed_count = 0usize;
                let mut any_timed_out = false;
                let mut max_failed_half_len = 0usize;
                let mut min_ok_len: Option<usize> = None;
                for ((h_start, h_batch), outcome) in halves.into_iter().zip(outcomes) {
                    if matches!(outcome, PendingRequestsBatchOutcome::Unsupported) {
                        self.client.clear_pending_splits(&self.workspace);
                        return PendingRequestsOutcome::Unsupported;
                    }
                    match outcome {
                        PendingRequestsBatchOutcome::Entries(_) => {
                            consecutive_singleton_failures = 0;
                            let ok_len = h_batch.len();
                            min_ok_len = Some(min_ok_len.map_or(ok_len, |prev| prev.min(ok_len)));
                            acc.record_attempted(&h_batch);
                            acc.ingest_batch(h_start, outcome);
                        }
                        PendingRequestsBatchOutcome::Failed { timed_out: true }
                            if split_budget_exhausted =>
                        {
                            stopped_early = true;
                            acc.all_ok = false;
                            any_timed_out = true;
                            carried_unsplit.push((h_start, h_batch));
                        }
                        PendingRequestsBatchOutcome::Failed { timed_out } => {
                            failed_count += 1;
                            any_timed_out |= timed_out;
                            max_failed_half_len = max_failed_half_len.max(h_batch.len());
                            if h_batch.len() > 1 {
                                failed_halves.push((h_start, h_batch));
                            } else {
                                consecutive_singleton_failures += 1;
                                acc.record_attempted(&h_batch);
                                acc.ingest_batch(
                                    h_start,
                                    PendingRequestsBatchOutcome::Failed { timed_out },
                                );
                            }
                        }
                        PendingRequestsBatchOutcome::Unsupported => unreachable!(),
                    }
                }
                if failed_count == 2 && !any_timed_out && max_failed_half_len > 1 {
                    min_both_failed_len = Some(
                        min_both_failed_len
                            .map_or(max_failed_half_len, |prev| prev.min(max_failed_half_len)),
                    );
                }
                if let (Some(ok_len), Some(both_failed)) = (min_ok_len, min_both_failed_len)
                    && ok_len < both_failed
                    && learned_batch_size.is_none_or(|prev| ok_len < prev)
                {
                    learned_batch_size = Some(ok_len);
                    tightened_to = Some(ok_len);
                }
                // Push failed halves right-then-left so the leftmost half pops first (depth-first).
                for failed in failed_halves.into_iter().rev() {
                    split_stack.push(failed);
                }
                if let Some(limit) = tightened_to {
                    rechunk_queues(limit, &mut split_stack, &mut pending_batches);
                }
                if any_timed_out && !pending_batches.is_empty() {
                    defer_splits_until_main_done = true;
                }
            }

            if !run_main {
                break;
            }
            if pending_batches.is_empty() {
                if defer_splits_until_main_done && !split_stack.is_empty() {
                    defer_splits_until_main_done = false;
                    run_main = false;
                    continue;
                }
                break;
            }
            if acc.out.len() >= 128
                || deadline
                    .saturating_duration_since(crate::runtime::Instant::now())
                    .is_zero()
            {
                stopped_early = true;
                acc.all_ok = false;
                if let Some((pos, _, _)) = pending_batches.front() {
                    acc.first_incomplete_pos.get_or_insert(*pos);
                }
                break;
            }

            let mut wave_batches = Vec::with_capacity(PENDING_REQUESTS_CONCURRENCY);
            while wave_batches.len() < PENDING_REQUESTS_CONCURRENCY {
                let Some(next) = pending_batches.pop_front() else {
                    break;
                };
                wave_batches.push(next);
            }
            let wave_has_other = !pending_batches.is_empty()
                || !split_stack.is_empty()
                || wave_batches.iter().any(|(_, b, _)| b.len() > 1);
            let rpc_deadline = batch_rpc_deadline(wave_has_other);
            let wave: Vec<_> = wave_batches
                .iter()
                .map(|(_, batch, _)| {
                    self.pending_requests_batch(batch, rpc_deadline, &server_timeout)
                })
                .collect();
            let outcomes = crate::runtime::join_all(wave).await;
            if server_timeout.load(Relaxed) {
                deadline = crate::runtime::Instant::now();
            }
            let wave_budget_exhausted = deadline
                .saturating_duration_since(crate::runtime::Instant::now())
                .is_zero();
            let mut failed_in_wave: Vec<(usize, Vec<String>)> = Vec::new();
            let mut wave_timed_out = false;
            for ((b_start, batch, from_split), outcome) in wave_batches.into_iter().zip(outcomes) {
                if matches!(outcome, PendingRequestsBatchOutcome::Unsupported) {
                    self.client.clear_pending_splits(&self.workspace);
                    return PendingRequestsOutcome::Unsupported;
                }
                match outcome {
                    PendingRequestsBatchOutcome::Entries(_) => {
                        consecutive_singleton_failures = 0;
                        acc.record_attempted(&batch);
                        acc.ingest_batch(b_start, outcome);
                    }
                    PendingRequestsBatchOutcome::Failed { timed_out: true }
                        if wave_budget_exhausted =>
                    {
                        stopped_early = true;
                        acc.all_ok = false;
                        acc.first_incomplete_pos =
                            Some(acc.first_incomplete_pos.map_or(b_start, |p| p.min(b_start)));
                        if from_split {
                            carried_unsplit.push((b_start, batch));
                        }
                    }
                    PendingRequestsBatchOutcome::Failed { timed_out } if batch.len() > 1 => {
                        wave_timed_out |= timed_out;
                        failed_in_wave.push((b_start, batch));
                    }
                    PendingRequestsBatchOutcome::Failed { timed_out } => {
                        consecutive_singleton_failures += 1;
                        acc.record_attempted(&batch);
                        acc.ingest_batch(
                            b_start,
                            PendingRequestsBatchOutcome::Failed { timed_out },
                        );
                    }
                    PendingRequestsBatchOutcome::Unsupported => unreachable!(),
                }
            }
            for failed in failed_in_wave.into_iter().rev() {
                split_stack.push(failed);
            }
            if wave_timed_out && !pending_batches.is_empty() {
                defer_splits_until_main_done = true;
            }
            if pending_batches.is_empty() {
                defer_splits_until_main_done = false;
                run_main = false;
            }
        }

        // Collect any unfinished splits (from `carried_unsplit`, `split_stack`, plus unconsumed
        // carried splits in `pending_batches`) so the next sweep resumes smaller units instead of
        // retrying a full 16-directory batch. If splitting bailed out because singletons
        // themselves are failing, record those batches as attempted instead of looping forever on
        // broken prefixes.
        let bailed_on_singleton_failures =
            consecutive_singleton_failures >= MAX_CONSECUTIVE_SINGLETON_FAILURES;
        let mut next_pending_splits: Vec<Vec<String>> = Vec::new();
        for (start, batch) in carried_unsplit {
            acc.all_ok = false;
            acc.first_incomplete_pos =
                Some(acc.first_incomplete_pos.map_or(start, |p| p.min(start)));
            next_pending_splits.push(batch);
        }
        while let Some((start, batch)) = split_stack.pop() {
            acc.all_ok = false;
            acc.first_incomplete_pos =
                Some(acc.first_incomplete_pos.map_or(start, |p| p.min(start)));
            if bailed_on_singleton_failures {
                acc.record_attempted(&batch);
            } else if batch.len() > 1 {
                let mid = batch.len() / 2;
                next_pending_splits.push(batch[..mid].to_vec());
                next_pending_splits.push(batch[mid..].to_vec());
            } else {
                next_pending_splits.push(batch);
            }
        }
        let first_unconsumed_non_split = pending_batches
            .iter()
            .find(|(_, _, from_split)| !*from_split)
            .map(|(pos, _, _)| *pos);
        for (start, batch, from_split) in pending_batches {
            if from_split {
                acc.all_ok = false;
                acc.first_incomplete_pos =
                    Some(acc.first_incomplete_pos.map_or(start, |p| p.min(start)));
                next_pending_splits.push(batch);
            }
        }

        let all_requested_scanned = directories.iter().all(|requested| {
            acc.scanned_directories
                .iter()
                .any(|scanned| crate::same_server_path(scanned, requested))
        });
        let complete = acc.any_batch_ok
            && acc.all_ok
            && all_requested_scanned
            && next_pending_splits.is_empty();
        if complete {
            self.client
                .set_pending_scan_state(&self.workspace, crate::http::PendingScanState::default());
        } else {
            let advance = if let Some(pos) = acc
                .truncated_directory
                .as_ref()
                .and_then(|dir| ordered.iter().position(|d| crate::same_server_path(d, dir)))
            {
                // Retry a partially collected directory first, but rotate past a full singleton.
                pos.max(1)
            } else if !acc.any_batch_ok && stopped_early {
                first_unconsumed_non_split.unwrap_or(0)
            } else if let Some(pos) = acc.first_incomplete_pos {
                if pos > 0 {
                    pos
                } else if !first_was_split && directories.len() > first_batch.len() {
                    first_batch.len()
                } else {
                    0
                }
            } else {
                0
            };
            let next_cursor = (start_offset + advance) % directories.len();
            self.client.set_pending_scan_state(
                &self.workspace,
                crate::http::PendingScanState {
                    cursor: next_cursor,
                    pending_splits: next_pending_splits.clone(),
                    max_batch_size: learned_batch_size,
                },
            );
        }
        if !acc.any_batch_ok && !stopped_early {
            return PendingRequestsOutcome::Failed;
        }
        PendingRequestsOutcome::Supported(GlobalFormsScan {
            forms: acc.out,
            complete,
            scanned_directories: acc.scanned_directories,
            scanned_unscoped_global: false,
            attempted_directories: acc.attempted_directories,
            external_item_directories: acc.external_item_directories,
            external_permissions: acc.ext_perms,
            external_permissions_known: acc.any_batch_ok,
            external_permissions_complete: complete && !acc.perms_truncated,
        })
    }
}
