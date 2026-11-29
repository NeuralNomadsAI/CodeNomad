use crate::{kit, layout::dark};
pub use rune::image::{Image, ImageCache};
use rune::{El, Tx, Waker};
pub use rune_kit::diff::LineRef;
pub use rune_kit::diff::{DiffMode, DiffState, FileDiff, LineKind, LineRange, Side, parse};
pub use rune_kit::syntax::highlight;
use std::ops::Range;
use std::rc::Rc;

pub type LineAction<S> = Rc<dyn Fn(&mut S, LineRange, &mut Tx)>;

/// Hard upper bounds for intra-line token diffing so minified or generated
/// lines and huge files never trigger quadratic work on the UI thread.
const MAX_WORD_DIFF_BYTES: usize = 1024;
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
pub fn refine_word_changes(file: &mut FileDiff) {
    let mut remaining_cells = MAX_WORD_DIFF_FILE_CELLS;
    for hunk in &mut file.hunks {
        let len = hunk.lines.len();
        let mut updates: Vec<(usize, Vec<Range<usize>>)> = Vec::new();
        for (i, line) in hunk.lines.iter().enumerate() {
            if line.kind == LineKind::Removed
                && let Some(j) = line.pair
                && j < len
                && hunk.lines[j].kind == LineKind::Added
                && let Some((old_ranges, new_ranges)) =
                    word_diff_ranges_bounded(&line.text, &hunk.lines[j].text, &mut remaining_cells)
            {
                updates.push((i, old_ranges));
                updates.push((j, new_ranges));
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

pub fn image_cache(wake: Waker) -> ImageCache {
    ImageCache::new(wake)
}

pub fn image(image: &Image) -> Option<El> {
    let [width, _] = image.size()?;
    Some(
        rune::el()
            .w_full()
            .max_w(width as f32)
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
    )
}

pub fn view<S: 'static>(
    state: &S,
    key: String,
    get: impl Fn(&S) -> &DiffState + 'static,
    get_mut: impl Fn(&mut S) -> &mut DiffState + 'static,
    comment: Option<LineAction<S>>,
) -> El {
    let k = kit(dark());
    let code_font = rune::TextStyle {
        size: 12.0,
        line_height: 18.0,
        ..k.ty.mono
    };
    let view = rune_kit::diff::DiffView::new(get, get_mut)
        .key(key)
        .code_font(code_font);
    let view = match comment {
        Some(comment) => view.on_comment(move |s, lines, tx| comment(s, lines, tx)),
        None => view,
    };
    view.build(state, &k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_diff_highlights_disjoint_segments_independently() {
        let old = "fn alpha(x: i32) -> i32 { x + 1 }";
        let new = "fn beta(x: i32) -> i32 { x + 2 }";
        let (old_ranges, new_ranges) = word_diff_ranges(old, new);
        let old_parts: Vec<&str> = old_ranges.iter().map(|r| &old[r.clone()]).collect();
        let new_parts: Vec<&str> = new_ranges.iter().map(|r| &new[r.clone()]).collect();
        assert_eq!(old_parts, vec!["alpha", "1"]);
        assert_eq!(new_parts, vec!["beta", "2"]);
    }

    #[test]
    fn word_diff_handles_pure_insertion_and_utf8_boundaries() {
        let old = "let café = 1;";
        let new = "let mut café = 10;";
        let (old_ranges, new_ranges) = word_diff_ranges(old, new);
        for range in &old_ranges {
            assert!(old.is_char_boundary(range.start) && old.is_char_boundary(range.end));
        }
        for range in &new_ranges {
            assert!(new.is_char_boundary(range.start) && new.is_char_boundary(range.end));
        }
        assert_eq!(
            old_ranges
                .iter()
                .map(|r| &old[r.clone()])
                .collect::<Vec<_>>(),
            vec!["1"]
        );
        assert_eq!(
            new_ranges
                .iter()
                .map(|r| &new[r.clone()])
                .collect::<Vec<_>>(),
            vec!["mut ", "10"]
        );
    }

    #[test]
    fn word_diff_skips_lines_over_budget() {
        let long_old = format!("let a = \"{}\";", "x".repeat(MAX_WORD_DIFF_BYTES));
        let long_new = format!("let b = \"{}\";", "y".repeat(MAX_WORD_DIFF_BYTES));
        assert_eq!(word_diff_ranges(&long_old, &long_new), (vec![], vec![]));

        let many_old = (0..300)
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let many_new = (0..300)
            .map(|i| format!("b{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(word_diff_ranges(&many_old, &many_new), (vec![], vec![]));
    }

    #[test]
    fn refine_word_changes_populates_disjoint_ranges_on_paired_lines() {
        let before = "fn alpha(x: i32) -> i32 { x + 1 }\n";
        let after = "fn beta(x: i32) -> i32 { x + 2 }\n";
        let mut diff = FileDiff::from_texts_with_context("src/lib.rs", before, after, 3);
        refine_word_changes(&mut diff);
        let lines = &diff.hunks[0].lines;
        let removed = lines.iter().find(|l| l.kind == LineKind::Removed).unwrap();
        let added = lines.iter().find(|l| l.kind == LineKind::Added).unwrap();
        assert_eq!(removed.changes.len(), 2);
        assert_eq!(added.changes.len(), 2);
        assert_eq!(&removed.text[removed.changes[0].clone()], "alpha");
        assert_eq!(&removed.text[removed.changes[1].clone()], "1");
        assert_eq!(&added.text[added.changes[0].clone()], "beta");
        assert_eq!(&added.text[added.changes[1].clone()], "2");
    }

    #[test]
    fn word_diff_bridges_spaces_between_adjacent_changed_words() {
        let old = r#"println!("hello {mode}: {alpha}");"#;
        let new = r#"println!("real diff {mode}: {beta}");"#;
        let (old_ranges, new_ranges) = word_diff_ranges(old, new);
        assert_eq!(
            old_ranges
                .iter()
                .map(|r| &old[r.clone()])
                .collect::<Vec<_>>(),
            vec!["hello", "alpha"]
        );
        assert_eq!(
            new_ranges
                .iter()
                .map(|r| &new[r.clone()])
                .collect::<Vec<_>>(),
            vec!["real diff ", "beta"]
        );
    }

    #[test]
    fn refine_word_changes_preserves_kit_fallback_when_budget_exceeded() {
        let many_old = (0..300)
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let many_new = (0..300)
            .map(|i| format!("b{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut diff = FileDiff::from_texts_with_context(
            "bundle.min.js",
            &format!("{many_old}\n"),
            &format!("{many_new}\n"),
            3,
        );
        let fallback_removed = diff.hunks[0]
            .lines
            .iter()
            .find(|l| l.kind == LineKind::Removed)
            .unwrap()
            .changes
            .clone();
        let fallback_added = diff.hunks[0]
            .lines
            .iter()
            .find(|l| l.kind == LineKind::Added)
            .unwrap()
            .changes
            .clone();
        refine_word_changes(&mut diff);
        let removed = diff.hunks[0]
            .lines
            .iter()
            .find(|l| l.kind == LineKind::Removed)
            .unwrap();
        let added = diff.hunks[0]
            .lines
            .iter()
            .find(|l| l.kind == LineKind::Added)
            .unwrap();
        assert_eq!(removed.changes, fallback_removed);
        assert_eq!(added.changes, fallback_added);
    }
}
