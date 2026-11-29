use super::storage::Store;
use rune::{WindowHandle, WindowSpec};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const MAX_FRAME_BYTES: usize = 512;
const MIN_WIDTH: u32 = 480;
const MIN_HEIGHT: u32 = 360;
const MAX_DIM: u32 = 16_384;

enum Target {
    Store(Store),
    File(PathBuf),
}

impl Target {
    fn load(&self) -> Option<Vec<u8>> {
        match self {
            Self::Store(store) => store.preferences_frame(),
            Self::File(path) => read_plain_file(path),
        }
    }

    fn save(&self, bytes: &[u8]) {
        match self {
            Self::Store(store) => {
                let _ = store.save_preferences_frame(bytes);
            }
            Self::File(path) => {
                let _ = write_plain_file(path, bytes);
            }
        }
    }
}

static LIVE: Mutex<Option<(WindowHandle, Target)>> = Mutex::new(None);

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn read_plain_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || linked(&meta) || meta.len() > MAX_FRAME_BYTES as u64 {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_FRAME_BYTES).then_some(bytes)
}

fn write_plain_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.len() > MAX_FRAME_BYTES || !path.is_absolute() {
        return Err(std::io::Error::other("invalid preferences frame path"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing preferences frame parent"))?;
    fs::create_dir_all(parent)?;
    let parent_meta = fs::symlink_metadata(parent)?;
    if !parent_meta.is_dir() || linked(&parent_meta) {
        return Err(std::io::Error::other("invalid preferences frame parent"));
    }
    if let Ok(existing) = fs::symlink_metadata(path)
        && (!existing.is_file() || linked(&existing))
    {
        return Err(std::io::Error::other("invalid preferences frame target"));
    }
    let tmp_name = format!(
        ".preferences-{}.tmp",
        codenomad_client::http::client_id().map_err(std::io::Error::other)?
    );
    let tmp = parent.join(tmp_name);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let write_res = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn profile_key_for_placement() -> String {
    if let Some(raw) = super::setting("CODENOMAD_PROFILE")
        && let Ok(key) = crate::host::profile_name(&raw)
    {
        return key;
    }
    if let Some(raw) = super::setting("CODENOMAD_UPDATE_CHANNEL")
        && !raw.trim().is_empty()
    {
        let mut normalized = String::new();
        for ch in raw.trim().to_ascii_lowercase().chars() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                normalized.push(ch);
            } else if !normalized.ends_with('-') {
                normalized.push('-');
            }
        }
        if !normalized.is_empty() {
            return normalized;
        }
    }
    if cfg!(debug_assertions) {
        "dev".to_owned()
    } else {
        "stable".to_owned()
    }
}

fn default_preferences_file() -> Option<PathBuf> {
    if let Some(dir) = super::setting("RUNE_STATE_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(dir.join("preferences.json"));
    }
    let base = {
        #[cfg(target_os = "windows")]
        {
            super::setting("LOCALAPPDATA").map(PathBuf::from)
        }
        #[cfg(target_os = "macos")]
        {
            super::setting("HOME")
                .map(PathBuf::from)
                .map(|home| home.join("Library").join("Application Support"))
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            super::setting("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| {
                    super::setting("HOME")
                        .map(PathBuf::from)
                        .map(|home| home.join(".local").join("state"))
                })
        }
    }?;
    if !base.is_absolute() {
        return None;
    }
    Some(
        base.join("CodeNomad")
            .join("rune-preferences")
            .join(profile_key_for_placement())
            .join("preferences.json"),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame {
    position: (i32, i32),
    dimensions: (u32, u32),
    maximized: bool,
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
        Some(Self {
            position: (x.as_i64()?.try_into().ok()?, y.as_i64()?.try_into().ok()?),
            dimensions: (width, height),
            maximized: value["maximized"].as_bool()?,
        })
    }

    fn encode(self) -> Vec<u8> {
        json!({
            "version": 1,
            "position": self.position,
            "contentSize": self.dimensions,
            "maximized": self.maximized,
        })
        .to_string()
        .into_bytes()
    }
}

fn placement_store(
    s: &crate::State,
    direct_directory: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Option<Store> {
    if s.workspace.is_some() {
        return crate::workspace::native_window_store(s);
    }
    let directory = direct_directory()?;
    let store = super::block_on(Store::open(directory)).ok()?;
    Some(store)
}

fn placement_target(s: &crate::State) -> Option<Target> {
    if let Some(store) = placement_store(s, super::storage::configured_directory) {
        return Some(Target::Store(store));
    }
    default_preferences_file().map(Target::File)
}

pub(super) fn open<S: 'static>(spec: WindowSpec<S>, s: &crate::State) -> WindowHandle {
    let target = placement_target(s);
    let frame = target
        .as_ref()
        .and_then(Target::load)
        .as_deref()
        .and_then(Frame::decode);
    let spec = match frame {
        Some(frame) => rune_theme_codenomad::settings::placed_window(
            spec,
            frame.position,
            frame.dimensions,
            frame.maximized,
        ),
        None => spec,
    };
    let window = rune::open_window(spec);
    if let Ok(mut live) = LIVE.lock() {
        *live = target.map(|target| (window.clone(), target));
    }
    window
}

pub(crate) fn closed() {
    let Some((window, target)) = LIVE.lock().ok().and_then(|mut live| live.take()) else {
        return;
    };
    let Some(placement) = window.placement() else {
        return;
    };
    if placement.full_screen || placement.minimized && placement.restore.is_none() {
        return;
    }
    let (position, dimensions) = placement
        .restore
        .unwrap_or((placement.position, placement.content_size));
    let bytes = Frame {
        position,
        dimensions,
        maximized: placement.maximized,
    }
    .encode();
    if Frame::decode(&bytes).is_some() {
        target.save(&bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dimensions_and_keeps_negative_monitor_offsets() {
        let frame = Frame {
            position: (-1280, 32),
            dimensions: (960, 700),
            maximized: true,
        };
        assert_eq!(Frame::decode(&frame.encode()), Some(frame));
        assert!(Frame::decode(br#"{"version":2}"#).is_none());
        assert!(
            Frame::decode(
                br#"{"version":1,"position":[0,0],"contentSize":[0,760],"maximized":false}"#
            )
            .is_none()
        );
        assert!(
            Frame::decode(
                br#"{"version":1,"position":[0,0],"contentSize":[300,200],"maximized":false}"#
            )
            .is_none()
        );
    }

    #[test]
    fn fallback_file_target_round_trips_preferences_frame() {
        let dir = std::env::temp_dir().join(format!(
            "rune-preferences-file-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        let path = dir.join("preferences.json");
        let target = Target::File(path.clone());
        let frame = Frame {
            position: (120, 80),
            dimensions: (1240, 840),
            maximized: false,
        };
        target.save(&frame.encode());
        assert_eq!(
            target.load().as_deref().and_then(Frame::decode),
            Some(frame)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn direct_conversation_uses_the_explicit_profile_without_a_workspace() {
        let dir = std::env::temp_dir().join(format!(
            "rune-preferences-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        let mut s = crate::init();
        let frame = Frame {
            position: (-800, 25),
            dimensions: (850, 700),
            maximized: false,
        };
        {
            let store = placement_store(&s, || Some(dir.clone())).unwrap();
            store.save_preferences_frame(&frame.encode()).unwrap();
            assert!(super::super::block_on(store.load()).unwrap().is_none());
        }
        let store = placement_store(&s, || Some(dir.clone())).unwrap();
        assert_eq!(
            Frame::decode(&store.preferences_frame().unwrap()),
            Some(frame)
        );
        drop(store);
        s.workspace = Some(crate::workspace::Ui::new());
        assert!(placement_store(&s, || panic!("workspace owns the directory")).is_none());
        std::fs::remove_file(dir.join("preferences.json")).unwrap();
        std::fs::remove_file(dir.join("state.lock")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
