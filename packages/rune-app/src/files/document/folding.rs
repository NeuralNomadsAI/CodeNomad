use rune_theme_codenomad::document_reader::editor::{FoldByteMap, FoldMap, FoldRange};
use std::rc::Rc;

const MAX_LINES: usize = 50_000;
const MAX_DEPTH: usize = 256;

#[derive(Default)]
pub(crate) struct Folding {
    revision: Option<u64>,
    ends: Vec<usize>,
    closed: Vec<bool>,
    count: usize,
    generation: u64,
    pub projected: Option<Rc<Projection>>,
}

pub(crate) struct Projection {
    pub text: String,
    /// Full file line indices, in the order shown in the projection.
    pub lines: Vec<usize>,
    offsets: FoldByteMap,
}

impl Projection {
    pub fn file_offset(&self, byte: usize) -> Option<usize> {
        if byte > self.text.len() || !self.text.is_char_boundary(byte) {
            return None;
        }
        Some(self.offsets.display_to_source_byte(byte))
    }
}

impl Folding {
    pub fn sync(&mut self, revision: u64, path: &str, text: &str) {
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.ends = regions(path, text);
            self.closed = vec![false; self.ends.len()];
            self.update(text);
        }
    }

    pub fn ends(&self) -> &[usize] {
        &self.ends
    }

    pub fn collapsed(&self) -> &[bool] {
        &self.closed
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn retained_bytes(&self) -> usize {
        self.ends.capacity() * size_of::<usize>()
            + self.closed.capacity()
            + self.projected.as_ref().map_or(0, |p| {
                p.text.capacity()
                    + p.lines.capacity() * size_of::<usize>()
                    // Start, end and cumulative hidden bytes per concealed span.
                    + p.offsets.span_count() * size_of::<[usize; 3]>()
            })
    }

    pub fn has_regions(&self) -> bool {
        self.count != 0
    }

    pub fn toggle(&mut self, line: usize, text: &str) {
        if self.ends.get(line).is_some_and(|&end| end != 0) {
            self.closed[line] = !self.closed[line];
            self.update(text);
        }
    }

    pub fn all(&mut self, collapse: bool, text: &str) {
        for (closed, end) in self.closed.iter_mut().zip(&self.ends) {
            *closed = collapse && *end != 0;
        }
        self.update(text);
    }

    pub fn restore(
        &mut self,
        closed: &[bool],
        text: &str,
        target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
    ) {
        if self.closed.len() == closed.len() {
            self.closed.copy_from_slice(closed);
            if let Some(target) = target {
                let last = target.end_line.unwrap_or(target.start_line);
                for (line, closed) in self.closed.iter_mut().enumerate() {
                    // A fold hides one-based lines line + 2 through ends[line].
                    if line + 2 <= last && self.ends[line] >= target.start_line {
                        *closed = false;
                    }
                }
            }
            self.update(text);
        }
    }

    fn update(&mut self, text: &str) {
        self.generation = self.generation.wrapping_add(1);
        self.count = self.ends.iter().filter(|&&end| end != 0).count();
        self.projected = self.closed.contains(&true).then(|| {
            let ranges: Vec<_> = self
                .ends
                .iter()
                .enumerate()
                .filter(|&(line, &end)| self.closed[line] && end > line + 1)
                .map(|(line, &end)| FoldRange::collapsed(line, end - 1))
                .collect();
            let map = FoldMap::new(self.ends.len(), &ranges);
            let offsets = map.byte_map(text, None);
            Rc::new(Projection {
                text: offsets.display_text(text).into_owned(),
                lines: map.visible_source_lines(),
                offsets,
            })
        });
    }
}

enum Mode {
    Indentation,
    Headings,
    Brackets { rust: bool },
}

/// One end (exclusive) per logical line. A zero means the line has no foldable body.
fn regions(path: &str, text: &str) -> Vec<usize> {
    let raw_ext = super::extension(path);
    if raw_ext.len() > 8 {
        return Vec::new();
    }
    let mut ext_buf = [0u8; 8];
    for (dst, src) in ext_buf.iter_mut().zip(raw_ext.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    let mode = match &ext_buf[..raw_ext.len()] {
        b"py" | b"pyi" | b"yaml" | b"yml" => Mode::Indentation,
        b"md" | b"markdown" | b"mdx" => Mode::Headings,
        b"rs" => Mode::Brackets { rust: true },
        b"js" | b"jsx" | b"mjs" | b"cjs" | b"ts" | b"tsx" | b"mts" | b"cts" | b"json"
        | b"jsonc" | b"c" | b"cpp" | b"h" | b"hpp" | b"cs" | b"java" | b"go" | b"css" | b"scss" => {
            Mode::Brackets { rust: false }
        }
        _ => return Vec::new(),
    };
    let lines: Vec<_> = text.split('\n').take(MAX_LINES + 1).collect();
    if lines.len() > MAX_LINES {
        return Vec::new();
    }
    let mut ends = vec![0; lines.len()];
    match mode {
        Mode::Indentation => indentation(&lines, &mut ends),
        Mode::Headings => headings(&lines, &mut ends),
        Mode::Brackets { rust } => brackets(&lines, &mut ends, rust),
    }
    ends
}

fn record(ends: &mut [usize], first: usize, end: usize) {
    if end > first + 1 {
        ends[first] = ends[first].max(end);
    }
}

fn indentation(lines: &[&str], ends: &mut [usize]) {
    let mut stack = Vec::new();
    let mut previous = None;
    for (line, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim_start();
        if trimmed.trim_end().is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let width = raw[..raw.len() - trimmed.len()]
            .bytes()
            .fold(0, |n, b| if b == b'\t' { n + 8 - n % 8 } else { n + 1 });
        while let Some(&(parent, indent)) = stack.last() {
            if width > indent {
                break;
            }
            record(ends, parent, previous.map_or(line, |(last, _)| last + 1));
            stack.pop();
        }
        if let Some((parent, indent)) = previous
            && width > indent
        {
            stack.push((parent, indent));
        }
        previous = Some((line, width));
    }
    if let Some((last, _)) = previous {
        for (parent, _) in stack {
            record(ends, parent, last + 1);
        }
    }
}

fn headings(lines: &[&str], ends: &mut [usize]) {
    let mut stack = Vec::new();
    let mut fence = None;
    let mut last_text = false;
    for (line, raw) in lines.iter().enumerate() {
        let text = raw.trim_start_matches(' ');
        let start = text.as_bytes().first().copied().unwrap_or_default();
        let run = if start.is_ascii() {
            text.bytes().take_while(|&b| b == start).count()
        } else {
            0
        };
        let tail = &text[run..];
        let indented = raw.len() - text.len() > 3 || start == b'\t';
        if let Some((marker, width)) = fence {
            if !indented && start == marker && run >= width && tail.trim().is_empty() {
                fence = None;
            }
            continue;
        }
        let mut heading = None;
        if !indented {
            match start {
                b'`' | b'~' if run >= 3 => {
                    fence = Some((start, run));
                    last_text = false;
                    continue;
                }
                b'#' if run <= 6 && (tail.is_empty() || tail.starts_with([' ', '\t'])) => {
                    heading = Some((line, run));
                }
                b'=' | b'-' if last_text && tail.trim().is_empty() => {
                    heading = Some((line - 1, if start == b'=' { 1 } else { 2 }));
                }
                _ => {}
            }
        }
        last_text = heading.is_none() && !indented && !raw.trim().is_empty();
        if let Some((first, level)) = heading {
            while stack.last().is_some_and(|&(_, parent)| parent >= level) {
                if let Some((parent, _)) = stack.pop() {
                    record(ends, parent, first);
                }
            }
            stack.push((first, level));
        }
    }
    let end = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(0, |n| n + 1);
    for (first, _) in stack {
        record(ends, first, end);
    }
}

fn brackets(lines: &[&str], ends: &mut [usize], rust: bool) {
    let mut stack = Vec::new();
    let (mut depth_overflow, mut comments) = (0usize, 0usize);
    let mut quote = None;
    let mut raw_hashes = None;
    for (line, text) in lines.iter().enumerate() {
        let bytes = text.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let tail = &bytes[at..];
            let b = tail[0];
            at += 1;
            if let Some(hashes) = raw_hashes {
                if b == b'"'
                    && tail
                        .get(1..=hashes)
                        .is_some_and(|tail| tail.iter().all(|&b| b == b'#'))
                {
                    at += hashes;
                    raw_hashes = None;
                }
                continue;
            }
            if comments != 0 {
                if tail.starts_with(b"*/") {
                    comments -= 1;
                    at += 1;
                } else if rust && tail.starts_with(b"/*") {
                    comments += 1;
                    at += 1;
                }
                continue;
            }
            if let Some(delimiter) = quote {
                if b == b'\\' {
                    at += 1;
                } else if b == delimiter {
                    quote = None;
                }
                continue;
            }
            match b {
                b'/' if tail.starts_with(b"//") => break,
                b'/' if tail.starts_with(b"/*") => {
                    comments = 1;
                    at += 1;
                }
                b'r' if rust => {
                    let hashes = tail.iter().skip(1).take_while(|&&b| b == b'#').count();
                    if tail.get(hashes + 1) == Some(&b'"') {
                        raw_hashes = Some(hashes);
                        at += hashes + 1;
                    }
                }
                b'\'' if rust => {
                    // A Rust lifetime has no closing apostrophe.
                    if let Some(ch) = text[at..].chars().next() {
                        if ch == '\\' {
                            quote = Some(b);
                        } else if bytes.get(at + ch.len_utf8()) == Some(&b'\'') {
                            at += ch.len_utf8() + 1;
                        }
                    }
                }
                b'"' | b'\'' | b'`' => quote = Some(b),
                b'{' | b'[' if stack.len() < MAX_DEPTH => stack.push((line, b)),
                b'{' | b'[' => depth_overflow += 1,
                b'}' | b']' if depth_overflow != 0 => depth_overflow -= 1,
                b'}' | b']' => {
                    let open = if b == b'}' { b'{' } else { b'[' };
                    if let Some(&(first, delimiter)) = stack.last()
                        && open == delimiter
                    {
                        stack.pop();
                        // Keep the closing line visible, including `} else {`.
                        record(ends, first, line);
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_source_blocks_indentation_and_markdown_headings() {
        for (path, text, expected) in [
            (
                "a.rs",
                "fn a<'a>() {\n  // }\n  let x = r#\"{\"#;\n}\na",
                vec![3, 0, 0, 0, 0],
            ),
            (
                "a.js",
                "const f = () => {\n  const a = `}`;\n  f();\n}\n",
                vec![3, 0, 0, 0, 0],
            ),
            (
                "a.ts",
                "const x: T = {\n  a: [\n    '{}',\n  ],\n};",
                vec![4, 3, 0, 0, 0],
            ),
            (
                "a.json",
                "{\n  \"x\": [\n    \"}\"\n  ]\n}",
                vec![4, 3, 0, 0, 0],
            ),
            (
                "a.py",
                "def f():\n    if max:\n        a()\n    b()\nf()",
                vec![4, 3, 0, 0, 0],
            ),
            (
                "a.yaml",
                "a:\n  b:\n    - x\n  c: y\nz: w",
                vec![4, 3, 0, 0, 0],
            ),
            (
                "a.md",
                "# A\n```rust\n# wrong\n```\n## B\nbody\n# C\nlast",
                vec![6, 0, 0, 0, 6, 0, 8, 0],
            ),
            (
                "A.RS",
                "fn a<'a>() {\n  let x = r#\"{\"#;\n}\na",
                vec![2, 0, 0, 0],
            ),
            ("A.MARKDOWN", "# A\nbody\n## B\nlast", vec![4, 0, 4, 0]),
            ("a.txt", "a {\n  b\n}", vec![]),
            ("a.verylongext", "a {\n  b\n}", vec![]),
        ] {
            assert_eq!(regions(path, text), expected, "{path}");
        }
    }

    #[test]
    fn nested_folding_is_a_projection_of_a_large_file() {
        let text = "{\n [\n  \"keep me\"\n ]\n}\n".repeat(4_000);
        let mut folds = Folding::default();
        folds.sync(1, "large.json", &text);
        folds.toggle(1, &text);
        let shown = folds.projected.as_ref().unwrap();
        assert_eq!(&shown.lines[..5], &[0, 1, 3, 4, 5]);
        folds.all(true, &text);
        assert_eq!(folds.projected.as_ref().unwrap().lines.len(), 8_001);
        folds.all(false, &text);
        assert!(folds.projected.is_none());
        assert!(text.contains("keep me"));
    }
}
