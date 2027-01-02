use crate::{
    State,
    launcher::{self, recent},
    screen, settings,
    strings::{locale, t},
    workspace,
};
use rune::{Cx, El, Tx, col};
use rune_theme_codenomad::{Space, launcher as theme, layout::Layout, shell::icons};
use std::rc::Rc;

mod connect;
mod recent_menu;
mod recents;
mod remote;
#[cfg(test)]
pub(crate) mod sidecars_tests;
mod sources;
#[cfg(test)]
mod tests;

pub use recent_menu::overlays;
pub(super) use remote::needs_inline_panel;
pub(crate) use sources::host_display;
pub(super) use sources::{saved_servers_supported, still_saved};

const GITHUB_URL: &str = "https://github.com/NeuralNomadsAI/CodeNomad";
const DISCORD_URL: &str =
    "https://discord.com/channels/1391832426048651334/1458412028325793887/1464701235683917945";

/// The local server does not come back by itself: the header of a project says so too.
fn server_away(scope: &Rc<()>) -> El {
    col()
        .full_width()
        .separate(Space::Xs)
        .child(rune_theme_codenomad::feedback::inline_error(t(
            "instanceShell.connection.disconnected",
        )))
        .child(
            rune_theme_codenomad::layout::button_tx(
                t("sessionList.loadError.retry"),
                false,
                screen::action_tx(scope, crate::retry_connection),
            )
            .key("connection-retry"),
        )
}

fn escape(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.key != rune::Key::Escape || event.mods != rune::Mods::default() {
        return false;
    }
    if let Some(l) = s.screen.launcher_mut()
        && !remote::needs_inline_panel(l)
        && !l.recent_query.text.is_empty()
    {
        if !tx.key_repeat() {
            l.recent_query = rune::TextEdit::new("");
            tx.focus("recent-filter", tx.focus_visible());
        }
        return true;
    }
    launcher::saved_server::escape(s, event, tx)
}

// A source can change between rendering and dispatch without replacing the screen.
fn switch_action(
    scope: &Rc<()>,
    l: &launcher::Launcher,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    let generation = l.connection_generation();
    let device = l.device_tabs.selected.clone();
    screen::action_tx(scope, move |s, tx| {
        if let Some(l) = s.screen.launcher()
            && l.connection_generation() == generation
            && l.device_tabs.selected == device
        {
            run(s, tx);
        }
    })
}

fn source_action(
    scope: &Rc<()>,
    l: &launcher::Launcher,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    switch_action(scope, l, move |s, tx| {
        if let Some(l) = s.screen.launcher()
            && l.connection.is_some()
            && !l.authentication_required
            && l.saved_server
                .as_ref()
                .is_none_or(|selected| still_saved(s, &selected.profile))
            && super::device_tabs::selection_available(s, l)
        {
            run(s, tx);
        }
    })
}

pub(crate) fn moved_conversation(s: &State) -> Option<El> {
    use rune_theme_codenomad::feedback::{Feedback, FeedbackTone};
    let l = s.screen.launcher()?;
    let id = l.moved_session.clone()?;
    let target = l.moved_target(s);
    let label = if target.is_some() {
        "missionsPanel.action.openConversation"
    } else {
        "hotkeys.action.browse-folder"
    };
    let open = source_action(&s.input_scope, l, move |s, tx| {
        let Some(l) = s.screen.launcher() else { return };
        if l.pending || l.moved_session.as_ref() != Some(&id) || l.moved_target(s) != target {
            return;
        }
        if let Some(target) = &target {
            let activate = s.notifications.activate_notice_fn();
            activate(s, target.clone());
        } else {
            launcher::browse(s, tx);
        }
    });
    let disabled = l.pending || l.authentication_required || !workspace::input_ready(s);
    let action = rune_theme_codenomad::layout::button_tx(t(label), disabled, open);
    Some(
        Feedback::banner(FeedbackTone::Info, t("sessionList.moved"))
            .action(action.key("open-moved-session"))
            .build(),
    )
}

fn hero_section(s: &State) -> El {
    let scope = s.input_scope.clone();
    let loc = crate::strings::format_locale();
    let stars_count = s.screen.launcher().and_then(|l| l.github_stars.count());
    let stars_label = t("folderSelection.links.githubStars");
    let stars_caption =
        stars_count.map(|count| launcher::github_stars::format_compact_count(loc, count));
    let stars_tooltip = launcher::github_stars::format_tooltip(loc, stars_label, stars_count);
    let open_url = |url: &'static str| {
        screen::action_tx(&scope, move |_, tx| {
            let _ = tx.open_url_then(url, |_: &mut State, _, _| {});
        })
    };
    let links = vec![
        theme::link_button(
            "launcher-link-sponsor",
            theme::LinkGlyph::Icon(&theme::HEART),
            Some(t("newTab.sponsor")),
            t("newTab.sponsor"),
            t("newTab.sponsor"),
            screen::action_tx(&scope, s.shell.open_sponsor_page_fn()),
        ),
        theme::link_button(
            "launcher-link-github",
            theme::LinkGlyph::Icon(&theme::GITHUB),
            None,
            t("folderSelection.links.github"),
            t("folderSelection.links.github"),
            open_url(GITHUB_URL),
        ),
        theme::link_button(
            "launcher-link-stars",
            theme::LinkGlyph::Stars,
            stars_caption.as_deref(),
            stars_label,
            &stars_tooltip,
            open_url(GITHUB_URL),
        ),
        theme::link_button(
            "launcher-link-discord",
            theme::LinkGlyph::Icon(&theme::DISCORD),
            None,
            t("folderSelection.links.discord"),
            t("folderSelection.links.discord"),
            open_url(DISCORD_URL),
        ),
    ];
    theme::hero(t("folderSelection.logoAlt"), t("window.title.main"), links)
}

fn version_footer(s: &State, l: &launcher::Launcher, scope: &Rc<()>) -> Option<El> {
    let label = launcher::saved_server::host_version_meta(l).and_then(recent::format_version_pill);
    let release = crate::launcher::update_offer(s).map(|offer| {
        let url = offer.url.clone();
        let tooltip = rune_theme_codenomad::catalogue::format(
            locale(),
            "releases.devUpdateAvailable.message",
            &[("version", offer.version.as_str())],
        );
        #[cfg(not(target_arch = "wasm32"))]
        let action_label = if cfg!(target_os = "android") {
            t("settings.info.updates.downloadApk")
        } else if crate::platform::updater::in_place_ready()
            && s.desktop_updates
                .installable_offer(&offer.version)
                .is_some()
        {
            t("releases.desktop.install")
        } else {
            t("releases.devUpdateAvailable.action")
        };
        #[cfg(target_arch = "wasm32")]
        let action_label = t("releases.devUpdateAvailable.action");
        let on_open = screen::action_tx(scope, move |s: &mut State, tx| {
            #[cfg(not(target_arch = "wasm32"))]
            if cfg!(target_os = "android") {
                crate::launcher::desktop_updates::open_apk(s, &offer.version, tx);
                return;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if crate::launcher::start_desktop_update_install_for_version(s, &offer.version, tx) {
                return;
            }
            let _ = s;
            let _ = tx.open_url_then(&url, |_: &mut State, _, _| {});
        });
        (action_label, tooltip, on_open)
    });
    if label.is_none() && release.is_none() {
        return None;
    }
    Some(match release {
        Some((action_label, tooltip, on_open)) => theme::version_pill(
            label.as_deref(),
            Some(theme::VersionReleaseLink {
                label: action_label,
                tooltip: &tooltip,
                on_open: Box::new(on_open),
            }),
        ),
        None => theme::version_pill::<State>(label.as_deref(), None),
    })
}

fn top_actions(s: &State, scope: &Rc<()>, switch_blocked: bool) -> Option<El> {
    let temp_action = s.temporary.supports_temporary(s).then(|| {
        theme::top_action_button(
            "new-temporary-tab",
            &icons::HOURGLASS,
            t("newTab.temporary"),
            settings::with_shortcut_label(
                s,
                t("folderSelection.temporary.description"),
                "new-temporary-instance",
            ),
            switch_blocked || !s.temporary.can_create(s),
            screen::action_tx(scope, |s, tx| {
                let create = s.temporary.create_fn();
                create(s, tx);
            }),
        )
    });
    let clone_action = launcher::clone::supports_clone(s).then(|| {
        theme::top_action_button(
            launcher::clone::CLONE_BUTTON_KEY,
            &theme::GIT_BRANCH,
            t("folderSelection.clone.button"),
            t("folderSelection.clone.button").to_owned(),
            switch_blocked,
            screen::action_tx(scope, |s, tx| {
                let _ = launcher::clone::open(s, tx);
            }),
        )
    });
    (temp_action.is_some() || clone_action.is_some())
        .then(|| theme::top_actions(clone_action, temp_action))
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(l) = s.screen.launcher() else {
        return rune::el();
    };
    #[cfg(target_arch = "wasm32")]
    if l.connection.is_none() && crate::platform::pairing::required(s) {
        return rune::el();
    }
    let scope = s.input_scope.clone();
    let waiting = !workspace::input_ready(s);
    let busy = l.pending || l.managed_renewal.is_some();
    let viewport_width = theme::viewport_width(cx, s.shell.width());
    let stacked = theme::is_stacked(viewport_width);
    let mut hero = hero_section(s);
    // A saved server's card shows its own failure.
    let mut failure = if l.saved_server.is_some() {
        None
    } else if l.server_unavailable && !busy {
        Some(server_away(&scope))
    } else {
        launcher::opencode_update::failure(l, &scope)
    };
    // A folder that stayed closed looks like lost work: say why where one looks first.
    if launcher::opencode_update::is_refused(l)
        && let Some(notice) = failure.take()
    {
        hero = col()
            .full_width()
            .separate(Space::Sm)
            .child(hero)
            .child(notice);
    }

    let status = if l.saved_server.is_none() && (busy || failure.is_some()) {
        let mut block = col().full_width().separate(Space::Xs);
        if busy {
            block = block.child(rune_theme_codenomad::loading::status(t("rune.loading")));
        }
        block = block.children(failure);
        Some(block)
    } else {
        None
    };

    let version_footer = version_footer(s, l, &scope);

    if l.saved_server.is_none() && (l.connection.is_none() || l.authentication_required) {
        return theme::shell(
            stacked,
            None,
            hero,
            theme::single_column(connect::card(s, l, busy)),
            status,
            version_footer,
        );
    }

    let remote = l.saved_server.as_ref();
    let switch_blocked =
        waiting || remote::approval_blocks_switch(l) || (busy && !l.saved_server_connecting);
    let top_actions = top_actions(s, &scope, switch_blocked);

    let saved_servers = if saved_servers_supported(s, l) {
        settings::remote_servers_snapshot(s)
    } else {
        Vec::new()
    };
    let sidecars_supported =
        launcher::saved_server::host(l).is_some_and(|host| host.client.supports("sidecars"));
    let devices = super::device_tabs::devices(s, l);
    let (phones, raw_server_phones) =
        devices.split_at(devices.partition_point(|device| device.home));
    let selected_server = remote.and_then(|selected| {
        saved_servers.iter().position(|profile| {
            codenomad_client::settings::servers::same_destination(&selected.profile, profile)
        })
    });
    let server_phones = if selected_server.is_some() && !remote::needs_inline_panel(l) {
        raw_server_phones
    } else {
        &[]
    };
    let selected_device = phones.iter().chain(server_phones).find(|device| {
        super::device_tabs::source(l) == device.id && device.home == remote.is_none()
    });
    let browse_folder_label = t("hotkeys.action.browse-folder");
    let browse_folder_help = settings::with_shortcut_label(s, browse_folder_label, "browse-folder");
    let stacked_metrics = theme::measure_stacked(
        cx,
        stacked,
        sidecars_supported,
        l.server_add.browse_height_hold(),
    );

    let browse_card = sources::browse_card(
        s,
        l,
        sources::BrowseCard {
            scope: &scope,
            waiting,
            switch_blocked,
            sidecars_supported,
            saved_servers: &saved_servers,
            selected_server,
            phones,
            server_phones,
            selected_device,
            browse_folder_label,
            browse_folder_help: &browse_folder_help,
            browse_height: stacked_metrics.browse_height,
        },
    );
    let recent_card = recents::recent_card(
        s,
        l,
        recents::RecentCard {
            scope: &scope,
            waiting,
            busy,
            saved_servers: &saved_servers,
            selected_device,
            browse_folder_label,
            browse_folder_help: &browse_folder_help,
        },
    );

    theme::shell(
        stacked,
        top_actions,
        hero,
        theme::columns(stacked, stacked_metrics, browse_card, recent_card),
        status,
        version_footer,
    )
    .on_key(escape)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn browsing_studio() -> (State, sidecars_tests::CrudMockServer) {
    let server = sidecars_tests::CrudMockServer::start(vec![]);
    let mut s = tests::connected_home_state();
    settings::fixture_state(
        &mut s,
        serde_json::json!({"remoteServers":[{
            "id":"studio", "name":"Studio", "baseUrl":"https://studio.example"
        }]}),
    );
    let profile = settings::remote_servers_snapshot(&s).remove(0);
    let backend = crate::platform::block_on(codenomad_client::settings::servers::admit_profile(
        &server.backend,
        &profile,
    ))
    .unwrap();
    let l = s.screen.launcher_mut().unwrap();
    l.connection = Some(server.backend.clone());
    l.server_id = Some("srv-crud".into());
    l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
    let selection = launcher::saved_server::Selection::fixture_connected(
        profile,
        backend,
        "srv-remote-crud".into(),
    );
    assert!(launcher::saved_server::activate(l, Some(selection)));
    (s, server)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod device_menu_tests;
