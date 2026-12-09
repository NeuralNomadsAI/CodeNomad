use crate::{layout::dark, tokens};
use rune::{Color, El, Span};
use rune_kit::ansi_log::{AnsiLine, AnsiLog, AnsiPalette, AnsiResolved, AnsiStyle, AnsiUnderline};

#[cfg(test)]
mod tests;

// Cap styled and decorated ranges per block across the initial 10,000-unit window.
const COPY_RUN_LIMIT: usize = 4096;
const LINE_WORK_LIMIT: usize = 2_000_000;
const WINDOW_WORK_LIMIT: usize = 16_000_000;

const ESCAPED: [&str; 5] = ["\\u001b", "\\u001B", "\\x1b", "\\x1B", "\\033"];

// The same 16 named colors as Solid's ansi-sequence-parser.
const COLORS: [u32; 16] = [
    0x000000, 0xbb0000, 0x00bb00, 0xbbbb00, 0x0000bb, 0xff00ff, 0x00bbbb, 0xeeeeee, 0x555555,
    0xff5555, 0x00ff00, 0xffff55, 0x5555ff, 0xff55ff, 0x55ffff, 0xffffff,
];

fn rgb(red: u32, green: u32, blue: u32) -> Color {
    let linear = |byte: u32| rune::color::srgb_decode(byte as f32 / 255.0);
    Color {
        r: linear(red),
        g: linear(green),
        b: linear(blue),
        a: 1.0,
    }
}

/// CodeNomad's 16-colour ANSI palette mapped to the active appearance's inset surface and ink.
pub fn palette() -> AnsiPalette {
    let metrics = tokens(dark());
    AnsiPalette {
        colors: COLORS.map(|value| rgb(value >> 16, value >> 8 & 255, value & 255)),
        default_fg: metrics.color("text-primary"),
        default_bg: metrics.color("surface-inset"),
        dim_alpha: 0.7,
    }
}

pub fn present(source: &str) -> bool {
    source.contains('\u{1b}') || ESCAPED.iter().any(|escape| source.contains(escape))
}

// Feed UTF-8 text into `AnsiLog`, decoding literal backslash-escaped SGR prefixes (such as
// `\x1b[31m`) while forwarding raw escapes straight to `AnsiLog::push`. Returns the number of
// bytes consumed; while streaming, an incomplete backslash-escaped SGR tail stays unconsumed.
fn feed_into(log: &mut AnsiLog, mut source: &str, streaming: bool) -> usize {
    if !source.contains('\\') {
        log.push(source);
        return source.len();
    }
    let total = source.len();
    while let Some(index) = source.find('\\') {
        log.push(&source[..index]);
        let rest = &source[index..];
        if let Some(escape) = ESCAPED.iter().find(|escape| rest.starts_with(**escape)) {
            let tail = &rest[escape.len()..];
            if streaming && tail.is_empty() {
                return total - rest.len();
            }
            if tail.starts_with('[') {
                let end = tail.as_bytes()[1..]
                    .iter()
                    .position(|&byte| !byte.is_ascii_digit() && !matches!(byte, b';' | b':'))
                    .map(|idx| idx + 1);
                if streaming && end.is_none() && rest.len() <= 256 {
                    return total - rest.len();
                }
                if let Some(end) = end.filter(|&idx| tail.as_bytes()[idx] == b'm') {
                    log.push("\u{1b}");
                    log.push(&tail[..=end]);
                    source = &tail[end + 1..];
                    continue;
                }
            }
            log.push(escape);
            source = tail;
        } else if streaming
            && ESCAPED
                .iter()
                .any(|escape| escape.starts_with(rest) && *escape != rest)
        {
            return total - rest.len();
        } else {
            log.push("\\");
            source = &rest[1..];
        }
    }
    log.push(source);
    total
}

fn parse(source: &str) -> AnsiLog {
    let mut log = AnsiLog::new();
    feed_into(&mut log, source, false);
    log.finish();
    log
}

/// Retains parsed style and text when a bounded preview grows by append.
#[derive(Default)]
pub struct Stream {
    source: String,
    consumed: usize,
    log: AnsiLog,
}

impl Stream {
    /// Creates an incremental stream capped to retaining at most `max_lines` most-recent lines.
    pub fn with_max_lines(max_lines: usize) -> Self {
        Self {
            source: String::new(),
            consumed: 0,
            log: AnsiLog::with_max_lines(max_lines),
        }
    }

    /// Borrows the underlying incremental [`AnsiLog`].
    pub fn log(&self) -> &AnsiLog {
        &self.log
    }

    fn update(&mut self, source: &str) -> &AnsiLog {
        if !source.starts_with(&self.source) {
            self.source.clear();
            self.consumed = 0;
            self.log.clear();
        }
        self.source.push_str(&source[self.source.len()..]);
        self.consumed += feed_into(&mut self.log, &source[self.consumed..], true);
        &self.log
    }

    pub fn code(
        &mut self,
        source: &str,
        wrap: bool,
        query: Option<crate::timeline::search::Query<'_>>,
    ) -> El {
        render(self.update(source), wrap, query)
    }
}

pub fn code(source: &str, wrap: bool) -> El {
    let (text, resolved) = styled(&parse(source));
    super::markdown::code_body(body_el(&text, resolved), wrap)
}

pub fn search_code(
    source: &str,
    wrap: bool,
    query: Option<crate::timeline::search::Query<'_>>,
) -> El {
    render(&parse(source), wrap, query)
}

fn render(log: &AnsiLog, wrap: bool, query: Option<crate::timeline::search::Query<'_>>) -> El {
    let (text, resolved) = styled(log);
    let body = crate::timeline::search::ink(body_el(&text, resolved), &text, query);
    super::tool_card::code_body(body, wrap)
}

fn body_el(text: &str, resolved: AnsiResolved) -> El {
    let mut body = if resolved.spans.is_empty() {
        rune::text(text)
    } else {
        rune::rich(text, resolved.spans).span_radius(0.0)
    };
    if !resolved.strikes.is_empty() {
        body = body.strikes(resolved.strikes);
    }
    if !resolved.overlines.is_empty() {
        body = body.overlines(resolved.overlines);
    }
    if !resolved.double_underlines.is_empty() {
        body = body.double_underlines(resolved.double_underlines);
    }
    body
}

type Decoration = (usize, usize, Option<Color>);

#[derive(Clone, Copy, PartialEq)]
struct ResolvedStyle {
    fg: Option<Color>,
    bg: Option<Color>,
    underline_color: Option<Color>,
    bold: bool,
    italic: bool,
    underline: AnsiUnderline,
    strike: bool,
    overline: bool,
    hidden: bool,
}

impl ResolvedStyle {
    fn from_ansi(st: AnsiStyle, pal: &AnsiPalette) -> Self {
        let raw_fg = st.fg.map(|c| pal.resolve(c));
        let raw_bg = st.bg.map(|c| pal.resolve(c));
        let (mut fg, bg) = if st.inverse {
            (
                Some(raw_bg.unwrap_or(pal.default_bg)),
                Some(raw_fg.unwrap_or(pal.default_fg)),
            )
        } else {
            (raw_fg, raw_bg)
        };
        if st.dim {
            let factor = pal.dim_alpha.clamp(0.0, 1.0);
            let base = fg.unwrap_or(pal.default_fg);
            fg = Some(base.alpha(base.a * factor));
        }
        if st.hidden {
            return Self {
                fg: Some(Color::TRANSPARENT),
                bg,
                underline_color: None,
                bold: st.bold,
                italic: st.italic,
                underline: AnsiUnderline::None,
                strike: false,
                overline: false,
                hidden: true,
            };
        }
        Self {
            fg,
            bg,
            underline_color: st.underline_color.map(|c| pal.resolve(c)),
            bold: st.bold,
            italic: st.italic,
            underline: st.underline,
            strike: st.strikethrough,
            overline: st.overline,
            hidden: false,
        }
    }

    fn is_visible(&self) -> bool {
        self.fg.is_some()
            || self.bg.is_some()
            || self.bold
            || self.italic
            || self.underline != AnsiUnderline::None
            || self.strike
            || self.overline
            || self.hidden
    }
}

fn joins(
    ascii: bool,
    end: usize,
    style: ResolvedStyle,
    next_start: usize,
    next: ResolvedStyle,
) -> bool {
    // Budget Unicode underline runs separately so a long run cannot swallow a short one.
    (ascii || style.underline != AnsiUnderline::Single) && end == next_start && style == next
}

fn styled(log: &AnsiLog) -> (String, AnsiResolved) {
    if log.lines().all(AnsiLine::is_plain) {
        return (log.plain_text(), AnsiResolved::default());
    }
    let pal = palette();
    let bold_weight = tokens(dark()).number("font-weight-semibold").px();
    let mut resolved = AnsiResolved::default();
    let mut window_budget = WINDOW_WORK_LIMIT;
    let mut previous_content_end = 0;
    let line_count = log.line_count();
    let mut text = Vec::with_capacity(log.lines().map(|l| l.text().len() + 1).sum::<usize>() + 1);

    for (line_idx, line) in log.lines().enumerate() {
        if line_idx > 0 {
            text.push(b'\n');
        }
        let line_start = text.len();
        text.extend_from_slice(line.text().as_bytes());
        let line_end = text.len();
        let has_nl = line_idx + 1 < line_count || log.has_trailing_newline();
        let line_len = (line_end - line_start) + usize::from(has_nl);

        if !line.is_plain() {
            let ascii = line.text().is_ascii();
            let mut line_budget = LINE_WORK_LIMIT;
            let mut line_styles: Vec<(usize, usize, ResolvedStyle)> =
                Vec::with_capacity(line.runs().len());
            for run in line.runs() {
                let rs = ResolvedStyle::from_ansi(run.style, &pal);
                if !rs.is_visible() {
                    continue;
                }
                let abs_start = line_start + run.start;
                let abs_end = line_start + run.end;
                if let Some((_, prev_end, prev_rs)) = line_styles.last_mut()
                    && joins(ascii, *prev_end, *prev_rs, abs_start, rs)
                {
                    *prev_end = abs_end;
                } else {
                    line_styles.push((abs_start, abs_end, rs));
                }
            }
            let mut remaining = line_styles.len();
            for (start, end, rs) in line_styles {
                remaining -= 1;
                // Reserve the base paint passes before spending the remainder on decorations.
                let ink_reserve = line_len.saturating_mul(remaining);
                let mut decoration_budget = line_budget
                    .min(window_budget)
                    .saturating_sub(line_len.saturating_add(ink_reserve));
                let mut charge = |cost| {
                    if cost > line_budget || cost > window_budget {
                        return false;
                    }
                    line_budget -= cost;
                    window_budget -= cost;
                    true
                };
                if !charge(line_len) {
                    // The native source stays available to Copy; keep conceal even without ink.
                    if rs.hidden {
                        text[start..end].fill(b' ');
                    }
                    continue;
                }
                let mut span = Span::new(start, end);
                if let Some(fg) = rs.fg {
                    span = span.color(fg);
                }
                if let Some(bg) = rs.bg {
                    span = span.bg(bg, 0.0);
                }
                if rs.bold {
                    span = span.weight(bold_weight);
                }
                if rs.italic {
                    span = span.italic();
                }
                if rs.underline == AnsiUnderline::Single {
                    let scalar_runs = if ascii {
                        1
                    } else {
                        text[start..end]
                            .iter()
                            .filter(|&&byte| byte & 0xc0 != 0x80)
                            .count()
                    };
                    let cost = scalar_runs.saturating_mul(line_len);
                    if cost <= decoration_budget && charge(cost) {
                        decoration_budget -= cost;
                        span =
                            span.underline(rs.underline_color.or(rs.fg).unwrap_or(pal.default_fg));
                    }
                }
                let range_count = |r: &AnsiResolved| {
                    r.spans.len() + r.strikes.len() + r.overlines.len() + r.double_underlines.len()
                };
                if span != Span::new(start, end) {
                    if let Some(last) = resolved.spans.last_mut()
                        && (last.end == span.start
                            || (start == line_start && last.end as usize == previous_content_end))
                        && span
                            == (Span {
                                start: span.start,
                                end: span.end,
                                ..last.clone()
                            })
                    {
                        last.end = span.end;
                    } else if range_count(&resolved) < COPY_RUN_LIMIT {
                        resolved.spans.push(span);
                    } else if rs.hidden {
                        text[start..end].fill(b' ');
                    }
                }
                let mut add_decoration = |list: &mut Vec<Decoration>,
                                          ink: Option<Color>,
                                          used: usize| {
                    if line_len <= decoration_budget && charge(line_len) {
                        decoration_budget -= line_len;
                        if let Some(last) = list.last_mut().filter(|last| {
                            last.2 == ink && matches!(text.get(last.1..start), Some(b"" | b"\n"))
                        }) {
                            last.1 = end;
                        } else if used < COPY_RUN_LIMIT {
                            list.push((start, end, ink));
                        }
                    }
                };
                if rs.strike {
                    let used = range_count(&resolved);
                    add_decoration(
                        &mut resolved.strikes,
                        Some(rs.fg.unwrap_or(pal.default_fg)),
                        used,
                    );
                }
                if rs.overline {
                    let used = range_count(&resolved);
                    add_decoration(
                        &mut resolved.overlines,
                        Some(rs.fg.unwrap_or(pal.default_fg)),
                        used,
                    );
                }
                if rs.underline == AnsiUnderline::Double {
                    let used = range_count(&resolved);
                    add_decoration(
                        &mut resolved.double_underlines,
                        Some(rs.underline_color.or(rs.fg).unwrap_or(pal.default_fg)),
                        used,
                    );
                }
            }
        }
        if line_end > line_start {
            previous_content_end = line_end;
        }
    }
    if log.has_trailing_newline() && !log.is_empty() {
        text.push(b'\n');
    }
    (String::from_utf8(text).unwrap_or_default(), resolved)
}
