use super::Preferences;
use serde_json::{Value, json};

impl Preferences {
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::settings) fn fixture_transcript(&mut self, settings: Value) {
        self.config.snapshot = Some(json!({ "settings": settings }));
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_config_doc(&mut self, doc: Value) {
        self.config.snapshot = Some(doc);
    }

    #[cfg(test)]
    pub(in crate::settings) fn notification_test_config(&mut self, snapshot: Option<Value>) {
        self.reset_notification_fixture();
        self.config.snapshot = snapshot;
    }

    #[cfg(test)]
    pub(in crate::settings) fn reset_notification_fixture(&mut self) {
        self.config = Default::default();
        self.fixture();
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_shortcuts(&mut self, overrides: Value) {
        self.config.snapshot = Some(json!({"settings": {"hotkeyOverrides": overrides}}));
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_settings(&mut self, settings: Value) {
        self.config.snapshot = Some(json!({"settings": settings}));
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(in crate::settings) fn fixture_config(&mut self, url: &str, settings: Value) {
        let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.base = url.into();
        self.backend = Some(backend);
        self.config.snapshot = Some(json!({"settings": settings}));
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::settings) fn fixture_servers(&mut self, locale: &str) {
        self.config.snapshot = Some(json!({"settings":{"locale":locale,"multiBackend":true}}));
        self.state.snapshot = Some(json!({
            "appearancePreferences":{"mode":"system","light":{"scheme":{"id":"light"}},"dark":{"scheme":{"id":"classic"}}},
            "remoteServers":[
                {"id":"srv-studio","name":"Studio","baseUrl":"https://studio.local:9899","skipTlsVerify":false},
                {"id":"srv-build","name":"Buildbox","baseUrl":"http://127.0.0.1:9899","skipTlsVerify":false,"ssh":{"host":"build.lan"}}
            ]
        }));
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_multi_backend_disabled(&mut self, locale: &str) {
        self.config.snapshot = Some(json!({"settings":{"locale":locale,"multiBackend":false}}));
        self.state.snapshot = Some(
            json!({"appearancePreferences":{"mode":"system","light":{"scheme":{"id":"light"}},"dark":{"scheme":{"id":"classic"}}}}),
        );
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::settings) fn fixture(&mut self) {
        self.fixture_locale("en");
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::settings) fn fixture_locale(&mut self, locale: &str) {
        self.config.snapshot = Some(json!({"settings":{"locale":locale}}));
        self.state.snapshot = Some(
            json!({"appearancePreferences":{"mode":"system","light":{"scheme":{"id":"light"}},"dark":{"scheme":{"id":"classic"}}}}),
        );
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::settings) fn fixture_opencode(&mut self, locale: &str) {
        self.fixture_locale(locale);
        self.show_server = true;
        self.server.snapshot = Some(json!({"logLevel":"DEBUG"}));
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_state(&mut self, value: Value) {
        self.state.snapshot = Some(value);
        self.revision += 1;
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_server(&mut self, value: Value) {
        self.server.snapshot = Some(value);
        self.revision += 1;
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_appearance(
        &mut self,
        light_scheme: &str,
        dark_scheme: &str,
        high_contrast: &str,
    ) {
        self.config.snapshot =
            Some(json!({"settings":{"locale":"en","highContrast":high_contrast}}));
        self.state.snapshot = Some(
            json!({"appearancePreferences":{"mode":"system","light":{"scheme":{"id":light_scheme}},"dark":{"scheme":{"id":dark_scheme}}}}),
        );
        self.revision += 1;
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_mode(&mut self, mode: &'static str) {
        if let Some(state) = &mut self.state.snapshot {
            state["appearancePreferences"]["mode"] = json!(mode);
            self.revision += 1;
        }
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_config_read_failed(&mut self, failed: bool) {
        self.config.set_read_failed(failed);
        self.revision += 1;
    }

    #[cfg(test)]
    pub(in crate::settings) fn fixture_usage(&mut self, mode: &str) {
        let config = self
            .config
            .snapshot
            .get_or_insert_with(|| json!({"settings": {}}));
        config["settings"]["showUsageMetrics"] = json!(mode != "hidden");
        config["settings"]["usageMetricsExpansion"] = json!(mode);
    }
}
