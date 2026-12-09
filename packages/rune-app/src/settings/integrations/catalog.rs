use super::{ScopeChoices, catalog_date, family_label, format_template, localized_summary};
use crate::strings::{locale, t};
use codenomad_client::{
    plugins::Scope,
    settings::integrations::{
        CatalogState, IntegrationFamily, IntegrationScope, IntegrationsSnapshot,
    },
};
use rune::{El, Tx, col, el, row, text};
use rune_theme_codenomad::{
    Space, TextRole, git_panel, info_trigger,
    layout::{self, Layout},
    missions::BOOK_OPEN,
    settings, status_panel,
};

pub(crate) struct CatalogView<'a> {
    pub snapshot: Option<&'a IntegrationsSnapshot>,
    pub unavailable: bool,
    pub reading: bool,
    pub writable: bool,
    pub project_available: bool,
    pub choices: &'a ScopeChoices,
    pub open_info: Option<&'a str>,
    pub open_picker: Option<&'a str>,
}

pub(crate) fn catalog_body<S: 'static>(
    view: CatalogView<'_>,
    layers: &mut Vec<El>,
    refresh: impl Fn(&mut S) + 'static,
    toggle_info: impl Fn(&mut S, &str) + Clone + 'static,
    picker: impl Fn(&mut S, Option<&str>, Option<IntegrationScope>) + Clone + 'static,
    install: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
) -> El {
    let mut list = col().full_width().separate(Space::Xs);
    let catalog_unavailable = view
        .snapshot
        .is_some_and(|s| s.catalog_state == CatalogState::Unavailable);
    if view.unavailable || catalog_unavailable {
        let label = if view.snapshot.is_some() && !catalog_unavailable {
            "integrations.error.retry"
        } else {
            "integrations.catalogUnavailable"
        };
        list = list.child(
            layout::action_row()
                .separate(Space::Xs)
                .child(
                    text(t(label))
                        .text_role(TextRole::Small)
                        .wrap()
                        .role("status"),
                )
                .child(
                    status_panel::compact_icon_action(
                        &git_panel::REFRESH_CW,
                        t("integrations.refresh"),
                        view.reading,
                        move |s: &mut S, _| refresh(s),
                    )
                    .key("integrations-refresh"),
                ),
        );
        if catalog_unavailable || view.snapshot.is_none() {
            return list;
        }
    }
    let Some(snapshot) = view.snapshot else {
        return list.child(
            text(t("rune.loading"))
                .text_role(TextRole::Small)
                .role("status"),
        );
    };
    if snapshot.catalog_state == CatalogState::Stale
        && let Some(date) = catalog_date(snapshot.fetched_at.as_deref())
    {
        list = list.child(
            text(format_template(
                "integrations.catalogStale",
                &[("date", date)],
            ))
            .text_role(TextRole::Small)
            .wrap()
            .role("status"),
        );
    }
    let mut entries = snapshot
        .integrations
        .iter()
        .filter(|entry| entry.installable())
        .peekable();
    if entries.peek().is_none() {
        return list.child(
            text(t("integrations.catalog.allInstalled"))
                .text_role(TextRole::Small)
                .role("status"),
        );
    }
    let global = t(Scope::Global.i18n_key());
    let project = t(Scope::Project.i18n_key());
    for entry in entries {
        let id = &entry.id;
        let name = &entry.display_name;
        let summary = localized_summary(entry, locale());
        let info = (!summary.is_empty()).then(|| {
            let info_id = id.clone();
            let toggle_info = toggle_info.clone();
            info_trigger::tip(
                &format_template("integrations.info", &[("name", name)]),
                summary,
                view.open_info == Some(id),
                move |s: &mut S| toggle_info(s, &info_id),
            )
            .key(format!("integration-info-{id}"))
        });
        let docs = entry.docs.clone().map(|docs| {
            status_panel::compact_icon_action(
                &BOOK_OPEN,
                t("integrations.docs"),
                false,
                move |_: &mut S, tx| {
                    let _ = tx.open_url(&docs);
                },
            )
            .key(format!("integration-docs-{id}"))
        });
        let install_id = id.clone();
        let install = install.clone();
        let scope_label = format!("{} — {name}", t("integrations.catalog.scope"));
        let scope = if entry.family == IntegrationFamily::Native {
            let reason = t("integrations.section.scopeGlobalOnly");
            layout::button(global, false, |_: &mut S| {})
                .w(112.0)
                .opacity(0.65)
                .role("combobox")
                .aria_disabled(true)
                .label(&scope_label)
                .a11y_value(global)
                .description(reason)
                .help(reason)
                .key(format!("integration-scope-{id}"))
        } else {
            let (on_toggle, on_close, on_choose) = (picker.clone(), picker.clone(), picker.clone());
            let current = match view.choices.get(entry, view.project_available) {
                IntegrationScope::Global => global,
                IntegrationScope::Project => project,
            };
            let toggle = id.clone();
            let choose = id.clone();
            let open = view.open_picker == Some(id);
            settings::build_picker(
                settings::picker(
                    &format!("integration-scope-{id}"),
                    &scope_label,
                    &[global, project],
                )
                .width(112.0)
                .current(Some(current))
                .disabled_options(&[false, !view.project_available])
                .open(open && view.writable)
                .disabled(!view.writable)
                .on_toggle(move |s: &mut S| on_toggle(s, (!open).then_some(toggle.as_str()), None))
                .on_close(move |s: &mut S| on_close(s, None, None))
                .on_choose(move |s: &mut S, choice, _| {
                    let scope = if choice == project {
                        IntegrationScope::Project
                    } else {
                        IntegrationScope::Global
                    };
                    on_choose(s, Some(&choose), Some(scope));
                }),
                layers,
            )
        };
        let identity = row()
            .flex_wrap()
            .items_center()
            .separate(Space::Xs)
            .grow(1.0)
            .shrink()
            .min_w(160.0)
            .child(
                text(name)
                    .text_role(TextRole::Button)
                    .literal_direction()
                    .wrap()
                    .shrink()
                    .min_w(0.0),
            )
            .child(el().child(rune_theme_codenomad::attachment::status_badge(
                family_label(entry.family),
            )))
            .children(info)
            .children(docs);
        let controls = row()
            .flex_wrap()
            .items_center()
            .separate(Space::Xs)
            .child(scope)
            .child(
                settings::secondary_action_tx(
                    t("integrations.catalog.install"),
                    !view.writable,
                    move |s: &mut S, tx| install(s, &install_id, tx),
                )
                .label(format!("{} — {name}", t("integrations.catalog.install")))
                .key(format!("integration-install-{id}")),
            );
        list = list.child(
            layout::action_row()
                .justify_between()
                .separate(Space::Xs)
                .child(identity)
                .child(controls)
                .key(format!("integration-catalog-{id}")),
        );
    }
    list.role("list")
}
