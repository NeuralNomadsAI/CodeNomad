mod cache;
mod caret;
mod layout;
mod parse;
mod preferences;
#[cfg(test)]
mod tests;
mod view;

pub(super) use cache::Cache;
pub(super) use parse::is_hunk;
pub(crate) use preferences::{ComposerCaretPins, Preferences};
pub(super) use view::{body, candidate, patch_file_body, structured_candidate};
