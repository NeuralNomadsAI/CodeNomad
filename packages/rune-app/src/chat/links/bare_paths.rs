//! Existence verification and bounded LRU directory cache for bare file paths in
//! session-bound Markdown prose and inline code spans.

use super::project;
use crate::{
    State, files, git,
    platform::{self, reads::cancellable},
};
use codenomad_client::{
    Receiver, Sender, bounded,
    files::{Entry, EntryKind},
    history::Result,
};
use rune_theme_codenomad::markdown::bare_paths::{CollectedBarePath, collect_markdown_candidates};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

pub(crate) const MAX_CACHE_ENTRIES: usize = 512;
pub(crate) const MAX_PARENTS_PER_BLOCK: usize = 64;
pub(crate) const MAX_PARENTS_PER_PASS: usize = 256;
pub(crate) const TTL_SECS: f64 = 30.0;
pub(crate) const LISTING_DEADLINE_SECS: f64 = 15.0;
pub(crate) const STREAMING_DEBOUNCE_SECS: f64 = 0.25;
const MAX_STREAMING_BLOCKS: usize = 128;
const CANDIDATES_CACHE_LIMIT: usize = 256;
const BLOCK_DEPS_LIMIT: usize = 512;

#[derive(Clone, Copy)]
enum BlockDep {
    None(u64),
    Tracked,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct CandidatesKey {
    len: usize,
    hash_a: u64,
    hash_b: u64,
    streaming: bool,
}

impl CandidatesKey {
    fn new(shown: &str, streaming: bool) -> Self {
        let mut a = DefaultHasher::new();
        shown.hash(&mut a);
        let mut b = DefaultHasher::new();
        0x9e37_79b9_7f4a_7c15_u64.hash(&mut b);
        shown.len().hash(&mut b);
        shown.as_bytes().hash(&mut b);
        Self {
            len: shown.len(),
            hash_a: a.finish(),
            hash_b: b.finish(),
            streaming,
        }
    }
}

#[derive(Default)]
struct CandidatesCache {
    entries: HashMap<CandidatesKey, Rc<[CollectedBarePath]>>,
    order: VecDeque<CandidatesKey>,
    #[cfg(test)]
    scans: usize,
}

impl CandidatesCache {
    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn get_or_collect(&mut self, shown: &str, streaming: bool) -> (Rc<[CollectedBarePath]>, u64) {
        let key = CandidatesKey::new(shown, streaming);
        if let Some(cached) = self.entries.get(&key) {
            return (Rc::clone(cached), key.hash_a);
        }
        #[cfg(test)]
        {
            self.scans += 1;
        }
        let collected: Rc<[CollectedBarePath]> =
            collect_markdown_candidates(shown, streaming).into();
        if self.entries.len() >= CANDIDATES_CACHE_LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, Rc::clone(&collected));
        self.order.push_back(key);
        (collected, key.hash_a)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ScopeKey {
    base: String,
    workspace: String,
    directory: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DirKey {
    base: String,
    workspace: String,
    directory: String,
    parent: String,
}

impl DirKey {
    fn matches_scope(&self, scope: &ScopeKey) -> bool {
        self.base == scope.base
            && self.workspace == scope.workspace
            && self.directory == scope.directory
    }
}

struct InFlight {
    id: u64,
    cancel: Sender<()>,
    started_at: f64,
}

struct CachedDir {
    entries: HashMap<String, EntryKind>,
    fetched_at: Option<f64>,
    flight: Option<InFlight>,
    last_used: u64,
}

struct StreamingDemand {
    source_hash: u64,
    due: Option<f64>,
    keys: Vec<DirKey>,
}

struct ListingOutcome {
    id: u64,
    key: DirKey,
    result: Result<Vec<Entry>>,
}

pub(in crate::chat) struct Cache {
    now: Option<f64>,
    tick: u64,
    next_flight_id: u64,
    dirs_generation: u64,
    active_scope: Option<ScopeKey>,
    pass_revision: u64,
    pass_parents: HashSet<DirKey>,
    dirs: HashMap<DirKey, CachedDir>,
    immediate: HashSet<DirKey>,
    streaming_blocks: HashMap<String, StreamingDemand>,
    block_deps: HashMap<String, BlockDep>,
    candidates: CandidatesCache,
    out: Sender<ListingOutcome>,
    incoming: Receiver<ListingOutcome>,
}

impl Default for Cache {
    fn default() -> Self {
        let (out, incoming) = bounded(128);
        Self {
            now: None,
            tick: 0,
            next_flight_id: 0,
            dirs_generation: 0,
            active_scope: None,
            pass_revision: 0,
            pass_parents: HashSet::new(),
            dirs: HashMap::new(),
            immediate: HashSet::new(),
            streaming_blocks: HashMap::new(),
            block_deps: HashMap::new(),
            candidates: CandidatesCache::default(),
            out,
            incoming,
        }
    }
}

impl Cache {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn set_block_dep(&mut self, block_key: &str, dep: BlockDep) {
        if !self.block_deps.contains_key(block_key) && self.block_deps.len() >= BLOCK_DEPS_LIMIT {
            self.block_deps.clear();
        }
        self.block_deps.insert(block_key.to_owned(), dep);
    }

    fn cancel_all_flights(&mut self) {
        for dir in self.dirs.values_mut() {
            if let Some(flight) = dir.flight.take() {
                flight.cancel.close();
            }
        }
    }

    pub(in crate::chat) fn clear(&mut self) {
        self.cancel_all_flights();
        self.now = None;
        self.dirs_generation = self.dirs_generation.wrapping_add(1);
        self.active_scope = None;
        self.pass_revision = 0;
        self.pass_parents.clear();
        self.dirs.clear();
        self.immediate.clear();
        self.streaming_blocks.clear();
        self.block_deps.clear();
        self.candidates.clear();
    }

    fn evict_oldest_idle(&mut self) {
        while self.dirs.len() > MAX_CACHE_ENTRIES {
            let victim = self
                .dirs
                .iter()
                .filter(|(_, entry)| entry.flight.is_none())
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else {
                break;
            };
            self.dirs.remove(&victim);
        }
    }

    fn is_fresh(entry: &CachedDir, now: Option<f64>) -> bool {
        let Some(now) = now else {
            return false;
        };
        entry
            .fetched_at
            .is_some_and(|at| now >= at && now - at < TTL_SECS)
    }

    #[cfg(test)]
    pub(crate) fn cached_dir_count(&self) -> usize {
        self.dirs.len()
    }

    #[cfg(test)]
    pub(in crate::chat) fn candidates_scans(&self) -> usize {
        self.candidates.scans
    }
}

#[derive(Default)]
pub(in crate::chat) struct Plan {
    prose: HashMap<String, String>,
    inline: HashMap<String, String>,
}

impl Plan {
    pub(in crate::chat) fn has_links(&self) -> bool {
        !self.prose.is_empty() || !self.inline.is_empty()
    }

    pub(in crate::chat) fn resolve(&self, href: &str, inline: bool) -> Option<String> {
        let map = if inline { &self.inline } else { &self.prose };
        map.get(href).cloned()
    }
}

fn is_valid_listing_parent(parent: &str) -> bool {
    if parent == "." {
        return true;
    }
    if parent.is_empty()
        || parent.len() > 4096
        || parent.starts_with('/')
        || parent.contains(['\\', '\0'])
        || parent.chars().any(char::is_control)
        || matches!(parent.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
    {
        return false;
    }
    parent
        .split('/')
        .all(|segment| !matches!(segment, "" | "." | ".."))
}

fn split_parent_leaf(resolved: &str) -> (&str, &str) {
    match resolved.rsplit_once('/') {
        Some((parent, leaf)) => (parent, leaf),
        None => (".", resolved),
    }
}

/// Returns an O(1) stamp capturing the active bare-path resolution scope and directory
/// listing generation so `markdown::hold_frame` can skip `prepare()` on cache hits.
pub(in crate::chat) fn frame_stamp(s: &State, block_key: &str) -> Option<(u64, u64)> {
    let (backend, host) = git::file_link_scope(s)?;
    if !files::can_list_backend(s, backend) {
        return None;
    }
    let native = backend.session_directory.as_deref().unwrap_or(host);
    let allow_dirs = project::can_open_local_paths(s);
    let mut h = DefaultHasher::new();
    backend.base.hash(&mut h);
    backend.workspace.hash(&mut h);
    host.hash(&mut h);
    native.hash(&mut h);
    allow_dirs.hash(&mut h);
    let scope_hash = h.finish();
    let cache = s.transcript_display.bare_paths.borrow();
    let dirs_gen = match cache.block_deps.get(block_key).copied() {
        Some(BlockDep::None(frozen)) => frozen,
        Some(BlockDep::Tracked) | None => cache.dirs_generation,
    };
    Some((scope_hash, dirs_gen))
}

/// Scans `shown` for bare-path candidates in prose and inline code, records any uncached
/// directory listing demands (debounced while `streaming`), and returns the verified link map
/// from already-cached directory listings.
pub(in crate::chat) fn prepare(s: &State, block_key: &str, shown: &str, streaming: bool) -> Plan {
    let Some((backend, host)) = git::file_link_scope(s) else {
        return Plan::default();
    };
    if !files::can_list_backend(s, backend) {
        return Plan::default();
    }
    if !shown.contains(['.', '/', '\\']) {
        let mut cache = s.transcript_display.bare_paths.borrow_mut();
        if !streaming {
            cache.streaming_blocks.remove(block_key);
        }
        let frozen = match cache.block_deps.get(block_key).copied() {
            Some(BlockDep::None(frozen_gen)) => frozen_gen,
            _ => cache.dirs_generation,
        };
        cache.set_block_dep(block_key, BlockDep::None(frozen));
        return Plan::default();
    }
    let native = backend.session_directory.as_deref().unwrap_or(host);
    let allow_dirs = project::can_open_local_paths(s);

    let mut prose = HashMap::new();
    let mut inline = HashMap::new();
    let mut needed_keys: Vec<DirKey> = Vec::new();
    let mut seen_needed: HashSet<String> = HashSet::new();
    let mut block_parents: HashSet<String> = HashSet::new();
    let mut should_wake = false;

    {
        let mut cache = s.transcript_display.bare_paths.borrow_mut();
        let (candidates, source_hash) = cache.candidates.get_or_collect(shown, streaming);
        if candidates.is_empty() {
            if !streaming {
                cache.streaming_blocks.remove(block_key);
            }
            let frozen = match cache.block_deps.get(block_key).copied() {
                Some(BlockDep::None(frozen_gen)) => frozen_gen,
                _ => cache.dirs_generation,
            };
            cache.set_block_dep(block_key, BlockDep::None(frozen));
            return Plan::default();
        }
        cache.set_block_dep(block_key, BlockDep::Tracked);
        if cache.pass_revision != s.revision {
            cache.pass_parents.clear();
            cache.pass_revision = s.revision;
        }
        let now = cache.now;
        for candidate in candidates.iter() {
            let Some(resolved) = project::path_in_scope(native, host, &candidate.path) else {
                continue;
            };
            let (parent, leaf) = split_parent_leaf(&resolved);
            if !is_valid_listing_parent(parent) || leaf.is_empty() {
                continue;
            }
            let key = DirKey {
                base: backend.base.clone(),
                workspace: backend.workspace.clone(),
                directory: host.to_owned(),
                parent: parent.to_owned(),
            };
            if !block_parents.contains(parent) {
                if block_parents.len() >= MAX_PARENTS_PER_BLOCK {
                    continue;
                }
                if !cache.pass_parents.contains(&key)
                    && cache.pass_parents.len() >= MAX_PARENTS_PER_PASS
                {
                    continue;
                }
                block_parents.insert(parent.to_owned());
                cache.pass_parents.insert(key.clone());
            }
            let tick = cache.next_tick();
            let mut needs_fetch = true;
            if let Some(entry) = cache.dirs.get_mut(&key) {
                entry.last_used = tick;
                if let Some(&kind) = entry.entries.get(leaf)
                    && (kind == EntryKind::File || allow_dirs)
                {
                    let suffix = candidate
                        .href
                        .strip_prefix(&candidate.path)
                        .unwrap_or_default();
                    let dest = if suffix.is_empty() {
                        resolved.clone()
                    } else {
                        format!("{resolved}{suffix}")
                    };
                    if candidate.inline {
                        inline.insert(candidate.href.clone(), dest);
                    } else {
                        prose.insert(candidate.href.clone(), dest);
                    }
                }
                if entry.flight.is_some() || Cache::is_fresh(entry, now) {
                    needs_fetch = false;
                }
            }
            if needs_fetch && seen_needed.insert(parent.to_owned()) {
                needed_keys.push(key);
            }
        }

        if !streaming {
            cache.streaming_blocks.remove(block_key);
            for key in needed_keys {
                if cache.immediate.insert(key) {
                    should_wake = true;
                }
            }
        } else if needed_keys.is_empty() {
            cache.streaming_blocks.remove(block_key);
        } else {
            match cache.streaming_blocks.get_mut(block_key) {
                Some(existing) if existing.source_hash == source_hash => {
                    existing.keys = needed_keys;
                }
                Some(existing) => {
                    existing.source_hash = source_hash;
                    existing.due = now.map(|t| t + STREAMING_DEBOUNCE_SECS);
                    existing.keys = needed_keys;
                    should_wake = true;
                }
                None => {
                    if cache.streaming_blocks.len() >= MAX_STREAMING_BLOCKS
                        && let Some(oldest) = cache
                            .streaming_blocks
                            .iter()
                            .min_by(|(_, a), (_, b)| {
                                a.due
                                    .unwrap_or(f64::INFINITY)
                                    .total_cmp(&b.due.unwrap_or(f64::INFINITY))
                            })
                            .map(|(k, _)| k.clone())
                    {
                        cache.streaming_blocks.remove(&oldest);
                    }
                    cache.streaming_blocks.insert(
                        block_key.to_owned(),
                        StreamingDemand {
                            source_hash,
                            due: now.map(|t| t + STREAMING_DEBOUNCE_SECS),
                            keys: needed_keys,
                        },
                    );
                    should_wake = true;
                }
            }
        }
    }

    if should_wake {
        (s.wake)();
    }

    Plan { prose, inline }
}

/// Drains completed bare-path directory listings, enforces flight deadlines and streaming
/// debounce timers, and dispatches coalesced background directory listings.
pub(in crate::chat) fn poll(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    let scope = git::file_link_scope(s)
        .filter(|(backend, _)| files::can_list_backend(s, backend))
        .map(|(backend, host)| (backend.clone(), host.to_owned()));
    let next_scope = scope.as_ref().map(|(backend, host)| ScopeKey {
        base: backend.base.clone(),
        workspace: backend.workspace.clone(),
        directory: host.clone(),
    });

    let mut changed = false;
    let mut earliest_wake: Option<f64> = None;
    let mut note_wake = |at: f64| {
        earliest_wake = Some(earliest_wake.map_or(at, |prev| prev.min(at)));
    };

    {
        let mut cache = s.transcript_display.bare_paths.borrow_mut();
        cache.now = Some(now);

        while let Ok(outcome) = cache.incoming.try_recv() {
            let Some(entry) = cache.dirs.get_mut(&outcome.key) else {
                continue;
            };
            if entry.flight.as_ref().is_none_or(|f| f.id != outcome.id) {
                continue;
            }
            entry.flight = None;
            entry.fetched_at = Some(now);
            if let Ok(rows) = outcome.result {
                let mut next = HashMap::with_capacity(rows.len());
                for row in rows {
                    next.insert(row.name, row.kind);
                }
                if entry.entries != next {
                    entry.entries = next;
                    cache.dirs_generation = cache.dirs_generation.wrapping_add(1);
                    changed = true;
                }
            }
        }

        let mut expired = false;
        for entry in cache.dirs.values_mut() {
            if let Some(flight) = &entry.flight {
                let deadline = flight.started_at + LISTING_DEADLINE_SECS;
                if now >= deadline {
                    if let Some(expired) = entry.flight.take() {
                        expired.cancel.close();
                    }
                    entry.fetched_at = Some(now);
                } else {
                    note_wake(deadline);
                }
            } else if entry.fetched_at.is_some() && !Cache::is_fresh(entry, Some(now)) {
                entry.fetched_at = None;
                expired = true;
            }
        }
        if expired {
            // Invalidate memoized prose on its next render without scheduling a refresh.
            cache.dirs_generation = cache.dirs_generation.wrapping_add(1);
        }

        if cache.active_scope != next_scope {
            for (key, entry) in &mut cache.dirs {
                let keep = next_scope
                    .as_ref()
                    .is_some_and(|active| key.matches_scope(active));
                if !keep && let Some(flight) = entry.flight.take() {
                    flight.cancel.close();
                }
            }
            cache.immediate.retain(|key| {
                next_scope
                    .as_ref()
                    .is_some_and(|active| key.matches_scope(active))
            });
            cache.streaming_blocks.retain(|_, demand| {
                demand.keys.retain(|key| {
                    next_scope
                        .as_ref()
                        .is_some_and(|active| key.matches_scope(active))
                });
                !demand.keys.is_empty()
            });
            cache.active_scope = next_scope.clone();
        }

        if let (Some((backend, _)), Some(active_scope)) = (scope, next_scope) {
            let mut to_dispatch: Vec<DirKey> = cache.immediate.drain().collect();
            let mut ready_blocks = Vec::new();
            for (block, demand) in &mut cache.streaming_blocks {
                let due = *demand.due.get_or_insert(now + STREAMING_DEBOUNCE_SECS);
                if now >= due {
                    ready_blocks.push(block.clone());
                } else {
                    note_wake(due);
                }
            }
            for block in ready_blocks {
                if let Some(demand) = cache.streaming_blocks.remove(&block) {
                    to_dispatch.extend(demand.keys);
                }
            }

            let mut dedup = HashSet::new();
            for key in to_dispatch {
                if !key.matches_scope(&active_scope)
                    || !is_valid_listing_parent(&key.parent)
                    || !dedup.insert(key.clone())
                {
                    continue;
                }
                let tick = cache.next_tick();
                let skip = cache.dirs.get_mut(&key).is_some_and(|entry| {
                    entry.last_used = tick;
                    entry.flight.is_some() || Cache::is_fresh(entry, Some(now))
                });
                if skip {
                    continue;
                }
                cache.next_flight_id = cache.next_flight_id.wrapping_add(1);
                let id = cache.next_flight_id;
                let (cancel_tx, cancel_rx) = bounded::<()>(1);
                let reads = s.reads.clone();
                let wake = s.wake.clone();
                let out = cache.out.clone();
                let req_backend = backend.clone();
                let req_key = key.clone();
                platform::spawn(async move {
                    let result = async {
                        let _slot = reads.background(&cancel_rx).await?;
                        cancellable(
                            &cancel_rx,
                            req_backend.files(&req_key.directory, &req_key.parent),
                        )
                        .await
                    }
                    .await;
                    if let Some(result) = result {
                        let _ = out
                            .send(ListingOutcome {
                                id,
                                key: req_key,
                                result,
                            })
                            .await;
                        wake();
                    }
                });
                let entry = cache.dirs.entry(key).or_insert_with(|| CachedDir {
                    entries: HashMap::new(),
                    fetched_at: None,
                    flight: None,
                    last_used: tick,
                });
                entry.last_used = tick;
                entry.flight = Some(InFlight {
                    id,
                    cancel: cancel_tx,
                    started_at: now,
                });
                note_wake(now + LISTING_DEADLINE_SECS);
                cache.evict_oldest_idle();
            }
        }
        cache.pass_parents.clear();
    }

    if let Some(at) = earliest_wake {
        tx.wake_at(at);
    }
    if changed {
        s.revision += 1;
    }
    changed
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
