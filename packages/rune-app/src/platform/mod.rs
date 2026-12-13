//! Platform boundary for task execution, connection defaults and local file picking.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod automation;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod close_reason;
pub(crate) mod collation;
mod connection;
// Desktop profile-management UI is gated off Android; active()/linked()/presence remain used there.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(crate) mod data_profiles;
#[cfg(not(target_arch = "wasm32"))]
mod device_file;
pub(crate) mod device_picker;
pub(crate) mod diagnostics;
pub(crate) mod keyboard;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod launch;
pub(crate) mod notification_badge;
pub(crate) mod notification_permission;
#[cfg(any(
    target_os = "macos",
    all(unix, not(target_os = "macos"), not(mobile)),
    test
))]
pub(crate) mod notifications_desktop;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) mod window_restore;
#[cfg(target_os = "windows")]
pub(crate) use codenomad_windows_notifications as notifications;
#[cfg(target_arch = "wasm32")]
pub(crate) mod notifications_web;
#[cfg(target_arch = "wasm32")]
pub(crate) use notifications_web as notifications;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod paired_device;
#[cfg(target_arch = "wasm32")]
pub(crate) mod pairing;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod pairing_state;
pub(crate) mod reads;
pub(crate) mod speech;
pub(crate) mod storage;
pub(crate) mod titlebar;
pub(crate) mod wake_lock;
#[cfg(target_arch = "wasm32")]
mod web_attachment;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_attachment::download as download_file;
pub(crate) mod web_form_cap;
pub(crate) mod workspace_open;
pub(crate) use connection::configured_target;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod host;
#[cfg(mobile)]
mod mobile_install;
#[cfg(not(target_arch = "wasm32"))]
pub mod updater;
use std::{future::Future, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Desktop {
    Windows,
    Mac,
    Linux,
}

impl Desktop {
    pub(crate) const fn for_os(os: &str) -> Option<Self> {
        match os.as_bytes() {
            b"windows" => Some(Self::Windows),
            b"macos" => Some(Self::Mac),
            b"linux" => Some(Self::Linux),
            _ => None,
        }
    }

    pub(crate) const CURRENT: Option<Self> = Self::for_os(std::env::consts::OS);
}

#[cfg(not(target_arch = "wasm32"))]
mod boot;
#[cfg(not(target_arch = "wasm32"))]
pub use boot::LocalHost;
#[cfg(not(target_arch = "wasm32"))]
pub use host::ManagedRenewal;
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
#[derive(Debug)]
pub enum ManagedRenewal {
    Renewed(crate::backend::Backend),
    Denied,
    Transient,
}
#[cfg(target_arch = "wasm32")]
#[derive(Debug)]
pub struct LocalHost;
#[cfg(target_arch = "wasm32")]
impl LocalHost {
    pub fn renew_managed_session(&self) -> Option<codenomad_client::Receiver<ManagedRenewal>> {
        None
    }
}

#[cfg(any(target_arch = "wasm32", test))]
const PRODUCT_TITLE: &str = "CodeNomad";

#[cfg(any(target_arch = "wasm32", test))]
fn is_127_ipv4(host: &str) -> bool {
    let mut parts = host.split('.');
    let Some("127") = parts.next() else {
        return false;
    };
    let mut count = 0;
    for part in parts {
        if !(1..=3).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    count == 3
}

#[cfg(any(target_arch = "wasm32", test))]
fn is_loopback_hostname(hostname: &str) -> bool {
    // Brackets of IPv6 literals and the DNS root dot (`localhost.`) carry no meaning here.
    let lower = hostname.to_ascii_lowercase();
    let host = lower.strip_prefix('[').unwrap_or(&lower);
    let host = host.strip_suffix(']').unwrap_or(host);
    let host = host.strip_suffix('.').unwrap_or(host);
    if host == "localhost" || host.ends_with(".localhost") || host == "::1" || is_127_ipv4(host) {
        return true;
    }
    if let Some(mapped) = host.strip_prefix("::ffff:") {
        if is_127_ipv4(mapped) {
            return true;
        }
        // URL parsing serializes an IPv4-mapped loopback as ::ffff:7fxx:xxxx.
        if let Some(rest) = mapped.strip_prefix("7f")
            && let Some((hi, lo)) = rest.split_once(':')
            && hi.len() == 2
            && hi.bytes().all(|b| b.is_ascii_hexdigit())
            && (1..=4).contains(&lo.len())
            && lo.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return true;
        }
    }
    false
}

/// The browser tab title of the web client: the serving host (with its port only when it is not
/// the scheme's default) so tabs of several servers differ, or the product name on loopback.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn format_web_tab_title(host: &str, hostname: &str) -> String {
    if host.is_empty() || hostname.is_empty() || is_loopback_hostname(hostname) {
        PRODUCT_TITLE.to_owned()
    } else {
        format!("{host} — {PRODUCT_TITLE}")
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn web_tab_title() -> &'static str {
    static TITLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TITLE
        .get_or_init(|| {
            let Some(location) = web_sys::window().map(|w| w.location()) else {
                return PRODUCT_TITLE.to_owned();
            };
            let host = location.host().unwrap_or_default();
            let hostname = location.hostname().unwrap_or_default();
            format_web_tab_title(&host, &hostname)
        })
        .as_str()
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn apply_web_tab_title() {
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        document.set_title(web_tab_title());
    }
}

/// Distinct desktop window title while Tauri ("CodeNomad") and Rune coexist so Task Manager
/// and Alt+Tab clearly separate the two applications; web titles its browser tab with the host.
pub(crate) fn desktop_window_title() -> &'static str {
    #[cfg(not(target_arch = "wasm32"))]
    {
        "CodeNomad Rune"
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_tab_title()
    }
}

/// The note a phone shows where voice is unavailable.
pub(crate) const VOICE_UNAVAILABLE: &str = if cfg!(target_os = "android") {
    "settings.voice.android.unavailable"
} else {
    "settings.voice.unavailable"
};

pub fn attachment_export_available() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        true
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window().and_then(|w| w.document()).is_some()
    }
}

pub fn export_attachment(
    s: &mut crate::State,
    tx: &mut rune::Tx,
    token: u64,
    name: &str,
    bytes: std::sync::Arc<Vec<u8>>,
) {
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !matches!(*name, "" | "." | ".."))
        .unwrap_or_else(|| crate::strings::t("messageItem.attachment.defaultName"));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let scope = s.input_scope.clone();
        tx.pick_save_file(
            rune::file_dialog::FileDialogOptions {
                file_name: Some(name.into()),
                ..Default::default()
            },
            move |s: &mut crate::State, result, _| {
                if !s.current_scope(&scope) {
                    return;
                }
                match result {
                    Ok(Some(file)) => {
                        if !crate::chat::attachments::Reader::confirm_save_dialog(s, token) {
                            return;
                        }
                        let (out, input) = codenomad_client::bounded(1);
                        s.attachments.write = Some(input);
                        let wake = s.wake.clone();
                        spawn(async move {
                            let ok = tokio::task::spawn_blocking(move || {
                                file.write_bytes(bytes.as_slice())
                            })
                            .await
                            .is_ok_and(|result| result.is_ok());
                            if out.send(ok).await.is_ok() {
                                wake();
                            }
                        });
                    }
                    Ok(None) => {
                        crate::chat::attachments::Reader::dismiss_save_dialog(s, token, false);
                    }
                    Err(_) => {
                        crate::chat::attachments::Reader::dismiss_save_dialog(s, token, true);
                    }
                }
            },
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (tx, token);
        s.attachments
            .finish_immediate_save(web_attachment::download(name, bytes.as_slice()).is_err());
    }
}
/// Called after Rune releases the event loop; process waits remain outside active UI work.
pub fn finish() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        speech::shutdown();
        boot::finish();
    }
}
pub fn release_records_on_exit(
    records: Vec<(crate::backend::Backend, String)>,
    openings: crate::workspace::opening::Openings,
) {
    #[cfg(not(target_arch = "wasm32"))]
    block_on(async move {
        openings.allow_cleanup();
        let mut jobs = tokio::task::JoinSet::new();
        for (backend, id) in records {
            jobs.spawn(async move {
                let _ = backend.release_project(&id).await;
            });
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            while jobs.join_next().await.is_some() {}
            while !openings.settled() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
    });
    #[cfg(target_arch = "wasm32")]
    let _ = (records, openings);
}
pub fn start_local(
    wake: rune::Waker,
) -> Option<codenomad_client::Receiver<crate::history::Result<(crate::backend::Backend, LocalHost)>>>
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        boot::start(wake)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = wake;
        None
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub trait TaskBound: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> TaskBound for T {}
#[cfg(target_arch = "wasm32")]
pub trait TaskBound {}
#[cfg(target_arch = "wasm32")]
impl<T> TaskBound for T {}

#[cfg(not(target_arch = "wasm32"))]
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("application executor")
    })
}
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn(task: impl Future<Output = ()> + Send + 'static) {
    runtime().spawn(task);
}
#[cfg(target_arch = "wasm32")]
pub fn spawn(task: impl Future<Output = ()> + 'static) {
    wasm_bindgen_futures::spawn_local(task);
}
#[cfg(not(target_arch = "wasm32"))]
pub fn block_on<T>(task: impl Future<Output = T>) -> T {
    runtime().block_on(task)
}
pub async fn sleep(duration: Duration) {
    codenomad_client::runtime::sleep(duration).await;
}

#[cfg(not(target_arch = "wasm32"))]
pub fn setting(key: &str) -> Option<String> {
    std::env::var(key).ok()
}
#[cfg(target_arch = "wasm32")]
pub fn setting(_: &str) -> Option<String> {
    None
}
pub fn locale() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        setting("RUNE_LOCALE")
            .or_else(sys_locale::get_locale)
            .unwrap_or_else(|| "en".into())
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.location().search().ok())
            .and_then(|query| web_sys::UrlSearchParams::new_with_str(&query).ok())
            .and_then(|query| query.get("locale"))
            .unwrap_or_else(|| "fr".into())
    }
}
pub fn web_origin() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window().and_then(|window| web_sys::Location::origin(&window.location()).ok())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}
pub fn default_backend() -> String {
    if let Some(base) = setting("RUNE_BACKEND") {
        return base;
    }
    #[cfg(any(mobile, target_os = "ios"))]
    {
        String::new()
    }
    #[cfg(not(any(target_arch = "wasm32", mobile, target_os = "ios")))]
    {
        "http://127.0.0.1:3000/".into()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_origin()
            .map(|origin| format!("{origin}/"))
            .unwrap_or_default()
    }
}
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub fn has_flag(flag: &str) -> bool {
    std::env::args().any(|arg| arg == flag)
}
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub fn preferences_window<S: 'static>(
    owner: &crate::State,
    spec: rune::AppSpec<S>,
    state: S,
    close: fn(&mut S, &mut rune::Tx),
    focus: fn(&mut S, bool, &mut rune::Tx),
) -> rune::WindowHandle {
    let spec = automation::secondary(automation::SETTINGS_WINDOW_ID, spec)
        .state(state)
        .on_close_request(|_, _| {
            automation::close_secondary(automation::SETTINGS_WINDOW_ID);
            rune_theme_codenomad::shell::CloseResponse::Close
        })
        .on_close(close)
        .on_focus(focus);
    #[cfg(target_os = "windows")]
    let spec = spec
        .titlebar(rune_theme_codenomad::settings::caption::spec())
        .on_window_event(|_, event, tx| {
            crate::settings::shortcuts::dead_key_shortcut(None, event, tx)
        });
    preferences_placement::open(spec, owner)
}

#[cfg(not(target_arch = "wasm32"))]
mod frame_file;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) mod preferences_placement;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod window_placement;

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub fn preferences_save_warning(
    locale: &'static str,
    view: fn(&&'static str, &mut rune::Cx<&'static str>) -> rune::El,
) {
    use crate::strings::{locale as current_locale, t, with_locale};
    let spec = rune_theme_codenomad::settings::save_warning_spec(
        with_locale(locale, || t("settings.title")),
        current_locale,
        view,
    );
    // A normal close can open an acknowledgement after Rune hides the originating window.
    rune::open_window(
        rune_theme_codenomad::shell::window(rune::WindowSpec::new("settings-save-warning", spec))
            .state(locale),
    );
}
#[cfg(feature = "test-support")]
pub fn synthetic_scene() -> bool {
    scene_is("synthetic") || scene_is("synthetic-paste")
}
#[cfg(feature = "test-support")]
pub fn scene_is(name: &str) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::args()
            .skip_while(|arg| arg != "--scene")
            .nth(1)
            .as_deref()
            == Some(name)
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.location().search().ok())
            .and_then(|query| web_sys::UrlSearchParams::new_with_str(&query).ok())
            .and_then(|query| query.get("scene"))
            .as_deref()
            == Some(name)
    }
}
/// Whether this machine's folder picker can name a folder of the server. A browser has none,
/// and a phone's folders aren't the server's: there the launcher opens `shell/directory_browser`.
pub fn folder_picker_available() -> bool {
    cfg!(not(any(target_arch = "wasm32", mobile)))
}
pub fn browse(s: &mut crate::State, tx: &mut rune::Tx) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let scope = s.input_scope.clone();
        tx.open_folder(
            rune::file_dialog::FileDialogOptions {
                title: crate::strings::t("instanceInfo.labels.folder").into(),
                ..Default::default()
            },
            move |s: &mut crate::State, result, tx| {
                if !s.current_scope(&scope) {
                    return;
                }
                let Some(l) = s.screen.launcher_mut() else {
                    return;
                };
                match result {
                    Ok(Some(path)) => {
                        l.folder = rune::edit::TextEdit::new(path.to_string_lossy());
                        crate::launcher::open(s, tx);
                    }
                    Ok(None) => {}
                    Err(_) => l.error = Some("rune.open_error"),
                }
            },
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx;
        if let Some(launcher) = s.screen.launcher_mut() {
            launcher.error = Some("rune.open_error");
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
}

#[cfg(test)]
mod tests {
    use super::format_web_tab_title;

    #[test]
    fn web_tab_title_names_non_loopback_hosts_with_non_default_ports() {
        assert_eq!(
            format_web_tab_title("node-a.example", "node-a.example"),
            "node-a.example — CodeNomad"
        );
        assert_eq!(
            format_web_tab_title("192.168.1.20:9898", "192.168.1.20"),
            "192.168.1.20:9898 — CodeNomad"
        );
        assert_eq!(
            format_web_tab_title("[fd00::2]:8443", "[fd00::2]"),
            "[fd00::2]:8443 — CodeNomad"
        );
        assert_eq!(
            format_web_tab_title("localhost.example.test:9898", "localhost.example.test"),
            "localhost.example.test:9898 — CodeNomad"
        );
        assert_eq!(
            format_web_tab_title("128.0.0.1:9898", "128.0.0.1"),
            "128.0.0.1:9898 — CodeNomad"
        );
        assert_eq!(
            format_web_tab_title("[::2]:9898", "[::2]"),
            "[::2]:9898 — CodeNomad"
        );
    }

    #[test]
    fn web_tab_title_keeps_product_name_on_loopback_and_empty_hosts() {
        for (host, hostname) in [
            ("localhost:9898", "localhost"),
            ("app.localhost", "app.localhost"),
            ("localhost.:9898", "localhost."),
            ("app.localhost.", "app.localhost."),
            ("LOCALHOST", "LOCALHOST"),
            ("127.0.0.1:9898", "127.0.0.1"),
            ("127.1.2.3", "127.1.2.3"),
            ("[::1]:9898", "[::1]"),
            ("[::1]:9898", "::1"),
            ("[::ffff:127.0.0.1]", "[::ffff:127.0.0.1]"),
            ("[::ffff:7f00:1]", "[::ffff:7f00:1]"),
            ("[::ffff:7f01:0203]:9898", "[::ffff:7f01:0203]"),
            ("", ""),
            ("node-a.example", ""),
            ("", "node-a.example"),
        ] {
            assert_eq!(
                format_web_tab_title(host, hostname),
                "CodeNomad",
                "{host} / {hostname}"
            );
        }
    }
}
