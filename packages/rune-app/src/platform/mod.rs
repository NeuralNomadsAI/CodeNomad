//! Platform boundary for task execution, connection defaults and local file picking.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod automation;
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
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod launch;
pub(crate) mod notification_badge;
pub(crate) mod notification_permission;
#[cfg(any(
    target_os = "macos",
    all(unix, not(target_os = "macos"), not(target_os = "android")),
    test
))]
pub(crate) mod notifications_desktop;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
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

/// Distinct desktop window title while Tauri ("CodeNomad") and Rune coexist so Task Manager
/// and Alt+Tab clearly separate the two applications; web keeps the localized app title.
pub(crate) fn desktop_window_title() -> &'static str {
    #[cfg(not(target_arch = "wasm32"))]
    {
        "CodeNomad Rune"
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::strings::t("window.title.main")
    }
}
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn resolve_reference_viewport_height(
    visible_height: Option<f32>,
    editing: bool,
    coarse_pointer: bool,
    inner_height: Option<f64>,
    visual_height: Option<f64>,
    scale: f64,
) -> Option<f32> {
    if !editing || !coarse_pointer {
        return visible_height;
    }
    let (Some(inner_h), Some(visual_h)) = (
        inner_height.filter(|value| value.is_finite() && *value > 0.0),
        visual_height.filter(|value| value.is_finite() && *value > 0.0),
    ) else {
        return visible_height;
    };
    if scale == 1.0 && inner_h - visual_h >= 100.0 {
        let delta = (inner_h - visual_h) as f32;
        Some(visible_height.map_or(inner_h as f32, |visible| visible + delta))
    } else {
        visible_height
    }
}

pub(crate) fn resolve_layout_viewport_height(
    shell_height: Option<f32>,
    inner_height: Option<f64>,
) -> Option<f32> {
    let shell = shell_height.filter(|value| value.is_finite() && *value > 0.0);
    let inner = inner_height
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| value as f32);
    match (shell, inner) {
        (Some(s), Some(i)) => Some(s.max(i)),
        (None, Some(i)) => Some(i),
        (Some(s), None) => Some(s),
        (None, None) => None,
    }
}

pub(crate) fn layout_viewport_height(shell_height: Option<f32>) -> Option<f32> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        resolve_layout_viewport_height(shell_height, None)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let inner_h = web_sys::window()
            .and_then(|window| window.inner_height().ok())
            .and_then(|value| value.as_f64());
        resolve_layout_viewport_height(shell_height, inner_h)
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn resolve_keyboard_inset(
    editing: bool,
    coarse_pointer: bool,
    inner_height: Option<f64>,
    visual_height: Option<f64>,
    visual_offset_top: f64,
    scale: f64,
) -> f32 {
    if !editing || !coarse_pointer || scale != 1.0 {
        return 0.0;
    }
    let (Some(inner_h), Some(visual_h)) = (
        inner_height.filter(|value| value.is_finite() && *value > 0.0),
        visual_height.filter(|value| value.is_finite() && *value > 0.0),
    ) else {
        return 0.0;
    };
    if inner_h - visual_h < 100.0 {
        return 0.0;
    }
    let offset_top = if visual_offset_top.is_finite() {
        visual_offset_top.max(0.0)
    } else {
        0.0
    };
    ((inner_h - visual_h - offset_top).max(0.0)).floor() as f32
}

#[cfg(target_arch = "wasm32")]
struct WebVisualViewport {
    coarse: bool,
    inner_height: Option<f64>,
    visual_height: Option<f64>,
    offset_top: f64,
    scale: f64,
}

#[cfg(target_arch = "wasm32")]
fn read_visual_viewport() -> Option<WebVisualViewport> {
    let window = web_sys::window()?;
    let coarse = window
        .match_media("(pointer: coarse)")
        .ok()
        .flatten()
        .is_some_and(|list| list.matches());
    let inner_height = window.inner_height().ok().and_then(|value| value.as_f64());
    let vv = js_sys::Reflect::get(&window, &wasm_bindgen::JsValue::from_str("visualViewport"))
        .ok()
        .filter(|value| !value.is_undefined() && !value.is_null());
    let prop = |name: &str| {
        vv.as_ref()
            .and_then(|vv| js_sys::Reflect::get(vv, &wasm_bindgen::JsValue::from_str(name)).ok())
            .and_then(|value| value.as_f64())
    };
    Some(WebVisualViewport {
        coarse,
        inner_height,
        visual_height: prop("height"),
        offset_top: prop("offsetTop").unwrap_or(0.0),
        scale: prop("scale").unwrap_or(1.0),
    })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn keyboard_inset(editing: bool) -> f32 {
    if !editing {
        return 0.0;
    }
    let Some(vp) = read_visual_viewport() else {
        return 0.0;
    };
    resolve_keyboard_inset(
        editing,
        vp.coarse,
        vp.inner_height,
        vp.visual_height,
        vp.offset_top,
        vp.scale,
    )
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn is_text_entry_element(tag: &str, input_type: Option<&str>) -> bool {
    if tag.eq_ignore_ascii_case("TEXTAREA") {
        return true;
    }
    if !tag.eq_ignore_ascii_case("INPUT") {
        return false;
    }
    !matches!(
        input_type
            .unwrap_or("text")
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "button"
            | "checkbox"
            | "color"
            | "file"
            | "hidden"
            | "image"
            | "radio"
            | "range"
            | "reset"
            | "submit"
    )
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn web_text_input_focused() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .and_then(|doc| doc.active_element())
        .is_some_and(|el| {
            let tag = el.tag_name();
            let input_type = el.get_attribute("type");
            is_text_entry_element(&tag, input_type.as_deref())
        })
}

pub(crate) fn reference_viewport_height(visible_height: Option<f32>, editing: bool) -> Option<f32> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = editing;
        visible_height
    }
    #[cfg(target_arch = "wasm32")]
    {
        if !editing {
            return visible_height;
        }
        let Some(vp) = read_visual_viewport() else {
            return visible_height;
        };
        resolve_reference_viewport_height(
            visible_height,
            editing,
            vp.coarse,
            vp.inner_height,
            vp.visual_height,
            vp.scale,
        )
    }
}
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
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        String::new()
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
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
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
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
    let spec = spec.titlebar(rune_theme_codenomad::settings::caption::spec());
    preferences_placement::open(spec, owner)
}

#[cfg(not(target_arch = "wasm32"))]
mod frame_file;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) mod preferences_placement;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod window_placement;

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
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
    rune::open_window(rune::WindowSpec::new("settings-save-warning", spec).state(locale));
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
/// and a phone's folders aren't the server's: there the launcher lists the server's own
/// (`launcher/folders.rs`).
pub fn folder_picker_available() -> bool {
    cfg!(not(any(target_arch = "wasm32", target_os = "android")))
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
    use super::{
        is_text_entry_element, resolve_keyboard_inset, resolve_layout_viewport_height,
        resolve_reference_viewport_height,
    };

    #[test]
    fn layout_viewport_height_keeps_unshrunk_layout_height_for_dock_vh() {
        assert_eq!(
            resolve_layout_viewport_height(Some(514.0), Some(844.0)),
            Some(844.0)
        );
        assert_eq!(
            resolve_layout_viewport_height(Some(514.0), Some(514.0)),
            Some(514.0)
        );
        assert_eq!(
            resolve_layout_viewport_height(Some(514.0), Some(f64::NAN)),
            Some(514.0)
        );
        assert_eq!(
            resolve_layout_viewport_height(None, Some(844.0)),
            Some(844.0)
        );
    }

    #[test]
    fn reference_viewport_height_recovers_unoccluded_height_only_for_coarse_editing() {
        // Soft keyboard occludes 320 px on a coarse-pointer mobile viewport while editing.
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                true,
                true,
                Some(800.0),
                Some(480.0),
                1.0
            ),
            Some(740.0)
        );
        assert_eq!(
            resolve_reference_viewport_height(None, true, true, Some(800.0), Some(480.0), 1.0),
            Some(800.0)
        );
        // Not editing, fine pointer, pinched zoom, small delta (< 100 px), or non-finite inputs keep visible height.
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                false,
                true,
                Some(800.0),
                Some(480.0),
                1.0
            ),
            Some(420.0)
        );
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                true,
                false,
                Some(800.0),
                Some(480.0),
                1.0
            ),
            Some(420.0)
        );
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                true,
                true,
                Some(800.0),
                Some(480.0),
                1.005
            ),
            Some(420.0)
        );
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                true,
                true,
                Some(800.0),
                Some(480.0),
                1.25
            ),
            Some(420.0)
        );
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                true,
                true,
                Some(800.0),
                Some(720.0),
                1.0
            ),
            Some(420.0)
        );
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                true,
                true,
                Some(f64::NAN),
                Some(480.0),
                1.0
            ),
            Some(420.0)
        );
        assert_eq!(
            resolve_reference_viewport_height(
                Some(420.0),
                true,
                true,
                Some(800.0),
                Some(480.0),
                f64::NAN
            ),
            Some(420.0)
        );
    }

    #[test]
    fn keyboard_inset_uses_visual_viewport_occlusion_for_mobile_editing() {
        assert_eq!(
            resolve_keyboard_inset(true, true, Some(844.0), Some(504.0), 0.0, 1.0),
            340.0
        );
        assert_eq!(
            resolve_keyboard_inset(true, true, Some(844.0), Some(504.0), 20.0, 1.0),
            320.0
        );
        // resizes-content browsers shrink innerHeight alongside visualViewport.height.
        assert_eq!(
            resolve_keyboard_inset(true, true, Some(480.0), Some(480.0), 0.0, 1.0),
            0.0
        );
        // Non-editing, desktop pointer, pinch zoom, small deltas (< 100 px), and non-finite values stay 0.
        assert_eq!(
            resolve_keyboard_inset(false, true, Some(844.0), Some(504.0), 0.0, 1.0),
            0.0
        );
        assert_eq!(
            resolve_keyboard_inset(true, false, Some(844.0), Some(504.0), 0.0, 1.0),
            0.0
        );
        assert_eq!(
            resolve_keyboard_inset(true, true, Some(844.0), Some(504.0), 0.0, 1.25),
            0.0
        );
        assert_eq!(
            resolve_keyboard_inset(true, true, Some(844.0), Some(760.0), 0.0, 1.0),
            0.0
        );
        assert_eq!(
            resolve_keyboard_inset(true, true, Some(f64::NAN), Some(504.0), 0.0, 1.0),
            0.0
        );
        assert_eq!(
            resolve_keyboard_inset(true, true, Some(844.0), Some(504.0), f64::NAN, 1.0),
            340.0
        );
        assert!(is_text_entry_element("TEXTAREA", None));
        assert!(is_text_entry_element("INPUT", None));
        assert!(is_text_entry_element("input", Some("search")));
        assert!(!is_text_entry_element("INPUT", Some("checkbox")));
        assert!(!is_text_entry_element("INPUT", Some("radio")));
        assert!(!is_text_entry_element("BUTTON", None));
    }
}
