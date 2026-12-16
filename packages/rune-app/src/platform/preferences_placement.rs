use super::{
    frame_file::{profile_state_file, read_plain_file, write_plain_file},
    storage::Store,
};
use rune::{WindowHandle, WindowSpec};
use serde_json::{Value, json};
#[cfg(test)]
use std::fs;
use std::{path::PathBuf, sync::Mutex};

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
                let _ = write_plain_file(path, "preferences", bytes);
            }
        }
    }
}

static LIVE: Mutex<Option<(WindowHandle, Target)>> = Mutex::new(None);

fn default_preferences_file() -> Option<PathBuf> {
    profile_state_file("rune-preferences", "preferences.json")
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
