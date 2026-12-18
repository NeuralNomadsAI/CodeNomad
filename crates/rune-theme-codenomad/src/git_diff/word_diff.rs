use rune_kit::diff::{FileDiff, LineKind};
use std::ops::Range;

/// Hard upper bounds for intra-line token diffing so minified or generated
/// lines and huge files never trigger quadratic work on the UI thread.
pub(super) const MAX_WORD_DIFF_BYTES: usize = 1024;
const MAX_WORD_DIFF_TOKENS: usize = 256;
const MAX_WORD_DIFF_CELLS: usize = 65_536;
const MAX_WORD_DIFF_FILE_CELLS: usize = 512_000;

/// Compute disjoint changed UTF-8 byte ranges for a paired `(old, new)` line.
///
/// Unlike Pierre's `word-line` span (which collapses all edits on a line into
/// one continuous range from the first changed word to the last), this mirrors
/// Monaco Diff by highlighting each changed word/token segment independently
/// while leaving unchanged middle tokens unhighlighted. Note: matching is done
/// at word/token granularity (highlighting whole identifiers such as `alpha` vs
/// `beta`) rather than Monaco's character-level sub-word granularity (`alph` vs
/// `bet`), and adjacent edits separated only by spaces are bridged into one
/// cohesive segment.
#[cfg(test)]
pub fn word_diff_ranges(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let mut budget = MAX_WORD_DIFF_FILE_CELLS;
    word_diff_ranges_bounded(old, new, &mut budget).unwrap_or_default()
}

fn word_diff_ranges_bounded(
    old: &str,
    new: &str,
    remaining_cells: &mut usize,
) -> Option<(Vec<Range<usize>>, Vec<Range<usize>>)> {
    if old == new || old.is_empty() || new.is_empty() {
        return Some((Vec::new(), Vec::new()));
    }
    if old.len() > MAX_WORD_DIFF_BYTES || new.len() > MAX_WORD_DIFF_BYTES {
        return None;
    }
    let old_tokens = tokenize(old);
    let new_tokens = tokenize(new);

    let min_len = old_tokens.len().min(new_tokens.len());
    let mut prefix = 0;
    while prefix < min_len && &old[old_tokens[prefix].clone()] == &new[new_tokens[prefix].clone()] {
        prefix += 1;
    }
    let mut suffix = 0;
    while prefix + suffix < min_len
        && &old[old_tokens[old_tokens.len() - 1 - suffix].clone()]
            == &new[new_tokens[new_tokens.len() - 1 - suffix].clone()]
    {
        suffix += 1;
    }

    let old_mid = &old_tokens[prefix..old_tokens.len() - suffix];
    let new_mid = &new_tokens[prefix..new_tokens.len() - suffix];
    if old_mid.is_empty() && new_mid.is_empty() {
        return Some((Vec::new(), Vec::new()));
    }
    if old_mid.is_empty() {
        return Some((Vec::new(), merge_ranges(new, new_mid.iter().cloned())));
    }
    if new_mid.is_empty() {
        return Some((merge_ranges(old, old_mid.iter().cloned()), Vec::new()));
    }
    let cells = old_mid.len().saturating_mul(new_mid.len());
    if old_mid.len() > MAX_WORD_DIFF_TOKENS
        || new_mid.len() > MAX_WORD_DIFF_TOKENS
        || cells > MAX_WORD_DIFF_CELLS
        || cells > *remaining_cells
    {
        return None;
    }
    *remaining_cells -= cells;

    let m = old_mid.len();
    let n = new_mid.len();
    let cols = n + 1;
    let mut dp = vec![0u16; (m + 1) * cols];
    for i in (0..m).rev() {
        let a = &old[old_mid[i].clone()];
        let row = i * cols;
        let next_row = (i + 1) * cols;
        for j in (0..n).rev() {
            dp[row + j] = if a == &new[new_mid[j].clone()] {
                dp[next_row + j + 1].saturating_add(1)
            } else {
                dp[next_row + j].max(dp[row + j + 1])
            };
        }
    }

    let mut old_changed = Vec::new();
    let mut new_changed = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if &old[old_mid[i].clone()] == &new[new_mid[j].clone()] {
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            old_changed.push(old_mid[i].clone());
            i += 1;
        } else {
            new_changed.push(new_mid[j].clone());
            j += 1;
        }
    }
    old_changed.extend(old_mid[i..].iter().cloned());
    new_changed.extend(new_mid[j..].iter().cloned());

    Some((
        merge_ranges(old, old_changed.into_iter()),
        merge_ranges(new, new_changed.into_iter()),
    ))
}

/// Replace `rune_kit`'s collapsed `word-line` spans on every paired line of
/// `file` with disjoint per-segment word-level ranges for unified and split
/// views. Pairs that exceed the line or file cell budget keep `rune_kit`'s
/// existing fallback span rather than dropping highlights altogether.
#[cfg(test)]
pub fn refine_word_changes(file: &mut FileDiff) {
    refine_word_changes_with_options(file, false);
}

pub fn refine_word_changes_with_options(file: &mut FileDiff, ignore_edge_whitespace: bool) {
    let mut remaining_cells = MAX_WORD_DIFF_FILE_CELLS;
    for hunk in &mut file.hunks {
        let len = hunk.lines.len();
        let mut updates: Vec<(usize, Vec<Range<usize>>)> = Vec::new();
        for (i, line) in hunk.lines.iter().enumerate() {
            if line.kind == LineKind::Removed
                && let Some(j) = line.pair
                && j < len
                && hunk.lines[j].kind == LineKind::Added
            {
                let old_text = line.text.as_str();
                let new_text = hunk.lines[j].text.as_str();
                let (old_slice, old_offset) = if ignore_edge_whitespace {
                    let trimmed = old_text.trim_matches([' ', '\t']);
                    let offset = old_text.len() - old_text.trim_start_matches([' ', '\t']).len();
                    (trimmed, offset)
                } else {
                    (old_text, 0)
                };
                let (new_slice, new_offset) = if ignore_edge_whitespace {
                    let trimmed = new_text.trim_matches([' ', '\t']);
                    let offset = new_text.len() - new_text.trim_start_matches([' ', '\t']).len();
                    (trimmed, offset)
                } else {
                    (new_text, 0)
                };
                if let Some((mut old_ranges, mut new_ranges)) =
                    word_diff_ranges_bounded(old_slice, new_slice, &mut remaining_cells)
                {
                    if old_offset > 0 {
                        old_ranges.retain_mut(|range| {
                            range.start += old_offset;
                            range.end += old_offset;
                            range.end <= old_text.len()
                        });
                    }
                    if new_offset > 0 {
                        new_ranges.retain_mut(|range| {
                            range.start += new_offset;
                            range.end += new_offset;
                            range.end <= new_text.len()
                        });
                    }
                    updates.push((i, old_ranges));
                    updates.push((j, new_ranges));
                }
            }
        }
        for (index, ranges) in updates {
            hunk.lines[index].changes = ranges;
        }
    }
}

fn tokenize(s: &str) -> Vec<Range<usize>> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Word,
        Space,
        Other,
    }
    let classify = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            Kind::Word
        } else if c.is_whitespace() {
            Kind::Space
        } else {
            Kind::Other
        }
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut prev = Kind::Other;
    for (i, c) in s.char_indices() {
        let end = i + c.len_utf8();
        let kind = classify(c);
        match out.last_mut() {
            Some(last) if kind != Kind::Other && kind == prev => last.end = end,
            _ => out.push(i..end),
        }
        prev = kind;
    }
    out
}

fn merge_ranges(text: &str, ranges: impl Iterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if range.is_empty() {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            if last.end == range.start
                || (last.end < range.start
                    && text
                        .get(last.end..range.start)
                        .is_some_and(|gap| !gap.is_empty() && gap.chars().all(char::is_whitespace)))
            {
                last.end = range.end;
                continue;
            }
        }
        merged.push(range);
    }
    merged
}
