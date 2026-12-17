//! Lexical extraction and Markdown rewriting of bare file paths in prose and inline code.
//!
//! Pure helpers only: workspace existence verification and caching live in `rune-app`.

mod anchor;
mod lexical;
mod rewrite;
mod scan;
#[cfg(test)]
mod tests;

pub use anchor::split_line_anchor;
pub use rewrite::{collect_markdown_candidates, rewrite_markdown};
pub use scan::{bare_path_candidates, inline_code_candidate};

pub const BARE_PATH_MAX_CANDIDATES: usize = 64;

/// A 1-based line (and optional column or end line) extracted from `#L123`, `#L10-L20`,
/// `:123`, or `:10:5`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileLineTarget {
    pub start_line: usize,
    pub start_col: Option<usize>,
    pub end_line: Option<usize>,
}

/// One wrap range inside an inspected text slice: the literal href, its stripped file path,
/// and any parsed line/column anchor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarePathPiece {
    pub start: usize,
    pub end: usize,
    pub href: String,
    pub path: String,
    pub anchor: Option<FileLineTarget>,
}

/// A bare-path prose token with an optional whole-token (`integral`) reading and its
/// ASCII-boundary fallback `pieces`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarePathCandidate {
    pub start: usize,
    pub end: usize,
    /// End byte of the untrimmed raw token in the inspected slice (used to skip
    /// incomplete tokens touching the trailing edge while streaming).
    pub raw_end: usize,
    pub integral: Option<BarePathPiece>,
    pub pieces: Vec<BarePathPiece>,
}

/// A candidate reading discovered during a Markdown walk, ready for workspace lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectedBarePath {
    pub href: String,
    pub path: String,
    pub anchor: Option<FileLineTarget>,
    pub inline: bool,
}
