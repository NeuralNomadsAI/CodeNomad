//! Main desktop window geometry and UI zoom persistence across launches.
use super::frame_file::{read_plain_file, write_plain_file};
use rune::WindowHandle;
use rune_theme_codenomad::shell;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

const MIN_WIDTH: u32 = 480;
const MIN_HEIGHT: u32 = 360;
const MAX_DIM: u32 = 16_384;
const MIN_DPI_RATIO: f64 = 0.5;
const MAX_DPI_RATIO: f64 = 8.0;

struct Live {
    window: WindowHandle,
    path: PathBuf,
    reset: Option<(String, Frame)>,
    // Read during desktop window frame restore; written cross-platform.
    #[allow(dead_code)]
    before_mutation: Option<Frame>,
    #[cfg(not(target_os = "android"))]
    observed: Option<Frame>,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static LIVE_ZOOM: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

fn clamp_dpi_ratio(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.clamp(MIN_DPI_RATIO, MAX_DPI_RATIO)
    } else {
        1.0
    }
}

fn decode_display(value: &Value) -> Option<((i32, i32), (u32, u32))> {
    let [dx, dy, dw, dh] = value.as_array()?.as_slice() else {
        return None;
    };
    let w = u32::try_from(dw.as_u64()?).ok()?;
    let h = u32::try_from(dh.as_u64()?).ok()?;
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return None;
    }
    Some((
        (dx.as_i64()?.try_into().ok()?, dy.as_i64()?.try_into().ok()?),
        (w, h),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    position: (i32, i32),
    dimensions: (u32, u32),
    dpi_ratio: f64,
    maximized: bool,
    display: Option<((i32, i32), (u32, u32))>,
    ui_zoom: f32,
}

impl Frame {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(bytes).ok()?;
        if value["version"].as_u64() != Some(1) {
            return None;
        }
        let [x, y] = value["position"].as_array()?.as_slice() else {
            return None;
        };
        let [w, h] = value["contentSize"].as_array()?.as_slice() else {
            return None;
        };
        let width = u32::try_from(w.as_u64()?).ok()?;
        let height = u32::try_from(h.as_u64()?).ok()?;
        if !(MIN_WIDTH..=MAX_DIM).contains(&width) || !(MIN_HEIGHT..=MAX_DIM).contains(&height) {
            return None;
        }
        let dpi_ratio = value["dpiRatio"]
            .as_f64()
            .map(clamp_dpi_ratio)
            .unwrap_or(1.0);
        let display = decode_display(&value["display"]);
        let ui_zoom = value["zoom"]
            .as_f64()
            .map(|z| shell::clamp_zoom(z as f32))
            .unwrap_or(1.0);
        Some(Self {
            position: (x.as_i64()?.try_into().ok()?, y.as_i64()?.try_into().ok()?),
            dimensions: (width, height),
            dpi_ratio,
            maximized: value["maximized"].as_bool()?,
            display,
            ui_zoom,
        })
    }

    fn encode(self) -> Vec<u8> {
        let mut object = serde_json::Map::new();
        object.insert("version".into(), json!(1));
        object.insert("position".into(), json!(self.position));
        object.insert("contentSize".into(), json!(self.dimensions));
        object.insert("dpiRatio".into(), json!(clamp_dpi_ratio(self.dpi_ratio)));
        object.insert("maximized".into(), json!(self.maximized));
        if let Some(((dx, dy), (dw, dh))) = self.display {
            object.insert("display".into(), json!([dx, dy, dw, dh]));
        }
        object.insert("zoom".into(), json!(shell::clamp_zoom(self.ui_zoom)));
        Value::Object(object).to_string().into_bytes()
    }
}

fn frame_path(loading: bool) -> Option<PathBuf> {
    #[cfg(not(target_os = "android"))]
    if super::window_restore::profile_directory().is_some() {
        return super::window_restore::frame_path(loading);
    }
    let _ = loading;
    // Isolated developer hosts retain their existing placement path.
    if !cfg!(target_os = "android") && super::setting("RUNE_HOST_ROOT").is_none() {
        return None;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if shell::is_headless()
        || cfg!(any(test, feature = "test-support"))
        || args
            .iter()
            .any(|arg| arg == "--new-window" || super::launch::is_qualification_arg(arg))
    {
        return None;
    }
    super::frame_file::profile_state_file("rune-window", "window-frame.json")
}

fn load_saved_frame() -> Option<Frame> {
    let path = frame_path(true)?;
    if let Some(frame) = read_plain_file(&path).as_deref().and_then(Frame::decode) {
        return Some(frame);
    }
    #[cfg(not(target_os = "android"))]
    if let Some(legacy) =
        super::window_restore::legacy_frame_path().filter(|legacy| legacy != &path)
    {
        return read_plain_file(&legacy).as_deref().and_then(Frame::decode);
    }
    None
}

pub(crate) fn saved_placement() -> Option<shell::SavedWindowPlacement> {
    let frame = load_saved_frame()?;
    set_live_zoom(frame.ui_zoom);
    Some(shell::SavedWindowPlacement {
        position: frame.position,
        content_size: frame.dimensions,
        dpi_ratio: frame.dpi_ratio,
        maximized: frame.maximized,
        display: frame.display,
    })
}

pub(crate) fn saved_zoom() -> f32 {
    load_saved_frame().map_or(1.0, |frame| frame.ui_zoom)
}

pub(crate) fn set_live_zoom(ui_zoom: f32) {
    #[cfg(not(target_os = "android"))]
    if LIVE.lock().is_ok_and(|live| live.is_some())
        && let Some(generation) = super::window_restore::placement_epoch()
    {
        profile_policy_changed(&generation);
    }
    let ui_zoom = shell::clamp_zoom(ui_zoom);
    LIVE_ZOOM.store(ui_zoom.to_bits(), Ordering::Relaxed);
    #[cfg(not(target_os = "android"))]
    if let Ok(mut live) = LIVE.lock()
        && let Some(frame) = live.as_mut().and_then(|live| live.observed.as_mut())
    {
        frame.ui_zoom = ui_zoom;
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn attach(window: WindowHandle) {
    let Some(path) = frame_path(false) else {
        return;
    };
    if let Ok(mut live) = LIVE.lock() {
        #[cfg(not(target_os = "android"))]
        let observed = capture(&window).map(|(frame, _)| frame);
        *live = Some(Live {
            window,
            path,
            reset: None,
            before_mutation: None,
            #[cfg(not(target_os = "android"))]
            observed,
        });
    }
}

fn update_saved_zoom_only(path: &Path, ui_zoom: f32) -> bool {
    let Some(mut existing) = read_plain_file(path).as_deref().and_then(Frame::decode) else {
        return false;
    };
    existing.ui_zoom = shell::clamp_zoom(ui_zoom);
    let bytes = existing.encode();
    Frame::decode(&bytes).is_some() && write_plain_file(path, "window-frame", &bytes).is_ok()
}

fn capture(window: &WindowHandle) -> Option<(Frame, bool)> {
    Some(frame_for(shell::capture_window_placement(window)?))
}

fn frame_for(captured: shell::CapturedWindowPlacement) -> (Frame, bool) {
    let ui_zoom = shell::clamp_zoom(f32::from_bits(LIVE_ZOOM.load(Ordering::Relaxed)));
    let frame = Frame {
        position: captured.position,
        dimensions: captured.content_size,
        dpi_ratio: clamp_dpi_ratio(captured.dpi_ratio),
        maximized: captured.maximized,
        display: captured.display,
        ui_zoom,
    };
    (
        frame,
        captured.full_screen || captured.minimized_without_restore,
    )
}

#[cfg(not(target_os = "android"))]
pub(super) fn observe(placement: shell::CapturedWindowPlacement) {
    if let Some(generation) = super::window_restore::placement_epoch() {
        profile_policy_changed(&generation);
    }
    if let Ok(mut live) = LIVE.lock()
        && let Some(live) = live.as_mut()
    {
        live.observed = Some(frame_for(placement).0);
    }
}

#[cfg(not(target_os = "android"))]
pub(super) fn profile_policy_changed(generation: &str) {
    if super::window_restore::placement_epoch_changed(generation)
        && let Ok(mut live) = LIVE.lock()
        && let Some(live) = live.as_mut()
        && live
            .reset
            .as_ref()
            .is_none_or(|(last, _)| last != generation)
        && let Some(frame) = live
            .before_mutation
            .take()
            .or(live.observed)
            .or_else(|| capture(&live.window).map(|(frame, _)| frame))
    {
        live.reset = Some((generation.to_owned(), frame));
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn begin_startup_mutation() {
    if let Ok(mut live) = LIVE.lock()
        && let Some(live) = live.as_mut()
    {
        live.before_mutation = capture(&live.window).map(|(frame, _)| frame);
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn finish_startup_mutation() {
    if let Some(generation) = super::window_restore::placement_epoch() {
        profile_policy_changed(&generation);
    }
    if let Ok(mut live) = LIVE.lock()
        && let Some(live) = live.as_mut()
    {
        live.before_mutation = None;
    }
}

pub(crate) fn save() {
    #[cfg(not(target_os = "android"))]
    if let Some(generation) = super::window_restore::placement_epoch() {
        profile_policy_changed(&generation);
    }
    let Some(live) = LIVE.lock().ok().and_then(|mut live| live.take()) else {
        return;
    };
    let Some((frame, zoom_only)) = capture(&live.window) else {
        return;
    };
    if live
        .reset
        .as_ref()
        .is_some_and(|(_, baseline)| *baseline == frame)
    {
        return;
    }
    let save = || {
        if zoom_only {
            return update_saved_zoom_only(&live.path, frame.ui_zoom);
        }
        let bytes = frame.encode();
        Frame::decode(&bytes).is_some()
            && write_plain_file(&live.path, "window-frame", &bytes).is_ok()
    };
    #[cfg(not(target_os = "android"))]
    super::window_restore::save_frame(
        live.reset
            .as_ref()
            .map(|(generation, _)| generation.as_str()),
        save,
    );
    #[cfg(target_os = "android")]
    save();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dimensions_preserves_negative_coords_and_clamps_zoom() {
        let frame = Frame {
            position: (-1920, 40),
            dimensions: (1440, 920),
            dpi_ratio: 1.5,
            maximized: true,
            display: Some(((-1920, 0), (1920, 1080))),
            ui_zoom: 1.2,
        };
        assert_eq!(Frame::decode(&frame.encode()), Some(frame));
        let legacy =
            br#"{"version":1,"position":[100,50],"contentSize":[1280,800],"maximized":false}"#;
        assert_eq!(
            Frame::decode(legacy),
            Some(Frame {
                position: (100, 50),
                dimensions: (1280, 800),
                dpi_ratio: 1.0,
                maximized: false,
                display: None,
                ui_zoom: 1.0,
            })
        );
        assert!(Frame::decode(br#"{"version":2}"#).is_none());
        assert!(
            Frame::decode(
                br#"{"version":1,"position":[0,0],"contentSize":[300,200],"maximized":false}"#
            )
            .is_none()
        );
    }

    #[test]
    fn file_target_round_trips_window_frame_and_updates_fullscreen_zoom() {
        let dir = std::env::temp_dir().join(format!(
            "rune-window-frame-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        let path = dir.join("window-frame.json");
        let frame = Frame {
            position: (160, 90),
            dimensions: (1400, 900),
            dpi_ratio: 1.25,
            maximized: false,
            display: Some(((0, 0), (2560, 1440))),
            ui_zoom: 1.1,
        };
        write_plain_file(&path, "window-frame", &frame.encode()).unwrap();
        let loaded = read_plain_file(&path).as_deref().and_then(Frame::decode);
        assert_eq!(loaded, Some(frame));

        update_saved_zoom_only(&path, 1.3);
        let updated = read_plain_file(&path)
            .as_deref()
            .and_then(Frame::decode)
            .unwrap();
        assert_eq!(updated.position, frame.position);
        assert_eq!(updated.dimensions, frame.dimensions);
        assert_eq!(updated.display, frame.display);
        assert!((updated.ui_zoom - 1.3).abs() < 1e-3);
        let _ = std::fs::remove_dir_all(dir);
    }
}
