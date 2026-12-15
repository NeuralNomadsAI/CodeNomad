//! Rune presentation layer for the Extensions disclosure inside right-panel customization.

use super::model::{filter_extension_rows, review_permission_keys};
use crate::{State, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{
    layout,
    search_field::{FieldSize, SearchField},
    status_panel,
};
use std::rc::Rc;

/// A handler of the Extensions section: it acts only while its window scope is current.
pub(super) fn scoped(
    s: &State,
    act: impl Fn(&mut State, &codenomad_client::Wake) + 'static,
) -> Rc<dyn Fn(&mut State, &mut Tx)> {
    scoped_with(s, true, act)
}

/// Same scoped Extensions handler without `tx.instant()` so disclosure chevrons rotate smoothly
/// while the popover's `.instant_changes()` snaps its layout.
fn scoped_disclosure(
    s: &State,
    act: impl Fn(&mut State, &codenomad_client::Wake) + 'static,
) -> Rc<dyn Fn(&mut State, &mut Tx)> {
    scoped_with(s, false, act)
}

fn scoped_with(
    s: &State,
    instant: bool,
    act: impl Fn(&mut State, &codenomad_client::Wake) + 'static,
) -> Rc<dyn Fn(&mut State, &mut Tx)> {
    let scope = s.input_scope.clone();
    Rc::new(move |s, tx| {
        if s.current_scope(&scope) && s.status_services.customize.popover_open {
            let wake = s.wake.clone();
            act(s, &wake);
            if instant {
                tx.instant();
            }
        }
    })
}

/// The Extensions section under Reset: the search field, then the installed panel scripts and
/// the catalogue's other ones, or the review of the package about to be installed.
pub(super) fn extension_section(s: &State) -> Vec<El> {
    use crate::panel_scripts::Catalogue;
    let host = &s.panel_scripts;
    let open = scoped_disclosure(s, |s, wake| s.panel_scripts.open_section(wake));
    let mut out = vec![
        status_panel::customization_divider(),
        status_panel::customization_disclosure(
            t("panelExtensions.section"),
            host.section_open,
            move |s: &mut State, tx| open(s, tx),
        ),
    ];
    // Shown with the section closed too: a tab's checkbox above may be what failed.
    if let Some(error) = host.error() {
        out.push(status_panel::extension_note(
            "panel-extension-error",
            t(error),
            true,
        ));
    }
    if !host.section_open {
        return out;
    }
    let busy = !host.can_review();
    if let Some(package) = &host.reviewed {
        let permissions: Vec<String> = review_permission_keys(&package.permissions)
            .iter()
            .filter_map(|key| {
                rune_theme_codenomad::catalogue::message(crate::strings::locale(), key)
                    .map(str::to_owned)
            })
            .collect();
        let trust = scoped(s, |s, _| s.panel_scripts.trusted = !s.panel_scripts.trusted);
        let install = scoped(s, |s, wake| s.panel_scripts.install(wake));
        let cancel = scoped(s, |s, _| s.panel_scripts.close_review());
        let details = scoped_disclosure(s, |s, _| {
            s.panel_scripts.details_open = !s.panel_scripts.details_open
        });
        let replacement = host.replaces.as_ref().map(|old| {
            rune_theme_codenomad::catalogue::format(
                crate::strings::locale(),
                "panelExtensions.review.replaces",
                &[("name", &old.name), ("version", &old.version)],
            )
        });
        out.push(status_panel::extension_review(
            &format!("{} {} · {}", package.name, package.version, package.id),
            &format!(
                "{} · {} · API {}",
                package.author, package.license, package.api_version
            ),
            host.details_open
                .then_some((package.repository.as_str(), package.digest.as_str())),
            move |s: &mut State, tx| details(s, tx),
            replacement.as_deref(),
            t("panelExtensions.api4.permissions"),
            &permissions,
            t("panelExtensions.warning"),
            t("panelExtensions.trust"),
            host.trusted,
            t("panelExtensions.confirm"),
            t("panelExtensions.cancel"),
            busy,
            move |s: &mut State, tx| trust(s, tx),
            move |s: &mut State, tx| install(s, tx),
            move |s: &mut State, tx| cancel(s, tx),
        ));
        return out;
    }
    let refresh = scoped(s, |s, wake| s.panel_scripts.refresh(wake));
    let scope = s.input_scope.clone();
    let choose = Rc::new(move |s: &mut State, tx: &mut Tx| {
        if s.current_scope(&scope) {
            crate::panel_scripts::choose_zip(s, tx);
            tx.instant();
        }
    });
    let label = t("panelExtensions.catalog.search");
    let search = SearchField::boxed(
        layout::hinted_field(&host.query, label)
            .label(label)
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(|s: &mut State| &mut s.panel_scripts.query),
        "panel-extension-search",
    )
    .field_size(FieldSize::Compact)
    .clear_button(
        !host.query.text.is_empty(),
        t("sessionList.status.clear"),
        |s: &mut State, tx| {
            s.panel_scripts.query = rune::TextEdit::new("");
            tx.focus("panel-extension-search", tx.focus_visible());
        },
    )
    .build();
    out.push(status_panel::extension_toolbar(
        search,
        t("instanceShell.rightPanel.actions.refresh"),
        host.reading() || host.busy(),
        move |s: &mut State, tx| refresh(s, tx),
        Some((t("panelExtensions.install"), busy, choose)),
    ));
    if matches!(host.catalogue, Catalogue::Failed) {
        out.push(status_panel::extension_note(
            "panel-extension-catalog-error",
            t("panelExtensions.catalog.error"),
            true,
        ));
    }
    let listed = filter_extension_rows(host.installed(), host.offered(), &host.query.text);
    if listed.is_empty() && !host.reading() {
        out.push(status_panel::extension_note(
            "panel-extension-empty",
            t("panelExtensions.catalog.empty"),
            false,
        ));
    }
    for row in listed {
        let package = row.package;
        let other = row.actionable_offer();
        let install_label = t(if row.is_installed {
            "panelExtensions.catalog.replace"
        } else {
            "panelExtensions.catalog.install"
        });
        let install = other
            .cloned()
            .map(|entry| scoped(s, move |s, _| s.panel_scripts.review(entry.clone())));
        let remove = row.is_installed.then(|| {
            let package = package.clone();
            scoped(s, move |s, _| s.panel_scripts.ask_removal(&package))
        });
        let asked = host
            .removal
            .as_ref()
            .is_some_and(|(id, digest)| *id == package.id && *digest == package.digest);
        let below = (row.is_installed && asked).then(|| {
            let confirm = scoped(s, |s, wake| s.panel_scripts.remove(wake));
            let cancel = scoped(s, |s, _| s.panel_scripts.removal = None);
            status_panel::extension_removal(
                t("panelExtensions.removeWarning"),
                t("panelExtensions.removeConfirm"),
                t("panelExtensions.cancel"),
                busy,
                move |s: &mut State, tx| confirm(s, tx),
                move |s: &mut State, tx| cancel(s, tx),
            )
        });
        let description = row.description();
        out.push(status_panel::extension_row(
            &package.id,
            &package.name,
            &package.version,
            &format!(
                "{description}\n{}\n{}\n{}\n{}",
                package.id, package.author, package.repository, package.digest
            ),
            install.map(|press| (install_label, busy || host.reading(), press)),
            remove.map(|press| (t("panelExtensions.remove"), busy, press)),
            below,
        ));
    }
    out
}
