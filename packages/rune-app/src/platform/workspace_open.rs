//! Host-only actions. The backend supplies checkout ownership, not a launch command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Default,
    Reveal,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editor {
    VsCode,
    Cursor,
    Zed,
    VsCodium,
}

impl Editor {
    pub const ALL: [Self; 4] = [Self::VsCode, Self::Cursor, Self::Zed, Self::VsCodium];

    pub const fn command_id(self) -> &'static str {
        match self {
            Self::VsCode => "open-workspace-editor-vscode",
            Self::Cursor => "open-workspace-editor-cursor",
            Self::Zed => "open-workspace-editor-zed",
            Self::VsCodium => "open-workspace-editor-vscodium",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::VsCode => "VS Code",
            Self::Cursor => "Cursor",
            Self::Zed => "Zed",
            Self::VsCodium => "VSCodium",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceTarget {
    Folder,
    Terminal,
    Editor(Editor),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultMode {
    Open,
    Edit,
    Choose,
}

/// What the host leaves to the caller instead of opening with the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPathKeep {
    None,
    Text,
    Files,
}

/// Outcome of a local-path open attempt.
// Variants constructed on desktop and matched cross-platform.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPathResult {
    Opened,
    Kept,
    Missing,
}

pub const AVAILABLE: bool = super::Desktop::CURRENT.is_some();

/// True on desktop when the app owns the local server or connects to a local loopback server.
/// Remote URLs and web/mobile builds always return `false`.
pub fn is_local_desktop(owned_local: bool, base: &str) -> bool {
    #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
    {
        let _ = (owned_local, base);
        false
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    {
        owned_local || is_loopback_url(base)
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
fn is_loopback_url(base: &str) -> bool {
    // Reuse codenomad_client's credential-free loopback check while excluding 0.0.0.0.
    // Loopback-forwarded remote servers (e.g. SSH/WSL2) remain gated by `/api/workspaces/owned`
    // and local canonical path verification.
    codenomad_client::http::is_loopback_http_url(base)
        && reqwest::Url::parse(base)
            .ok()
            .and_then(|url| url.host_str().map(|host| host != "0.0.0.0"))
            .unwrap_or(false)
}

pub fn copy_path(
    path: &str,
    out: codenomad_client::Sender<(crate::shell::notifications::Category, bool, String)>,
    wake: codenomad_client::Wake,
    tx: &mut rune::Tx,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::chat::tools::children::note_clipboard_write();
        tx.copy(path);
        let path = path.to_owned();
        let locale = crate::strings::locale();
        tx.read_clipboard(move |_: &mut crate::State, content, _| {
            let copied = content.text() == path;
            let _ = out.try_send(copy_feedback(locale, copied));
            wake();
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx;
        crate::chat::tools::children::note_clipboard_write();
        web::copy_path(path, out, wake);
    }
}

fn copy_feedback(
    locale: &str,
    copied: bool,
) -> (crate::shell::notifications::Category, bool, String) {
    let key = if copied {
        "instanceShell.filesShell.toast.copyPathSuccess"
    } else {
        "instanceShell.filesShell.toast.copyPathError"
    };
    (
        crate::shell::notifications::Category::Copy,
        copied,
        rune_theme_codenomad::catalogue::format(locale, key, &[]),
    )
}

#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
pub(crate) fn copy_fallback(window: &web_sys::Window, text: &str) -> bool {
    web::fallback(window, text)
}

pub fn windows_default_mode(path: &str) -> DefaultMode {
    let extension = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .rsplit_once('.')
        .filter(|(name, _)| !name.is_empty())
        .map_or(String::new(), |(_, ext)| ext.to_ascii_lowercase());
    match extension.as_str() {
        "7z" | "avi" | "bmp" | "c" | "cc" | "cfg" | "conf" | "cpp" | "cs" | "css" | "csv"
        | "dart" | "diff" | "docx" | "env" | "flac" | "fs" | "fsx" | "gif" | "go" | "gz" | "h"
        | "hpp" | "htm" | "html" | "ini" | "java" | "jpeg" | "jpg" | "json" | "jsonc" | "jsx"
        | "kt" | "kts" | "less" | "lock" | "log" | "lua" | "md" | "markdown" | "mkv" | "mov"
        | "mp3" | "mp4" | "ogg" | "patch" | "pdf" | "png" | "pptx" | "r" | "rar" | "rmd" | "rs"
        | "scss" | "sql" | "svg" | "svelte" | "swift" | "tar" | "toml" | "ts" | "tsx" | "txt"
        | "vue" | "wav" | "webm" | "webp" | "xlsx" | "xml" | "yaml" | "yml" | "zip" => {
            DefaultMode::Open
        }
        "bat" | "cmd" | "js" | "jse" | "pl" | "ps1" | "psd1" | "psm1" | "py" | "pyw" | "rb"
        | "reg" | "vbe" | "vbs" | "wsf" | "wsh" => DefaultMode::Edit,
        _ => DefaultMode::Choose,
    }
}

pub fn default_mode(path: &str) -> DefaultMode {
    if cfg!(windows) {
        windows_default_mode(path)
    } else {
        DefaultMode::Open
    }
}

pub fn reveal_folder_instead(path: &str) -> bool {
    super::Desktop::CURRENT == Some(super::Desktop::Mac)
        && is_application_bundle(std::path::Path::new(path))
}

fn is_application_bundle(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app") || ext.eq_ignore_ascii_case("workflow"))
}

// Variants constructed per platform and matched cross-platform.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    Unavailable,
    CheckoutUnavailable,
    WorktreeChanged,
    ConnectionFailed,
    Failed,
}

impl OpenError {
    pub fn localized(&self, language: &str) -> String {
        match self {
            Self::Unavailable => rune_theme_codenomad::catalogue::format(
                language,
                "gitPanel.error.nativeActionsUnavailable",
                &[],
            ),
            Self::CheckoutUnavailable => rune_theme_codenomad::catalogue::format(
                language,
                "gitPanel.error.checkoutUnavailable",
                &[],
            ),
            Self::WorktreeChanged => rune_theme_codenomad::catalogue::format(
                language,
                "gitPanel.error.worktreeChanged",
                &[],
            ),
            Self::ConnectionFailed => {
                rune_theme_codenomad::catalogue::format(language, "rune.failed", &[])
            }
            Self::Failed => rune_theme_codenomad::catalogue::format(
                language,
                "settings.info.actions.failed",
                &[],
            ),
        }
    }
}

#[cfg(windows)]
mod windows;

#[cfg(any(test, target_os = "macos", target_os = "linux"))]
mod unix;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod desktop;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub use desktop::{open, open_local_path, open_workspace};

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub async fn open(
    _: crate::backend::Backend,
    _: String,
    _: String,
    _: String,
    _: Target,
    _: std::sync::Weak<()>,
) -> Result<(), OpenError> {
    Err(OpenError::Unavailable)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub async fn open_workspace(
    _: crate::backend::Backend,
    _: String,
    _: Option<String>,
    _: WorkspaceTarget,
    _: std::sync::Weak<()>,
) -> Result<(), OpenError> {
    Err(OpenError::Unavailable)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub async fn open_local_path(
    _: String,
    _: LocalPathKeep,
    _: std::sync::Weak<()>,
) -> Result<LocalPathResult, String> {
    Err("Native workspace actions are unavailable".into())
}

#[cfg(all(
    test,
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
))]
mod tests {
    use super::is_local_desktop;

    #[test]
    fn desktop_local_detection_admits_owned_and_loopback_only() {
        assert!(is_local_desktop(true, "https://remote.example/"));
        assert!(is_local_desktop(false, "http://127.0.0.1:9898/"));
        assert!(is_local_desktop(false, "https://127.0.0.2:8443/api"));
        assert!(is_local_desktop(false, "http://localhost:9898/"));
        assert!(is_local_desktop(false, "http://LOCALHOST:9898/"));
        assert!(is_local_desktop(false, "http://[::1]:9898/"));

        assert!(!is_local_desktop(false, "https://remote.example/"));
        assert!(!is_local_desktop(false, "http://192.168.1.10:9898/"));
        assert!(!is_local_desktop(false, "http://localhost.evil.test/"));
        assert!(!is_local_desktop(false, "http://0.0.0.0:9898/"));
        assert!(!is_local_desktop(
            false,
            "http://alice:secret@localhost:9898/"
        ));
        assert!(!is_local_desktop(false, "file:///D:/CodeNomad"));
        assert!(!is_local_desktop(false, "not-a-url"));
    }
}
