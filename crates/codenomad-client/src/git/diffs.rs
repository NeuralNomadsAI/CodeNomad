use super::{
    Diff, GitError, Section, Worktree,
    wire::{DIFF_BYTES, exact_path, field, flag, optional, read, sha},
};
use crate::{
    backend::Backend,
    files::{MAX_FILE_BYTES, git_relative},
    history::Result,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

impl Backend {
    pub async fn git_local_diff(
        &self,
        tree: &Worktree,
        section: Section,
        path: &str,
        original: Option<&str>,
    ) -> Result<Diff> {
        exact_path(path, &tree.directory)?;
        let mut request = self
            .client
            .get(self.git_tree_route(&tree.slug, &["git-diff"])?)
            .query(&[("path", path), ("scope", section.key())]);
        if let Some(original) = original {
            exact_path(original, &tree.directory)?;
            request = request.query(&[("originalPath", original)]);
        }
        let data = read(request, DIFF_BYTES).await?;
        if data["scope"].as_str() != Some(section.key())
            || optional(&data, "originalPath")?.as_deref() != original
        {
            return Err(GitError::UnexpectedResponse.into());
        }
        diff(data, path)
    }

    pub async fn git_commit_diff(&self, tree: &Worktree, commit: &str, path: &str) -> Result<Diff> {
        sha(commit, GitError::InvalidRequest)?;
        git_relative(path, &tree.directory).map_err(|_| GitError::InvalidRequest)?;
        diff(
            read(
                self.client
                    .get(self.git_tree_route(&tree.slug, &["git-history", commit])?)
                    .query(&[("path", path)]),
                DIFF_BYTES,
            )
            .await?,
            path,
        )
    }
}

pub(super) fn diff(data: Value, path: &str) -> Result<Diff> {
    if data["path"].as_str() != Some(path) {
        return Err(GitError::UnexpectedResponse.into());
    }
    let image = &data["image"];
    if !image.is_null() {
        let mime = field(image, "mime")?;
        if !matches!(
            mime.as_str(),
            "image/png"
                | "image/jpeg"
                | "image/gif"
                | "image/webp"
                | "image/avif"
                | "image/bmp"
                | "image/x-icon"
                | "image/svg+xml"
        ) {
            return Err(GitError::UnsupportedImageType.into());
        }
        let decode = |side| -> Result<Option<Vec<u8>>> {
            let Some(encoded) = optional(image, side)? else {
                return Ok(None);
            };
            if encoded.len() > MAX_FILE_BYTES.div_ceil(3) * 4 {
                return Err(GitError::OversizedContent.into());
            }
            let bytes = STANDARD
                .decode(encoded)
                .map_err(|_| GitError::UnexpectedResponse)?;
            if bytes.len() > MAX_FILE_BYTES {
                return Err(GitError::OversizedContent.into());
            }
            Ok(Some(bytes))
        };
        Ok(Diff::Image {
            mime,
            before: decode("before")?,
            after: decode("after")?,
        })
    } else if flag(&data, "isBinary")? {
        Ok(Diff::Binary)
    } else {
        let before = field(&data, "before")?;
        let after = field(&data, "after")?;
        // Lossy UTF-8 can expand each source byte to the replacement character.
        if before.len().max(after.len()) > 6 * 1024 * 1024 {
            return Err(GitError::OversizedContent.into());
        }
        Ok(Diff::Text { before, after })
    }
}
