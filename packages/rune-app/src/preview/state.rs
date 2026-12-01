//! State structs and hardened path normalization for Web Preview and SideCar views.
use crate::backend::Backend;
use codenomad_client::{
    previews::BrowserHistory,
    sidecars::{PrefixMode, SideCar},
};
use rune::edit::TextEdit;

#[derive(Clone)]
pub(crate) struct SessionPreview {
    pub(crate) target_url: String,
    pub(crate) resolved_url: String,
    pub(crate) proxy_token: Option<String>,
    pub(crate) proxy_backend: Option<Backend>,
    pub(crate) proxy_request_id: u64,
    pub(crate) address: TextEdit,
    pub(crate) history: BrowserHistory,
    pub(crate) native_can_back: bool,
    pub(crate) native_can_forward: bool,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
    pub(crate) restricted: bool,
    #[cfg(target_arch = "wasm32")]
    pub(super) viewport: super::viewport_picker::Preset,
}

impl SessionPreview {
    pub(crate) fn new(url: String, restricted: bool) -> Self {
        Self {
            address: TextEdit::new(&url),
            history: BrowserHistory::new(url.clone()),
            resolved_url: if restricted {
                String::new()
            } else {
                url.clone()
            },
            target_url: url,
            proxy_token: None,
            proxy_backend: None,
            proxy_request_id: 0,
            native_can_back: false,
            native_can_forward: false,
            error: None,
            loading: false,
            restricted,
            #[cfg(target_arch = "wasm32")]
            viewport: Default::default(),
        }
    }

    pub(crate) fn can_navigate_resolved(&self) -> bool {
        if self.restricted {
            self.proxy_token.is_some() && !self.resolved_url.is_empty()
        } else {
            !self.resolved_url.is_empty()
        }
    }

    pub(crate) fn can_back(&self, native_active: bool) -> bool {
        if native_active {
            self.native_can_back || self.history.can_back()
        } else {
            self.history.can_back()
        }
    }

    pub(crate) fn can_forward(&self, native_active: bool) -> bool {
        if native_active {
            self.native_can_forward || self.history.can_forward()
        } else {
            self.history.can_forward()
        }
    }
}

#[derive(Clone)]
pub(crate) struct SideCarPreview {
    pub(crate) sidecar: SideCar,
    pub(crate) backend: Backend,
    pub(crate) current_url: String,
    pub(crate) path_edit: TextEdit,
    pub(crate) history: BrowserHistory,
    pub(crate) native_can_back: bool,
    pub(crate) native_can_forward: bool,
    pub(crate) error: Option<String>,
}

impl SideCarPreview {
    pub(crate) fn new(sidecar: SideCar, backend: Backend) -> Self {
        let current_url = sidecar.shell_url(&backend.base);
        Self {
            sidecar,
            backend,
            path_edit: TextEdit::new("/"),
            history: BrowserHistory::new(current_url.clone()),
            current_url,
            native_can_back: false,
            native_can_forward: false,
            error: None,
        }
    }

    pub(crate) fn locked_base_label(&self) -> String {
        let host = format!("{}:{}", self.sidecar.name, self.sidecar.port);
        if self.sidecar.prefix_mode == PrefixMode::Preserve {
            format!("{host}{}", self.sidecar.proxy_base_path())
        } else {
            host
        }
    }

    pub(crate) fn platform_key(&self) -> String {
        format!("{}::{}", self.backend.base, self.sidecar.id)
    }

    pub(crate) fn base_url_prefix(&self) -> String {
        format!(
            "{}{}",
            self.backend.base.trim_end_matches('/'),
            self.sidecar.proxy_base_path()
        )
    }

    /// Normalize a user-entered SideCar relative path so it can never escape `/sidecars/<id>/`.
    ///
    /// Backslashes are treated as `/`, `.` and `..` (including percent-encoded variants) are
    /// resolved segment-by-segment clamped at the SideCar root, and query/fragment are preserved.
    pub(crate) fn resolve_relative_path(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        let (path_and_query, fragment) = match trimmed.split_once('#') {
            Some((before, frag)) => (before, Some(frag)),
            None => (trimmed, None),
        };
        let (raw_path, query) = match path_and_query.split_once('?') {
            Some((before, q)) => (before, Some(q)),
            None => (path_and_query, None),
        };
        let normalized_slashes = raw_path.replace('\\', "/");
        let mut segments: Vec<&str> = Vec::new();
        for segment in normalized_slashes.split('/') {
            if segment.is_empty() {
                continue;
            }
            let lower = segment.to_ascii_lowercase();
            if segment == "." || lower == "%2e" {
                continue;
            }
            if segment == ".." || lower == "%2e%2e" || lower == ".%2e" || lower == "%2e." {
                segments.pop();
                continue;
            }
            segments.push(segment);
        }
        let trailing_slash = normalized_slashes.ends_with('/') && !segments.is_empty();
        let mut out = self.base_url_prefix();
        out.push('/');
        out.push_str(&segments.join("/"));
        if trailing_slash {
            out.push('/');
        }
        if let Some(q) = query {
            out.push('?');
            out.push_str(q);
        }
        if let Some(f) = fragment {
            out.push('#');
            out.push_str(f);
        }
        out
    }

    pub(crate) fn display_path_from_url(&self, url: &str) -> String {
        let prefix = self.base_url_prefix();
        let Some(tail) = url.strip_prefix(&prefix) else {
            return "/".to_owned();
        };
        if tail.is_empty() {
            "/".to_owned()
        } else if tail.starts_with('/') {
            tail.to_owned()
        } else if tail.starts_with('?') || tail.starts_with('#') {
            format!("/{tail}")
        } else {
            // Do not match a sibling SideCar whose ID shares the same prefix (e.g. `docs` vs `docs2`).
            "/".to_owned()
        }
    }
}
