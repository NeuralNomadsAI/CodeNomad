#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
use super::responsive;
use crate::State;
#[cfg(test)]
use crate::backend::Backend;

#[cfg(test)]
pub(crate) fn fixture_backend(s: &mut State, backend: Backend) {
    s.settings.shared.borrow_mut().backend = Some(backend);
}

/// Shared model preferences for views built without an application state.
#[cfg(test)]
pub(crate) fn fixture_model_preferences(
    config: serde_json::Value,
) -> std::rc::Rc<std::cell::RefCell<super::preferences::Preferences>> {
    let mut preferences = super::preferences::Preferences::default();
    preferences.fixture_config_doc(config);
    preferences.fixture_state(serde_json::json!({}));
    std::rc::Rc::new(std::cell::RefCell::new(preferences))
}

#[cfg(test)]
pub(crate) fn fixture_refreshing(s: &State) -> bool {
    s.settings.shared.borrow().fixture_refreshing()
}

#[cfg(test)]
pub(crate) fn fixture_state(s: &mut State, value: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_state(value);
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
pub(crate) fn preferences_requested(s: &State) -> Option<&'static str> {
    s.settings.window.as_ref()?;
    Some(
        s.settings
            .shared
            .borrow()
            .open_section
            .map_or("other", responsive::Section::pane_key),
    )
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn fixture_transcript(s: &mut State, settings: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_transcript(settings);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn fixture_appearance(
    s: &mut State,
    light_scheme: &str,
    dark_scheme: &str,
    high_contrast: &str,
) {
    s.settings
        .shared
        .borrow_mut()
        .fixture_appearance(light_scheme, dark_scheme, high_contrast);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn fixture_message_usage(s: &mut State, mode: &str) {
    s.settings.shared.borrow_mut().fixture_usage(mode);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn fixture_config_doc(s: &mut State, doc: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_config_doc(doc);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn has_window(s: &State) -> bool {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    {
        s.settings.window.is_some()
    }
    #[cfg(any(target_arch = "wasm32", mobile))]
    {
        s.settings.web.shown()
    }
}

#[cfg(test)]
pub(crate) fn fixture_shortcuts(s: &State, overrides: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_shortcuts(overrides);
}

#[cfg(test)]
pub(crate) fn fixture_settings(s: &State, settings: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_settings(settings);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn fixture_config(s: &mut State, url: &str, settings: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_config(url, settings);
}
