use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use std::{borrow::Cow, cell::RefCell, mem::size_of, ops::Range};

pub(super) const MAX_PREFIX_ENTRIES: usize = 16;
pub(super) const MAX_PREFIX_ENTRY_BYTES: usize = 128 * 1024;
pub(super) const MAX_PREFIX_TOTAL_BYTES: usize = 1024 * 1024;
const MAX_IMAGE_DECISIONS: usize = 64;

type ImageDecision = (Box<str>, bool, Option<Box<str>>);

struct PrefixEntry {
    raw_prefix: String,
    normalized_prefix: String,
    image_decisions: Vec<ImageDecision>,
    ends_with_list: bool,
    ends_with_indented_code: bool,
    bytes: usize,
    last_used: u64,
}

impl PrefixEntry {
    fn compute_bytes(
        raw_prefix: &str,
        normalized_prefix: &str,
        image_decisions: &[ImageDecision],
    ) -> usize {
        let decisions_bytes: usize = image_decisions
            .iter()
            .map(|(url, _, res)| {
                size_of::<ImageDecision>() + url.len() + res.as_deref().map_or(0, str::len)
            })
            .sum();
        raw_prefix.len() + normalized_prefix.len() + decisions_bytes + size_of::<Self>()
    }

    fn matches_images(&self, fallback_label: &dyn Fn(&str, bool) -> Option<String>) -> bool {
        self.image_decisions
            .iter()
            .all(|(dest, liftable, expected)| {
                fallback_label(dest, *liftable).as_deref() == expected.as_deref()
            })
    }
}

#[derive(Default)]
struct PrefixCache {
    entries: Vec<PrefixEntry>,
    total_bytes: usize,
    tick: u64,
    #[cfg(test)]
    prefix_hits: usize,
    #[cfg(test)]
    exact_hits: usize,
    #[cfg(test)]
    misses: usize,
    #[cfg(test)]
    committed_advances: usize,
    #[cfg(test)]
    normalized_bytes: usize,
}

impl PrefixCache {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn find_exact(
        &mut self,
        source: &str,
        fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    ) -> Option<String> {
        let pos = self
            .entries
            .iter()
            .position(|entry| entry.raw_prefix == source && entry.matches_images(fallback_label))?;
        let tick = self.next_tick();
        let entry = &mut self.entries[pos];
        entry.last_used = tick;
        #[cfg(test)]
        {
            self.exact_hits += 1;
        }
        Some(entry.normalized_prefix.clone())
    }

    fn find_longest_prefix(
        &mut self,
        source: &str,
        fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    ) -> Option<(usize, String, Vec<ImageDecision>)> {
        let best_idx = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                source.len() > entry.raw_prefix.len()
                    && source.starts_with(&entry.raw_prefix)
                    && tail_compatible(
                        &source[entry.raw_prefix.len()..],
                        entry.ends_with_list,
                        entry.ends_with_indented_code,
                    )
                    && entry.matches_images(fallback_label)
            })
            .max_by_key(|(_, entry)| (entry.raw_prefix.len(), entry.last_used))
            .map(|(idx, _)| idx)?;
        let tick = self.next_tick();
        let entry = &mut self.entries[best_idx];
        entry.last_used = tick;
        #[cfg(test)]
        {
            self.prefix_hits += 1;
        }
        Some((
            entry.raw_prefix.len(),
            entry.normalized_prefix.clone(),
            entry.image_decisions.clone(),
        ))
    }

    fn upsert(
        &mut self,
        superseded_raw_prefix: Option<&str>,
        mut raw_prefix: String,
        mut normalized_prefix: String,
        mut image_decisions: Vec<ImageDecision>,
        ends_with_list: bool,
        ends_with_indented_code: bool,
    ) {
        if image_decisions.len() > MAX_IMAGE_DECISIONS {
            return;
        }
        raw_prefix.shrink_to_fit();
        normalized_prefix.shrink_to_fit();
        image_decisions.shrink_to_fit();
        let bytes = PrefixEntry::compute_bytes(&raw_prefix, &normalized_prefix, &image_decisions);
        if bytes > MAX_PREFIX_ENTRY_BYTES || bytes > MAX_PREFIX_TOTAL_BYTES {
            return;
        }
        // Replace any superseded shorter prefix of this stream or duplicate raw_prefix so one
        // long streaming message occupies a single cache slot.
        let mut idx = 0;
        while idx < self.entries.len() {
            let remove = self.entries[idx].raw_prefix == raw_prefix
                || superseded_raw_prefix.is_some_and(|prev| self.entries[idx].raw_prefix == prev);
            if remove {
                let removed = self.entries.swap_remove(idx);
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            } else {
                idx += 1;
            }
        }
        while self.entries.len() >= MAX_PREFIX_ENTRIES
            || self.total_bytes.saturating_add(bytes) > MAX_PREFIX_TOTAL_BYTES
        {
            let Some((oldest_idx, _)) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
            else {
                break;
            };
            let removed = self.entries.swap_remove(oldest_idx);
            self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
        }
        let tick = self.next_tick();
        self.total_bytes += bytes;
        self.entries.push(PrefixEntry {
            raw_prefix,
            normalized_prefix,
            image_decisions,
            ends_with_list,
            ends_with_indented_code,
            bytes,
            last_used: tick,
        });
    }
}

thread_local! {
    static PREFIX_CACHE: RefCell<PrefixCache> = RefCell::new(PrefixCache::default());
}

struct TopBlock {
    start: usize,
    end: usize,
    is_list: bool,
    is_indented_code: bool,
}

struct CommitSplit {
    split: usize,
    ends_with_list: bool,
    ends_with_indented_code: bool,
}

fn has_blank_line(s: &str) -> bool {
    let mut saw_nl = false;
    let mut line_all_ws = true;
    for &b in s.as_bytes() {
        if b == b'\n' {
            if saw_nl && line_all_ws {
                return true;
            }
            saw_nl = true;
            line_all_ws = true;
        } else if !matches!(b, b' ' | b'\t' | b'\r') {
            line_all_ws = false;
        }
    }
    false
}

fn ends_with_blank_line(s: &str) -> bool {
    let Some(before_last_nl) = s.strip_suffix('\n') else {
        return false;
    };
    let before_last_nl = before_last_nl.strip_suffix('\r').unwrap_or(before_last_nl);
    let Some(prev_nl) = before_last_nl.rfind('\n') else {
        return false;
    };
    before_last_nl[prev_nl + 1..]
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r'))
}

fn line_start(s: &str, offset: usize) -> usize {
    s[..offset].rfind('\n').map_or(0, |nl| nl + 1)
}

fn tail_compatible(tail: &str, ends_with_list: bool, ends_with_indented_code: bool) -> bool {
    let Some(&first) = tail.as_bytes().first() else {
        return false;
    };
    if ends_with_list {
        return !matches!(
            first,
            b' ' | b'\t' | b'\n' | b'\r' | b'-' | b'*' | b'+' | b'0'..=b'9'
        );
    }
    if ends_with_indented_code {
        return !matches!(first, b' ' | b'\t' | b'\n' | b'\r');
    }
    true
}

fn has_open_standalone_math(prefix: &str, code_ranges: &[Range<usize>]) -> bool {
    if !prefix.contains("$$") && !prefix.contains("\\[") {
        return false;
    }
    let mut opener: Option<&'static str> = None;
    let mut offset = 0usize;
    for line in prefix.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let candidate = code_ranges.partition_point(|r| r.end <= start);
        if code_ranges.get(candidate).is_some_and(|r| r.start < offset) {
            opener = None;
            continue;
        }
        let delimiter = line.trim();
        if let Some(closer) = opener {
            if delimiter == closer {
                opener = None;
            }
        } else if matches!(line.trim_end(), "$$" | "\\[") {
            opener = Some(if delimiter == "$$" { "$$" } else { "\\]" });
        }
    }
    opener.is_some()
}

fn find_commit_boundary(chunk: &str) -> Option<CommitSplit> {
    if !has_blank_line(chunk) {
        return None;
    }
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let track_math_code = chunk.contains("$$") || chunk.contains("\\[");
    let mut code_ranges = Vec::new();
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut current: Option<(usize, bool, bool)> = None;

    for (event, range) in Parser::new_ext(chunk, options).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if track_math_code && matches!(tag, Tag::CodeBlock(_)) {
                    code_ranges.push(range.clone());
                }
                if depth == 0 {
                    let is_list = matches!(tag, Tag::List(_));
                    let is_indented_code = matches!(tag, Tag::CodeBlock(CodeBlockKind::Indented));
                    current = Some((range.start, is_list, is_indented_code));
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && let Some((start, is_list, is_indented_code)) = current.take()
                {
                    blocks.push(TopBlock {
                        start,
                        end: range.end,
                        is_list,
                        is_indented_code,
                    });
                }
            }
            Event::Rule if depth == 0 => {
                blocks.push(TopBlock {
                    start: range.start,
                    end: range.end,
                    is_list: false,
                    is_indented_code: false,
                });
            }
            _ => {}
        }
    }

    if blocks.len() < 2 {
        return None;
    }

    for i in (0..blocks.len() - 1).rev() {
        let next_start = blocks[i + 1].start;
        let split = line_start(chunk, next_start);
        if split == 0 || split >= chunk.len() {
            continue;
        }
        if !chunk[split..next_start]
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t'))
        {
            continue;
        }
        if blocks[i].end > split {
            continue;
        }
        let prefix = &chunk[..split];
        if !ends_with_blank_line(prefix) {
            continue;
        }
        let tail = &chunk[split..];
        if !tail_compatible(tail, blocks[i].is_list, blocks[i].is_indented_code) {
            continue;
        }
        if has_open_standalone_math(prefix, &code_ranges) {
            continue;
        }
        return Some(CommitSplit {
            split,
            ends_with_list: blocks[i].is_list,
            ends_with_indented_code: blocks[i].is_indented_code,
        });
    }
    None
}

type NormalizeUncached =
    for<'s, 'f> fn(&'s str, bool, bool, &'f dyn Fn(&str, bool) -> Option<String>) -> Cow<'s, str>;

fn record_normalize(
    segment: &str,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    normalize_uncached: NormalizeUncached,
) -> (String, Vec<ImageDecision>) {
    let decisions: RefCell<Vec<ImageDecision>> = RefCell::new(Vec::new());
    let recorder = |dest: &str, liftable: bool| -> Option<String> {
        let result = fallback_label(dest, liftable);
        let mut list = decisions.borrow_mut();
        if list.len() <= MAX_IMAGE_DECISIONS {
            list.push((dest.into(), liftable, result.as_deref().map(Into::into)));
        }
        result
    };
    #[cfg(test)]
    PREFIX_CACHE.with_borrow_mut(|cache| {
        cache.normalized_bytes += segment.len();
    });
    let normalized = normalize_uncached(segment, false, true, &recorder).into_owned();
    (normalized, decisions.into_inner())
}

fn normalize_tail<'a>(
    tail: &'a str,
    truncated: bool,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    normalize_uncached: NormalizeUncached,
) -> Cow<'a, str> {
    #[cfg(test)]
    PREFIX_CACHE.with_borrow_mut(|cache| {
        cache.normalized_bytes += tail.len();
    });
    normalize_uncached(tail, truncated, true, fallback_label)
}

pub(super) fn normalize_prose_cached<'a>(
    source: &'a str,
    truncated: bool,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    normalize_uncached: NormalizeUncached,
) -> Cow<'a, str> {
    // Link reference definitions (`[label]: ...`), footnote definitions (`[^id]: ...`),
    // and Markdown images (`![...](...)`, whose `fallback_label` callback may be stateful
    // across duplicate destinations) parse whole so they never advance stateful callbacks
    // speculatively or diverge from uncached normalization.
    if source.contains("]:") || source.contains("![") || !source.contains('\n') {
        return normalize_tail(source, truncated, fallback_label, normalize_uncached);
    }

    if let Some(exact) =
        PREFIX_CACHE.with_borrow_mut(|cache| cache.find_exact(source, fallback_label))
    {
        return Cow::Owned(exact);
    }

    let hit =
        PREFIX_CACHE.with_borrow_mut(|cache| cache.find_longest_prefix(source, fallback_label));
    if let Some((prefix_len, norm_prefix, mut combined_decisions)) = hit {
        let tail = &source[prefix_len..];
        if let Some(sub) = find_commit_boundary(tail) {
            let mid = &tail[..sub.split];
            let rest = &tail[sub.split..];
            let (norm_mid, mid_decisions) =
                record_normalize(mid, fallback_label, normalize_uncached);
            let norm_rest = normalize_tail(rest, truncated, fallback_label, normalize_uncached);

            let new_raw_len = prefix_len + sub.split;
            let mut combined_norm_prefix =
                String::with_capacity(norm_prefix.len() + norm_mid.len());
            combined_norm_prefix.push_str(&norm_prefix);
            combined_norm_prefix.push_str(&norm_mid);

            let mut out = String::with_capacity(combined_norm_prefix.len() + norm_rest.len());
            out.push_str(&combined_norm_prefix);
            out.push_str(&norm_rest);

            combined_decisions.extend(mid_decisions);
            PREFIX_CACHE.with_borrow_mut(|cache| {
                #[cfg(test)]
                {
                    cache.committed_advances += 1;
                }
                cache.upsert(
                    Some(&source[..prefix_len]),
                    source[..new_raw_len].to_owned(),
                    combined_norm_prefix,
                    combined_decisions,
                    sub.ends_with_list,
                    sub.ends_with_indented_code,
                );
            });
            return Cow::Owned(out);
        }

        let norm_tail = normalize_tail(tail, truncated, fallback_label, normalize_uncached);
        let mut out = String::with_capacity(norm_prefix.len() + norm_tail.len());
        out.push_str(&norm_prefix);
        out.push_str(&norm_tail);
        return Cow::Owned(out);
    }

    #[cfg(test)]
    PREFIX_CACHE.with_borrow_mut(|cache| {
        cache.misses += 1;
    });

    if let Some(commit) = find_commit_boundary(source) {
        let prefix = &source[..commit.split];
        let tail = &source[commit.split..];
        let (norm_prefix, decisions) = record_normalize(prefix, fallback_label, normalize_uncached);
        let norm_tail = normalize_tail(tail, truncated, fallback_label, normalize_uncached);

        let mut out = String::with_capacity(norm_prefix.len() + norm_tail.len());
        out.push_str(&norm_prefix);
        out.push_str(&norm_tail);

        PREFIX_CACHE.with_borrow_mut(|cache| {
            cache.upsert(
                None,
                prefix.to_owned(),
                norm_prefix,
                decisions,
                commit.ends_with_list,
                commit.ends_with_indented_code,
            );
        });
        return Cow::Owned(out);
    }

    normalize_tail(source, truncated, fallback_label, normalize_uncached)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PrefixCacheStats {
    pub(super) prefix_hits: usize,
    pub(super) exact_hits: usize,
    pub(super) misses: usize,
    pub(super) committed_advances: usize,
    pub(super) normalized_bytes: usize,
    pub(super) entries: usize,
    pub(super) total_bytes: usize,
}

#[cfg(test)]
pub(super) fn prefix_cache_stats() -> PrefixCacheStats {
    PREFIX_CACHE.with_borrow(|cache| PrefixCacheStats {
        prefix_hits: cache.prefix_hits,
        exact_hits: cache.exact_hits,
        misses: cache.misses,
        committed_advances: cache.committed_advances,
        normalized_bytes: cache.normalized_bytes,
        entries: cache.entries.len(),
        total_bytes: cache.total_bytes,
    })
}

#[cfg(test)]
pub(super) fn clear_prefix_cache() {
    PREFIX_CACHE.with_borrow_mut(|cache| {
        cache.entries.clear();
        cache.total_bytes = 0;
        cache.tick = 0;
        cache.prefix_hits = 0;
        cache.exact_hits = 0;
        cache.misses = 0;
        cache.committed_advances = 0;
        cache.normalized_bytes = 0;
    });
}
