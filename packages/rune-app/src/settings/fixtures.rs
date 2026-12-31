#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
use super::responsive;
use crate::State;
#[cfg(test)]
use crate::backend::Backend;

#[cfg(test)]
pub(crate) fn fixture_backend(s: &mut State, backend: Backend) {
    s.settings.shared.borrow_mut().backend = Some(backend);
}

#[cfg(test)]
pub(crate) fn fixture_set_timeline_visibility(s: &State, key: &'static str, on: bool) {
    s.settings
        .shared
        .borrow_mut()
        .set_timeline_visibility_batch([(key, on)]);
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

/// The Preferences window over the application's preferences, as the desktop opens it.
#[cfg(test)]
pub(crate) struct FixtureWindow(rune::Runtime<super::view::Window>);

#[cfg(test)]
impl FixtureWindow {
    pub(crate) fn open(s: &State) -> Self {
        let shared = s.settings.shared.clone();
        let window = super::view::Window::new(shared, Default::default());
        let env = rune::Env::new(false, 1.0);
        let size = rune_theme_codenomad::settings::WINDOW_SIZE;
        let mut window = Self(rune::Runtime::new(window, super::view::view, size, env));
        window.frame();
        window
    }

    pub(crate) fn frame(&mut self) {
        let poll = super::view::spec().poll.unwrap();
        self.0.update(|s, tx| {
            poll(s, 0.0, tx);
        });
        self.0.frame(1.0 / 60.0);
    }

    pub(crate) fn focus(&mut self, key: &'static str) {
        self.0.update(|_, tx| tx.focus(key, false));
        self.frame();
    }

    pub(crate) fn key(&mut self, key: rune::Key) {
        self.0.key(key.into());
        self.frame();
    }

    /// The focused element's path and shown text.
    pub(crate) fn focused(&mut self) -> Option<(String, Option<String>)> {
        let mut elements = self.0.elements().into_iter();
        elements.find(|e| e.focused).map(|e| (e.path, e.text))
    }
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
