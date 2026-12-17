use super::{drawing_width, metrics_for};
use rune::TextStyle;
use rune::text::RichLayoutOptions;
#[cfg(test)]
use rune::text::TextSystem;
use rune_kit::code_editor::{CodeLayoutOptions, CodeLayoutSnapshot};

// Matches Rune's text commit slack (crates/rune/src/runtime/commit/text_layout.rs).
const FIT_SLACK: f32 = 1.0 / 256.0;

/// The logical gutter line, UTF-16 column of its top visible wrapped segment,
/// and sub-line vertical offset within that segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineAnchor {
    line: usize,
    column: usize,
    subline: f32,
}

impl LineAnchor {
    pub fn new(line: usize, column: usize) -> Self {
        Self {
            line,
            column,
            subline: 0.0,
        }
    }

    pub fn line(self) -> usize {
        self.line
    }

    pub fn at_line(self, line: usize) -> Self {
        Self { line, ..self }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct SourceLayout {
    wrap_width: Option<f32>,
    style: TextStyle,
    padding: f32,
}

fn utf16_units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn byte_at_utf16_column(text: &str, column: usize) -> usize {
    let mut offset = 0;
    let mut units = 0;
    for ch in text.chars() {
        units += ch.len_utf16();
        if units > column {
            break;
        }
        offset += ch.len_utf8();
    }
    offset
}

fn is_plain_single_row(line: &str, wrap_width: Option<f32>) -> bool {
    line.is_empty()
        || (wrap_width.is_none()
            && line.is_ascii()
            && !line.as_bytes().iter().any(|&b| b == 0x0b || b == 0x0c))
}

#[cfg(test)]
fn build_text_system(style: TextStyle) -> TextSystem {
    const PROBE: &str = "iW0m ";
    let live = rune::text::advance(PROBE, style);
    let app_families = crate::layout::font_families();
    let build = |families: (&str, &str)| {
        // Guard keeps TextSystem::new from mutating process-wide measure fonts.
        let _guard = rune::text::with_families(families.0, families.1);
        TextSystem::new(&[], families)
    };
    let mut ts = build(app_families);
    let width = ts.layout_rich(PROBE, &[], style, 1.0, None).full_width();
    if (width - live).abs() <= 0.01 || app_families == ("Inter", "Inter") {
        return ts;
    }
    build(("Inter", "Inter"))
}

impl SourceLayout {
    pub(super) fn new(dark: bool, text: &str, wrap: bool, width: Option<f32>) -> Self {
        let m = metrics_for(dark);
        Self {
            wrap_width: width
                .filter(|w| wrap && w.is_finite())
                .map(|w| (drawing_width(dark, text, w) - 2.0 * m.padding).max(1.0)),
            style: m.style,
            padding: m.padding,
        }
    }

    pub fn width_key(self) -> u32 {
        self.wrap_width.map_or(0, f32::to_bits)
    }

    pub(super) fn wrap_width(self) -> Option<f32> {
        self.wrap_width
    }

    // Limit the snapshot to the target line: a full snapshot would copy and
    // shape even the part of the document below the viewport.
    fn snapshot(self, line: &str) -> CodeLayoutSnapshot {
        CodeLayoutSnapshot::build(
            line,
            &[],
            CodeLayoutOptions {
                wrap_width: self.wrap_width.map(|w| w + FIT_SLACK),
                wrap_anywhere: true,
                ..CodeLayoutOptions::new(self.style)
            },
        )
    }

    fn line_height(self, line: &str) -> f32 {
        if is_plain_single_row(line, self.wrap_width) {
            return self.style.line_px();
        }
        rune::text::measure_line_metrics_with(
            line,
            self.style,
            self.wrap_width.map(|w| w + FIT_SLACK),
            RichLayoutOptions::new()
                .direction(rune::Direction::Ltr)
                .wrap_anywhere(),
        )
        .last()
        .map_or(self.style.line_px(), |row| {
            row.block_max.max(self.style.line_px())
        })
    }

    pub fn capture(self, text: &str, offset: f32) -> Option<LineAnchor> {
        let mut delta = offset - self.padding;
        if !delta.is_finite() || delta < 0.0 {
            return None;
        }
        for (line, raw) in text.split('\n').enumerate() {
            let trimmed = raw.trim_end_matches('\r');
            let height = self.line_height(trimmed);
            if delta >= height {
                delta -= height;
                continue;
            }
            let (byte, top) = if is_plain_single_row(trimmed, self.wrap_width) {
                (0, 0.0)
            } else {
                let row = self.snapshot(trimmed).visual_row_at_y(delta)?;
                (row.byte_start, row.y)
            };
            return Some(LineAnchor {
                line,
                column: utf16_units(&trimmed[..byte]),
                subline: (delta - top).max(0.0),
            });
        }
        None
    }

    pub fn restore(self, text: &str, anchor: LineAnchor) -> Option<f32> {
        let mut y = self.padding;
        for (line, raw) in text.split('\n').enumerate() {
            let trimmed = raw.trim_end_matches('\r');
            if line == anchor.line {
                if is_plain_single_row(trimmed, self.wrap_width) {
                    let limit = (self.style.line_px() - 0.001).max(0.0);
                    return Some(y + anchor.subline.clamp(0.0, limit));
                }
                let byte = byte_at_utf16_column(trimmed, anchor.column);
                let row = self.snapshot(trimmed).visual_row_for_byte(byte)?;
                return Some(y + row.y + anchor.subline.clamp(0.0, (row.height - 0.001).max(0.0)));
            }
            y += self.line_height(trimmed);
        }
        None
    }

    /// Compute the `(x, y)` drawing coordinates of `byte_offset` in `text`,
    /// accounting for top padding, wrapped sub-lines when wrap is active,
    /// and horizontal character advance from the line start when unwrapped.
    pub fn offset_position(self, text: &str, byte_offset: usize) -> Option<(f32, f32)> {
        let target = byte_offset.min(text.len());
        let mut y = self.padding;
        let mut line_start = 0;
        for raw in text.split('\n') {
            let line_end = line_start + raw.len();
            let trimmed = raw.trim_end_matches('\r');
            if target <= line_end {
                let byte = trimmed.floor_char_boundary(target - line_start);
                // Mandatory breaks can start a new visual row even without wrapping.
                let mut start = 0;
                if !is_plain_single_row(trimmed, self.wrap_width) {
                    let row = self.snapshot(trimmed).visual_row_for_byte(byte)?;
                    y += row.y;
                    start = row.byte_start;
                }
                let x = if self.wrap_width.is_none() && start < byte {
                    rune::text::advance(&trimmed[start..byte], self.style)
                } else {
                    0.0
                };
                return Some((x, y));
            }
            y += self.line_height(trimmed);
            line_start = line_end + 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_rows(
        ts: &mut TextSystem,
        line: &str,
        style: TextStyle,
        width: f32,
    ) -> Vec<(std::ops::Range<usize>, f32)> {
        let options = RichLayoutOptions::new()
            .direction(rune::Direction::Ltr)
            .wrap_anywhere();
        let layout = ts.layout_rich_with(line, &[], style, 1.0, Some(width + FIT_SLACK), options);
        layout
            .lines()
            .map(|l| (l.text_range(), l.metrics().block_min_coord))
            .collect()
    }

    #[test]
    fn segment_anchor_matches_parley_row_starts_across_widths_and_punctuation() {
        let m = metrics_for(false);
        let style = m.style;
        let inset = m.padding;
        // Initialize measure state before checking font_epoch invariance.
        let _ = rune::text::advance("0", style);
        let epoch_before = rune::text::font_epoch();
        let mut oracle = build_text_system(style);
        let samples = [
            "long prefix ".repeat(25),
            "a".repeat(220),
            format!("aa {} tail", "b".repeat(120)),
            format!("   {} tail", "b".repeat(120)),
            "pre aa?bbbb ".repeat(15),
            "aa fo/bar ".repeat(15),
            "src/components/workspace-file-viewer/very-long-segment-name.tsx ".repeat(8),
            "value -1234567890 offset -9876543210 ".repeat(12),
            "un mot été 🦀 日本語テスト ".repeat(16),
            format!("\t\tindented  {}", "token ".repeat(30)),
        ];
        for sample in &samples {
            for width in [60.0, 120.0, 210.0, 340.0] {
                let rows = layout_rows(&mut oracle, sample, style, width);
                assert!(rows.len() > 2, "sample did not wrap at {width}: {sample}");
                let layout = SourceLayout {
                    wrap_width: Some(width),
                    style,
                    padding: inset,
                };
                for (row, (range, top)) in rows.iter().enumerate() {
                    let y = inset + top + 3.5;
                    let anchor = layout.capture(sample, y).expect("anchor");
                    assert_eq!(anchor.line, 0);
                    assert!(
                        (anchor.subline - 3.5).abs() < 0.01,
                        "width={width} row={row} top={top} subline={} in {sample:?}",
                        anchor.subline
                    );
                    let captured_byte = byte_at_utf16_column(sample, anchor.column);
                    assert_eq!(
                        captured_byte, range.start,
                        "width={width} row={row} range={range:?} captured={captured_byte} in {sample:?}"
                    );
                    for target_width in [50.0, 95.0, 160.0, 260.0, 420.0] {
                        let target_rows = layout_rows(&mut oracle, sample, style, target_width);
                        let expected_top = target_rows
                            .iter()
                            .find(|(r, _)| r.contains(&range.start))
                            .unwrap_or(target_rows.last().unwrap())
                            .1;
                        let target_layout = SourceLayout {
                            wrap_width: Some(target_width),
                            style,
                            padding: inset,
                        };
                        let restored = target_layout.restore(sample, anchor).expect("restored");
                        let expected_y = inset + expected_top + 3.5;
                        assert!(
                            (restored - expected_y).abs() < 0.01,
                            "width={width}->{target_width} row={row} start={} expected_y={expected_y} got {restored} in {sample:?}",
                            range.start
                        );
                    }
                }
            }
        }
        assert_eq!(rune::text::font_epoch(), epoch_before);
    }

    #[test]
    fn segment_anchor_handles_crlf_leading_line_separators_unwrapped_and_non_finite() {
        let m = metrics_for(false);
        let style = m.style;
        let inset = m.padding;
        let line_height = style.line_px();
        let mut oracle = build_text_system(style);
        let first_line = "alpha beta gamma ".repeat(20);
        let text = format!("{first_line}\r\nsecond");
        let narrow = SourceLayout {
            wrap_width: Some(150.0),
            style,
            padding: inset,
        };
        let wide = SourceLayout {
            wrap_width: Some(320.0),
            style,
            padding: inset,
        };
        let unwrapped = SourceLayout {
            wrap_width: None,
            style,
            padding: inset,
        };
        let row5_top = layout_rows(&mut oracle, &first_line, style, 150.0)[5].1;
        let anchor = narrow.capture(&text, inset + row5_top + 2.0).unwrap();
        assert_eq!(anchor.line, 0);
        assert!(anchor.column > 0);
        assert!((anchor.subline - 2.0).abs() < 0.01);
        let wide_y = wide.restore(&text, anchor).unwrap();
        assert!(wide_y > inset + line_height && wide_y < inset + row5_top);
        assert_eq!(unwrapped.restore(&text, anchor), Some(inset + 2.0));
        let shortened = "short\r\nsecond";
        assert_eq!(narrow.restore(shortened, anchor), Some(inset + 2.0));

        // Leading Unicode line/paragraph separators capture row 1 with its own subline.
        for sep in ['\u{2028}', '\u{2029}'] {
            let line = format!("{sep}x");
            let anchor = unwrapped.capture(&line, inset + line_height + 2.0).unwrap();
            assert_eq!(anchor.line, 0);
            assert_eq!(anchor.column, 1);
            assert!((anchor.subline - 1.5).abs() <= 0.6, "{anchor:?}");
            let replaced = unwrapped.restore("x", anchor).unwrap();
            assert!((replaced - (inset + anchor.subline)).abs() < 0.01);
        }

        // Non-finite inputs fail safely.
        assert!(narrow.capture(&text, f32::NAN).is_none());
        assert!(narrow.capture(&text, f32::INFINITY).is_none());
        assert_eq!(
            SourceLayout::new(false, &text, true, Some(f32::INFINITY)).width_key(),
            0
        );
    }

    #[test]
    fn unwrapped_search_follows_unicode_line_separator() {
        for sep in ['\u{2028}', '\u{2029}'] {
            let text = format!("long prefix{sep}cible");
            let layout = SourceLayout::new(false, &text, false, Some(220.0));
            let offset = text.find("cible").unwrap();
            let anchor = LineAnchor::new(0, utf16_units(&text[..offset]));
            let target = layout.restore(&text, anchor).unwrap();
            assert!(target > layout.padding);
            assert_eq!(layout.offset_position(&text, offset), Some((0.0, target)));
            let (x, _) = layout.offset_position("cible", 1).unwrap();
            assert!(x > 0.0);
            assert_eq!(layout.offset_position(&text, offset + 1), Some((x, target)));
        }
    }

    #[test]
    fn offset_position_accounts_for_wrapped_rows_padding_and_horizontal_scroll() {
        let m = metrics_for(true);
        let long_line = format!("{}needle", "word ".repeat(40));
        let text = format!("{long_line}\nsecond line target");
        let needle_offset = long_line.find("needle").unwrap();
        let second_offset = text.find("target").unwrap();

        let wrapped = SourceLayout::new(true, &text, true, Some(220.0));
        let (wx, wy) = wrapped.offset_position(&text, needle_offset).unwrap();
        assert_eq!(wx, 0.0);
        assert!(
            wy > m.padding + m.style.line_px(),
            "wrapped needle should land on a later sub-line (y={wy})"
        );
        let (_, second_y) = wrapped.offset_position(&text, second_offset).unwrap();
        assert!(
            second_y > wy,
            "line after wrapped paragraph must account for wrapped height ({second_y} > {wy})"
        );

        let unwrapped = SourceLayout::new(true, &text, false, Some(220.0));
        let (ux, uy) = unwrapped.offset_position(&text, needle_offset).unwrap();
        assert_eq!(uy, m.padding);
        assert!(
            ux > 200.0,
            "unwrapped far-right match should report non-zero x advance (x={ux})"
        );
    }
}
