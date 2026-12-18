use super::{super::Catalog, Visibility};
use crate::strings::t;
use codenomad_client::settings::provider_auth::{ListedProvider, ProviderModel};
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole, info_trigger,
    layout::{self, Layout},
    search_field::SearchField,
    settings as chrome,
};

impl Visibility {
    pub(in crate::settings::providers) fn view<S: 'static>(
        &self,
        provider: &ListedProvider,
        access: fn(&mut S) -> &mut Catalog,
    ) -> El {
        let shared = provider
            .models
            .windows(2)
            .any(|pair| pair[0].provider_id != pair[1].provider_id);
        let mut keyed: Vec<(&ProviderModel, String, String)> = provider
            .models
            .iter()
            .map(|m| (m, m.name.to_lowercase(), m.id.to_lowercase()))
            .collect();
        keyed.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
        let interactive = self.loaded && !self.load_failed;
        let total = keyed.len();
        let visible_count = keyed
            .iter()
            .filter(|(m, _, _)| !self.is_hidden(&m.provider_id, &m.id))
            .count();
        let query = self.search.text.trim().to_lowercase();
        let filtered: Vec<&ProviderModel> = if query.is_empty() {
            keyed.iter().map(|(m, _, _)| *m).collect()
        } else {
            keyed
                .iter()
                .filter(|(m, name, id)| {
                    name.contains(&query)
                        || id.contains(&query)
                        || shared && m.provider_id.to_lowercase().contains(&query)
                })
                .map(|(m, _, _)| *m)
                .collect()
        };

        let title =
            t("settings.providers.modelVisibility.title").replace("{provider}", &provider.name);
        let back_btn = chrome::icon_label_action(
            "back",
            t("settings.providers.modelVisibility.back"),
            false,
            move |s: &mut S, _| access(s).visibility.close(),
        )
        .key("provider-model-visibility-back");
        let info_btn = info_trigger::tip(
            &title,
            t("settings.providers.modelVisibility.subtitle"),
            self.info_open,
            move |s: &mut S| {
                let vis = &mut access(s).visibility;
                vis.info_open = !vis.info_open;
            },
        )
        .key("provider-model-visibility-info");
        let search_input = SearchField::boxed(
            layout::hinted_field(
                &self.search,
                t("settings.providers.modelVisibility.search.placeholder"),
            )
            .label(t("settings.providers.modelVisibility.search.label"))
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(move |s: &mut S| &mut access(s).visibility.search)
            .on_key(move |s: &mut S, event, tx| {
                if event.key == rune::Key::Escape
                    && event.mods == rune::Mods::default()
                    && !access(s).visibility.search.text.is_empty()
                {
                    if !tx.key_repeat() {
                        access(s).visibility.search = TextEdit::new("");
                        tx.focus("provider-model-visibility-search", tx.focus_visible());
                    }
                    return true;
                }
                false
            }),
            "provider-model-visibility-search",
        )
        .clear_button(
            !self.search.text.is_empty(),
            t("sessionList.status.clear"),
            move |s: &mut S, tx| {
                access(s).visibility.search = TextEdit::new("");
                tx.focus("provider-model-visibility-search", tx.focus_visible());
            },
        )
        .build();
        let count_text = t("settings.providers.modelVisibility.count.visible")
            .replace("{visible}", &visible_count.to_string())
            .replace("{total}", &total.to_string());
        let all_models: std::sync::Arc<[ProviderModel]> = provider.models.as_slice().into();
        let all_models_show = std::sync::Arc::clone(&all_models);
        let show_all_btn = chrome::secondary_action(
            t("settings.providers.modelVisibility.actions.showAll"),
            total == 0 || !interactive,
            move |s: &mut S| access(s).visibility.set_all_visible(&all_models_show, true),
        )
        .key("provider-model-visibility-show-all");
        let hide_all_btn = chrome::secondary_action(
            t("settings.providers.modelVisibility.actions.hideAll"),
            total == 0 || !interactive,
            move |s: &mut S| access(s).visibility.set_all_visible(&all_models, false),
        )
        .key("provider-model-visibility-hide-all");

        let mut section = col()
            .key("provider-model-visibility")
            .full_width()
            .separate(Space::Sm)
            .child(chrome::model_visibility_header(back_btn, &title, info_btn))
            .child(chrome::model_visibility_toolbar(
                search_input,
                &count_text,
                show_all_btn,
                hide_all_btn,
            ));

        if self.load_failed {
            section = section.child(
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "rune.connect_error",
                    )))
                    .child(
                        layout::button(
                            t("sessionList.loadError.retry"),
                            false,
                            move |s: &mut S| {
                                access(s).visibility.retry_load();
                            },
                        )
                        .key("provider-model-visibility-retry"),
                    ),
            );
        } else if !self.loaded {
            section = section.child(
                text(t("rune.loading"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        }

        if self.save_failed {
            section = section.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.providers.modelVisibility.save.failed",
            )));
        }

        if filtered.is_empty() {
            section = section.child(
                text(t("settings.providers.modelVisibility.list.empty"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        } else {
            let list_label = t("settings.providers.modelVisibility.list.label")
                .replace("{provider}", &provider.name);
            let rows = filtered.into_iter().enumerate().map(|(index, model)| {
                let checked = !self.is_hidden(&model.provider_id, &model.id);
                let pid = model.provider_id.clone();
                let mid = model.id.clone();
                let display_name = if model.name.is_empty() {
                    model.id.as_str()
                } else {
                    model.name.as_str()
                };
                let qualified = shared.then(|| format!("{pid}/{mid}"));
                let key = format!("provider-model-row-{}:{pid}:{mid}", pid.len());
                chrome::model_visibility_row(
                    display_name,
                    qualified.as_deref().unwrap_or(&model.id),
                    checked,
                    !interactive,
                    index == 0,
                    move |s: &mut S| access(s).visibility.toggle_model(&pid, &mid),
                )
                .key(key)
            });
            section = section.child(chrome::model_visibility_list(&list_label, rows));
        }

        section
    }
}
