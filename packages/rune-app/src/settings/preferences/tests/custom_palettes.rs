use super::*;
use rune_theme_codenomad::palettes::{ColorField, ColorSchemeColors};

mod builtin_overrides;
mod legacy_schemes;
mod presets;
mod slot_migrations;

fn merge_patch(target: &Value, patch: &Value) -> Value {
    let Some(patch_obj) = patch.as_object() else {
        return patch.clone();
    };
    let mut out = target.as_object().cloned().unwrap_or_default();
    for (key, value) in patch_obj {
        if value.is_null() {
            out.remove(key);
        } else {
            let base = out.get(key).cloned().unwrap_or(Value::Null);
            out.insert(key.clone(), merge_patch(&base, value));
        }
    }
    Value::Object(out)
}

async fn wait_palette_save(prefs: &mut Preferences) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while prefs.palette_saving() {
        prefs.poll();
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
