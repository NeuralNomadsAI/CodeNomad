use crate::{kit, layout::dark};
pub use rune::image::{Image, ImageCache};
use rune::{El, Tx, Waker};
pub use rune_kit::diff::LineRef;
pub use rune_kit::diff::{
    DiffMode, DiffOptions, DiffState, FileDiff, LineKind, LineRange, Side, parse,
};
pub use rune_kit::syntax::{Highlighter, lang_for_path};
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

#[derive(Clone, Copy)]
enum FoldDirectionLabel {
    Above,
    Below,
    Hidden,
}

fn russian_plural(count: u32, one: &str, few: &str, many: &str) -> String {
    let mod100 = count % 100;
    let mod10 = count % 10;
    let template = if (11..=14).contains(&mod100) {
        many
    } else if mod10 == 1 {
        one
    } else if (2..=4).contains(&mod10) {
        few
    } else {
        many
    };
    template.replace("{count}", &count.to_string())
}

fn fold_direction_label(locale: &str, kind: FoldDirectionLabel, count: u32) -> String {
    let singular = count == 1;
    match (locale, kind) {
        ("fr", FoldDirectionLabel::Above) if singular => {
            format!("Afficher {count} ligne au-dessus")
        }
        ("fr", FoldDirectionLabel::Above) => format!("Afficher {count} lignes au-dessus"),
        ("fr", FoldDirectionLabel::Below) if singular => {
            format!("Afficher {count} ligne en dessous")
        }
        ("fr", FoldDirectionLabel::Below) => format!("Afficher {count} lignes en dessous"),
        ("fr", FoldDirectionLabel::Hidden) if singular => {
            format!("Afficher {count} ligne masquée")
        }
        ("fr", FoldDirectionLabel::Hidden) => format!("Afficher {count} lignes masquées"),

        ("de", FoldDirectionLabel::Above) if singular => {
            format!("{count} weitere Zeile darüber anzeigen")
        }
        ("de", FoldDirectionLabel::Above) => format!("{count} weitere Zeilen darüber anzeigen"),
        ("de", FoldDirectionLabel::Below) if singular => {
            format!("{count} weitere Zeile darunter anzeigen")
        }
        ("de", FoldDirectionLabel::Below) => format!("{count} weitere Zeilen darunter anzeigen"),
        ("de", FoldDirectionLabel::Hidden) if singular => {
            format!("{count} ausgeblendete Zeile anzeigen")
        }
        ("de", FoldDirectionLabel::Hidden) => format!("{count} ausgeblendete Zeilen anzeigen"),

        ("es", FoldDirectionLabel::Above) if singular => {
            format!("Mostrar {count} línea más arriba")
        }
        ("es", FoldDirectionLabel::Above) => format!("Mostrar {count} líneas más arriba"),
        ("es", FoldDirectionLabel::Below) if singular => {
            format!("Mostrar {count} línea más abajo")
        }
        ("es", FoldDirectionLabel::Below) => format!("Mostrar {count} líneas más abajo"),
        ("es", FoldDirectionLabel::Hidden) if singular => {
            format!("Mostrar {count} línea oculta")
        }
        ("es", FoldDirectionLabel::Hidden) => format!("Mostrar {count} líneas ocultas"),

        ("he", FoldDirectionLabel::Above) if singular => "הצג עוד שורה אחת למעלה".to_owned(),
        ("he", FoldDirectionLabel::Above) => format!("הצג עוד {count} שורות למעלה"),
        ("he", FoldDirectionLabel::Below) if singular => "הצג עוד שורה אחת למטה".to_owned(),
        ("he", FoldDirectionLabel::Below) => format!("הצג עוד {count} שורות למטה"),
        ("he", FoldDirectionLabel::Hidden) if singular => "הצג שורה מוסתרת אחת".to_owned(),
        ("he", FoldDirectionLabel::Hidden) => format!("הצג {count} שורות מוסתרות"),

        ("ja", FoldDirectionLabel::Above) => format!("上にさらに{count}行表示"),
        ("ja", FoldDirectionLabel::Below) => format!("下にさらに{count}行表示"),
        ("ja", FoldDirectionLabel::Hidden) => format!("隠れた{count}行を表示"),

        ("ne", FoldDirectionLabel::Above) if singular => {
            format!("माथि थप {count} लाइन देखाउनुहोस्")
        }
        ("ne", FoldDirectionLabel::Above) => format!("माथि थप {count} लाइनहरू देखाउनुहोस्"),
        ("ne", FoldDirectionLabel::Below) if singular => {
            format!("तल थप {count} लाइन देखाउनुहोस्")
        }
        ("ne", FoldDirectionLabel::Below) => format!("तल थप {count} लाइनहरू देखाउनुहोस्"),
        ("ne", FoldDirectionLabel::Hidden) if singular => {
            format!("लुकेको {count} लाइन देखाउनुहोस्")
        }
        ("ne", FoldDirectionLabel::Hidden) => format!("लुकेका {count} लाइनहरू देखाउनुहोस्"),

        ("ru", FoldDirectionLabel::Above) => russian_plural(
            count,
            "Показать ещё {count} строку выше",
            "Показать ещё {count} строки выше",
            "Показать ещё {count} строк выше",
        ),
        ("ru", FoldDirectionLabel::Below) => russian_plural(
            count,
            "Показать ещё {count} строку ниже",
            "Показать ещё {count} строки ниже",
            "Показать ещё {count} строк ниже",
        ),
        ("ru", FoldDirectionLabel::Hidden) => russian_plural(
            count,
            "Показать {count} скрытую строку",
            "Показать {count} скрытые строки",
            "Показать {count} скрытых строк",
        ),

        ("tr", FoldDirectionLabel::Above) => format!("Yukarıda {count} satır daha göster"),
        ("tr", FoldDirectionLabel::Below) => format!("Aşağıda {count} satır daha göster"),
        ("tr", FoldDirectionLabel::Hidden) => format!("{count} gizli satırı göster"),

        ("zh-Hans", FoldDirectionLabel::Above) => format!("向上展开 {count} 行"),
        ("zh-Hans", FoldDirectionLabel::Below) => format!("向下展开 {count} 行"),
        ("zh-Hans", FoldDirectionLabel::Hidden) => format!("显示 {count} 行隐藏内容"),

        (_, FoldDirectionLabel::Above) if singular => format!("Show {count} more line above"),
        (_, FoldDirectionLabel::Above) => format!("Show {count} more lines above"),
        (_, FoldDirectionLabel::Below) if singular => format!("Show {count} more line below"),
        (_, FoldDirectionLabel::Below) => format!("Show {count} more lines below"),
        (_, FoldDirectionLabel::Hidden) if singular => format!("Show {count} hidden line"),
        (_, FoldDirectionLabel::Hidden) => format!("Show {count} hidden lines"),
    }
}

pub(crate) fn diff_labels(
    locale: &'static str,
) -> impl Fn(rune_kit::diff::DiffLabel<'_>) -> Option<String> + 'static {
    use rune_kit::diff::DiffLabel;
    move |label| {
        let format_lines = |count: u32| {
            let key = if count == 1 {
                "messagePart.pastedText.lines.one"
            } else {
                "messagePart.pastedText.lines.other"
            };
            crate::catalogue::format(locale, key, &[("count", &count.to_string())])
        };
        match label {
            DiffLabel::List => {
                crate::catalogue::message(locale, "toolCall.diff.label").map(str::to_owned)
            }
            DiffLabel::CommentLine => {
                crate::catalogue::message(locale, "instanceShell.gitChanges.actions.insertContext")
                    .map(str::to_owned)
            }
            DiffLabel::UnchangedLines(count) | DiffLabel::UnmodifiedLines(count) => {
                Some(format_lines(count))
            }
            DiffLabel::UnchangedLinesBefore { count, header } => {
                let lines = format_lines(count);
                Some(if header.is_empty() {
                    lines
                } else {
                    format!("{lines} · {header}")
                })
            }
            DiffLabel::ShowMoreLinesAbove(count) => Some(fold_direction_label(
                locale,
                FoldDirectionLabel::Above,
                count,
            )),
            DiffLabel::ShowMoreLinesBelow(count) => Some(fold_direction_label(
                locale,
                FoldDirectionLabel::Below,
                count,
            )),
            DiffLabel::ShowHiddenLines(count) => Some(fold_direction_label(
                locale,
                FoldDirectionLabel::Hidden,
                count,
            )),
            DiffLabel::ShowAllLines(_) => {
                crate::catalogue::message(locale, "messageBlock.hiddenText.showAll")
                    .map(str::to_owned)
            }
            DiffLabel::ExpandFile => {
                crate::catalogue::message(locale, "sessionList.expand.expandTitle")
                    .map(str::to_owned)
            }
            DiffLabel::CollapseFile => {
                crate::catalogue::message(locale, "sessionList.expand.collapseTitle")
                    .map(str::to_owned)
            }
            DiffLabel::BinaryFile => {
                crate::catalogue::message(locale, "instanceShell.gitChanges.binaryViewer")
                    .map(str::to_owned)
            }
            _ => None,
        }
    }
}

pub(crate) fn diff_syntax_theme(k: &rune_kit::Kit) -> rune_kit::syntax::SyntaxTheme {
    let base = rune_kit::syntax::SyntaxTheme::from_kit(k);
    // Colour YAML/JSON/object keys (`Property`) in blue (matching `Function`'s calibrated
    // blue hue) while keeping `String` values in green (`from_kit` hue 145°).
    base.with(
        rune_kit::syntax::Syntax::Property,
        base.color(rune_kit::syntax::Syntax::Function),
    )
}

pub fn view<S: 'static>(
    state: &S,
    key: String,
    get: impl Fn(&S) -> &DiffState + 'static,
    get_mut: impl Fn(&mut S) -> &mut DiffState + 'static,
    comment: Option<LineAction<S>>,
) -> El {
    let single_file = get(state).files().len() == 1;
    let k = kit(dark());
    let locale = crate::catalogue::render_locale(|| "en");
    let code_font = rune::TextStyle {
        size: 12.0,
        line_height: 18.0,
        ..k.ty.mono
    };
    let mut view = rune_kit::diff::DiffView::new(get, get_mut)
        .key(key)
        .scroll_bar_styled(crate::layout::scroll_bar_style())
        .code_font(code_font)
        .syntax_theme(diff_syntax_theme(&k))
        .labels(diff_labels(locale));
    if single_file {
        view = view.header_height(0.0);
    }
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

    #[test]
    fn diff_labels_localize_fold_and_comment_controls_in_french_and_english() {
        use rune_kit::diff::DiffLabel;

        let fr = diff_labels("fr");
        assert_eq!(
            fr(DiffLabel::CommentLine).as_deref(),
            Some("Ajouter au prompt")
        );
        assert_eq!(fr(DiffLabel::UnchangedLines(1)).as_deref(), Some("1 ligne"));
        assert_eq!(
            fr(DiffLabel::UnchangedLines(24)).as_deref(),
            Some("24 lignes")
        );
        assert_eq!(
            fr(DiffLabel::ShowMoreLinesAbove(1)).as_deref(),
            Some("Afficher 1 ligne au-dessus")
        );
        assert_eq!(
            fr(DiffLabel::ShowMoreLinesAbove(20)).as_deref(),
            Some("Afficher 20 lignes au-dessus")
        );
        assert_eq!(
            fr(DiffLabel::ShowMoreLinesBelow(1)).as_deref(),
            Some("Afficher 1 ligne en dessous")
        );
        assert_eq!(
            fr(DiffLabel::ShowMoreLinesBelow(20)).as_deref(),
            Some("Afficher 20 lignes en dessous")
        );
        assert_eq!(
            fr(DiffLabel::ShowHiddenLines(1)).as_deref(),
            Some("Afficher 1 ligne masquée")
        );
        assert_eq!(
            fr(DiffLabel::ShowHiddenLines(20)).as_deref(),
            Some("Afficher 20 lignes masquées")
        );
        assert_eq!(
            fr(DiffLabel::ShowAllLines(48)).as_deref(),
            Some("Tout afficher")
        );
        assert_eq!(
            fr(DiffLabel::UnchangedLinesBefore {
                count: 15,
                header: "@@ -20,3 +20,3 @@",
            })
            .as_deref(),
            Some("15 lignes · @@ -20,3 +20,3 @@")
        );

        let en = diff_labels("en");
        assert_eq!(en(DiffLabel::CommentLine).as_deref(), Some("Add to prompt"));
        assert_eq!(en(DiffLabel::UnchangedLines(1)).as_deref(), Some("1 line"));
        assert_eq!(
            en(DiffLabel::UnchangedLines(24)).as_deref(),
            Some("24 lines")
        );
        assert_eq!(
            en(DiffLabel::ShowMoreLinesAbove(1)).as_deref(),
            Some("Show 1 more line above")
        );
        assert_eq!(
            en(DiffLabel::ShowMoreLinesAbove(20)).as_deref(),
            Some("Show 20 more lines above")
        );
        assert_eq!(
            en(DiffLabel::ShowMoreLinesBelow(1)).as_deref(),
            Some("Show 1 more line below")
        );
        assert_eq!(
            en(DiffLabel::ShowMoreLinesBelow(20)).as_deref(),
            Some("Show 20 more lines below")
        );
        assert_eq!(
            en(DiffLabel::ShowHiddenLines(1)).as_deref(),
            Some("Show 1 hidden line")
        );
        assert_eq!(
            en(DiffLabel::ShowHiddenLines(20)).as_deref(),
            Some("Show 20 hidden lines")
        );
        assert_eq!(en(DiffLabel::ShowAllLines(48)).as_deref(), Some("Show all"));

        // Every supported locale produces distinct, non-empty directional labels, and unknown
        // locales fall back cleanly to English.
        for locale in [
            "en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans",
        ] {
            let loc = diff_labels(locale);
            let above = loc(DiffLabel::ShowMoreLinesAbove(20)).expect("above label");
            let below = loc(DiffLabel::ShowMoreLinesBelow(20)).expect("below label");
            let hidden = loc(DiffLabel::ShowHiddenLines(20)).expect("hidden label");
            assert_ne!(
                above, below,
                "above/below fold labels must stay distinct in locale {locale}"
            );
            assert_ne!(
                above, hidden,
                "above/hidden fold labels must stay distinct in locale {locale}"
            );
            assert_ne!(
                below, hidden,
                "below/hidden fold labels must stay distinct in locale {locale}"
            );
            assert!(
                above.contains("20") && below.contains("20") && hidden.contains("20"),
                "directional fold labels must include count in locale {locale}"
            );
        }
        let fallback = diff_labels("xx");
        assert_eq!(
            fallback(DiffLabel::ShowMoreLinesAbove(20)).as_deref(),
            Some("Show 20 more lines above")
        );
        assert_eq!(
            fallback(DiffLabel::ShowMoreLinesBelow(20)).as_deref(),
            Some("Show 20 more lines below")
        );
    }

    #[test]
    fn ba71_yaml_diff_syntax_colors_keys_blue_and_string_values_green() {
        let sample = "name: \"codenomad\"\nport: 4096\n";
        let tokens = Highlighter::builtin().highlight(Some("yaml"), sample);
        let name_range = 0..4;
        let value_range = sample.find("\"codenomad\"").unwrap();
        let key_paint = tokens
            .iter()
            .find(|(r, _)| r.start <= name_range.start && r.end >= name_range.end)
            .map(|(_, p)| *p)
            .expect("YAML key must be tokenized");
        let value_paint = tokens
            .iter()
            .find(|(r, _)| r.start <= value_range && r.end > value_range)
            .map(|(_, p)| *p)
            .expect("YAML string value must be tokenized");
        for dark in [false, true] {
            let theme = diff_syntax_theme(&kit(dark));
            let key_color = theme.paint(key_paint);
            let value_color = theme.paint(value_paint);
            assert!(
                key_color.b > key_color.r && key_color.b > key_color.g,
                "YAML key must render blue (dark={dark}, paint={key_paint:?}): {key_color:?}"
            );
            assert!(
                value_color.g > value_color.r && value_color.g > value_color.b,
                "YAML string value must render green (dark={dark}, paint={value_paint:?}): {value_color:?}"
            );
        }
    }

    #[test]
    fn split_unwrapped_view_keeps_single_line_height_and_scrolls_to_measured_end() {
        let long = "const measured_split_diff_column_token = alpha_beta_gamma; ".repeat(4);
        let mut state = DiffState::new(vec![FileDiff::from_texts(
            "wide.ts",
            &format!("{long}\n"),
            &format!("{long}// tail\n"),
        )]);
        state.set_mode(DiffMode::Split);
        state.set_wrap(false);

        let mut rt = rune::Runtime::new(
            state,
            |s, cx| {
                crate::layout::render_with_dark(cx, true, |_| {
                    rune::col().w_full().h_full().child(view(
                        s,
                        "git-diff-split-unwrap".into(),
                        |s: &DiffState| s,
                        |s: &mut DiffState| s,
                        None,
                    ))
                })
            },
            (480.0, 260.0),
            rune::Env::new(true, 1.0),
        );
        let settle = |rt: &mut rune::Runtime<DiffState>| {
            for _ in 0..30 {
                rt.frame(0.016);
            }
        };
        rt.frame(0.0);
        settle(&mut rt);

        let find = |rt: &rune::Runtime<DiffState>, suffix: &str| {
            let tail = format!("/{suffix}");
            rt.elements()
                .into_iter()
                .find(|el| el.path.ends_with(&tail) && !el.exiting)
                .unwrap_or_else(|| panic!("missing diff element ending with {tail}"))
        };

        let old_text = find(&rt, "df0.o1/old/code/text");
        let new_text = find(&rt, "df0.o1/new/code/text");
        let old_num = find(&rt, "df0.o1/old/n");
        let new_num = find(&rt, "df0.o1/new/n");
        let divider = find(&rt, "df0.o1/divider");
        assert_eq!(
            old_text.rect[3], 18.0,
            "unwrapped split old line must stay single-line (18 pt): {:?}",
            old_text.rect
        );
        assert_eq!(
            new_text.rect[3], 18.0,
            "unwrapped split new line must stay single-line (18 pt): {:?}",
            new_text.rect
        );
        assert!(
            new_text.rect[2] > 480.0,
            "wide unwrapped line must exceed viewport width: {:?}",
            new_text.rect
        );

        let old_x0 = old_text.rect[0];
        let new_x0 = new_text.rect[0];
        let old_num_x0 = old_num.rect[0];
        let new_num_x0 = new_num.rect[0];
        let divider_x0 = divider.rect[0];

        rt.wheel_xy(240.0, 80.0, -240.0, 0.0);
        settle(&mut rt);

        let old_dx = old_x0 - find(&rt, "df0.o1/old/code/text").rect[0];
        let new_dx = new_x0 - find(&rt, "df0.o1/new/code/text").rect[0];
        assert!(old_dx > 80.0, "old pane must scroll horizontally: {old_dx}");
        assert!(
            (old_dx - new_dx).abs() < 0.5,
            "split panes must scroll synchronously: old={old_dx}, new={new_dx}"
        );
        assert!(
            (find(&rt, "df0.o1/old/n").rect[0] - old_num_x0).abs() < 0.5
                && (find(&rt, "df0.o1/new/n").rect[0] - new_num_x0).abs() < 0.5
                && (find(&rt, "df0.o1/divider").rect[0] - divider_x0).abs() < 0.5,
            "gutters and split divider must stay pinned during horizontal scroll"
        );

        for _ in 0..20 {
            rt.wheel_xy(240.0, 80.0, -400.0, 0.0);
            settle(&mut rt);
        }
        let end_text = find(&rt, "df0.o1/new/code/text");
        let end_pane = find(&rt, "df0.o1/new/code");
        let text_right = end_text.rect[0] + end_text.rect[2];
        let pane_right = end_pane.rect[0] + end_pane.rect[2];
        assert!(
            text_right <= pane_right + 1.0 && text_right >= end_pane.rect[0],
            "trailing end of measured unwrapped line must be reachable: text={:?}, pane={:?}",
            end_text.rect,
            end_pane.rect
        );
    }

    #[test]
    fn single_file_view_omits_header_and_multi_file_view_keeps_headers() {
        fn count_headings(node: &serde_json::Value) -> usize {
            let own = usize::from(node.get("role").and_then(|v| v.as_str()) == Some("heading"));
            let kids = node
                .get("children")
                .and_then(|v| v.as_array())
                .map_or(0, |a| a.iter().map(count_headings).sum());
            own + kids
        }

        let single = DiffState::new(vec![FileDiff::from_texts(
            "src/a.rs",
            "let a = 1;\n",
            "let a = 2;\n",
        )]);
        let mut single_rt = rune::Runtime::new(
            single,
            |s, cx| {
                crate::layout::render_with_dark(cx, true, |_| {
                    rune::col().w_full().h_full().child(view(
                        s,
                        "single-file-diff".into(),
                        |s: &DiffState| s,
                        |s: &mut DiffState| s,
                        None,
                    ))
                })
            },
            (480.0, 200.0),
            rune::Env::new(true, 1.0),
        );
        single_rt.frame(0.0);
        assert_eq!(
            count_headings(&single_rt.accessibility_json()),
            0,
            "single-file diff view must not emit a hidden heading"
        );
        let first_row = single_rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref().is_some_and(|k| k.starts_with("df0.")))
            .expect("first single-file diff row");
        assert!(
            first_row.rect[1].abs() < 0.5,
            "first single-file diff row must start at y=0: {:?}",
            first_row.rect
        );

        let multi = DiffState::new(vec![
            FileDiff::from_texts("src/a.rs", "let a = 1;\n", "let a = 2;\n"),
            FileDiff::from_texts("src/b.rs", "let b = 1;\n", "let b = 2;\n"),
        ]);
        let mut multi_rt = rune::Runtime::new(
            multi,
            |s, cx| {
                crate::layout::render_with_dark(cx, true, |_| {
                    rune::col().w_full().h_full().child(view(
                        s,
                        "multi-file-diff".into(),
                        |s: &DiffState| s,
                        |s: &mut DiffState| s,
                        None,
                    ))
                })
            },
            (480.0, 320.0),
            rune::Env::new(true, 1.0),
        );
        multi_rt.frame(0.0);
        assert_eq!(
            count_headings(&multi_rt.accessibility_json()),
            2,
            "multi-file diff view must keep file headings"
        );
    }
}
