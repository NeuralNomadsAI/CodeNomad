use super::{remote, switch_action};
use crate::{
    State,
    launcher::{self, recent},
    settings,
    strings::{locale, t},
};
use codenomad_client::settings::servers::{RemoteServerProfile, same_destination};
use rune::{El, Tx, col};
use rune_theme_codenomad::{launcher as theme, layout::Layout};
use std::rc::Rc;

pub(super) struct BrowseCard<'a> {
    pub(super) scope: &'a Rc<()>,
    pub(super) waiting: bool,
    pub(super) switch_blocked: bool,
    pub(super) sidecars_supported: bool,
    pub(super) saved_servers: &'a [RemoteServerProfile],
    pub(super) selected_server: Option<usize>,
    pub(super) phones: &'a [launcher::device_tabs::Device],
    pub(super) server_phones: &'a [launcher::device_tabs::Device],
    pub(super) selected_device: Option<&'a launcher::device_tabs::Device>,
    pub(super) browse_folder_label: &'a str,
    pub(super) browse_folder_help: &'a str,
    pub(super) browse_height: Option<f32>,
}

pub(in crate::launcher) fn still_saved(s: &State, profile: &RemoteServerProfile) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| saved_servers_supported(s, l))
        && settings::remote_servers_snapshot(s)
            .iter()
            .any(|saved| same_destination(saved, profile))
}

/// The local/primary host computer as an icon and name (used for the permanent first source row
/// even while a saved remote server is selected).
fn local_source_display(l: &launcher::Launcher) -> (&'static theme::SourceIcon, String) {
    host_display(
        launcher::saved_server::host(l),
        launcher::saved_server::host_version_meta(l).and_then(|meta| meta.local_request),
    )
}

pub(crate) fn host_display(
    host: Option<&crate::backend::Backend>,
    local_request: Option<bool>,
) -> (&'static theme::SourceIcon, String) {
    let kind = settings::HostKind::classify(host, local_request);
    (&theme::LAPTOP, kind.label().to_owned())
}

pub(super) fn device_icon(device: &launcher::device_tabs::Device) -> &'static theme::SourceIcon {
    use launcher::device_tabs::ClientKind;
    match device.kind {
        ClientKind::Browser => &theme::GLOBE,
        ClientKind::Phone => &theme::SMARTPHONE,
        ClientKind::Desktop => &theme::LAPTOP,
    }
}

/// The computer whose folders and recents this launcher targets: a selected saved server profile,
/// the computer a paired device remote-controls, a remote computer, or this one.
pub(super) fn source_display(
    s: &State,
    l: &launcher::Launcher,
) -> (&'static theme::SourceIcon, String) {
    if let Some(selected) = l.saved_server.as_ref() {
        let all_servers = settings::remote_servers_snapshot(s);
        let name =
            codenomad_client::settings::servers::display_name(&selected.profile, &all_servers);
        (&theme::SERVER, name)
    } else {
        local_source_display(l)
    }
}

pub(in crate::launcher) fn saved_servers_supported(s: &State, l: &launcher::Launcher) -> bool {
    (l.saved_server.is_some() || !l.authentication_required)
        && settings::multi_backend(s)
        && launcher::saved_server::has_restorable_home(l)
        && launcher::saved_server::host(l).is_some_and(|backend| {
            settings::ServerOwner::backend_verified(backend)
                && (backend.client.server_identity().is_none()
                    || backend.client.supports("saved-profile-open"))
        })
        && launcher::saved_server::host_version_meta(l)
            .is_some_and(launcher::VersionMeta::allows_saved_profile_open)
}

fn server_add_supported(s: &State, l: &launcher::Launcher) -> bool {
    (l.saved_server.is_some() || !l.authentication_required)
        && settings::multi_backend(s)
        && launcher::saved_server::host(l).is_some_and(settings::ServerOwner::backend_verified)
        && launcher::saved_server::host_version_meta(l)
            .is_some_and(launcher::VersionMeta::allows_server_add)
}

fn select_server(s: &mut State, profile: &RemoteServerProfile, browse: bool, tx: &mut Tx) {
    let Some(l) = s.screen.launcher() else { return };
    if !still_saved(s, profile) {
        return;
    }
    let same_server = l
        .saved_server
        .as_ref()
        .is_some_and(|p| same_destination(&p.profile, profile));
    let connected = same_server && !remote::needs_inline_panel(l);
    let allow = launcher::server_add::secret_entry_allowed(l);
    if same_server && l.device_tabs.selected.is_some() {
        launcher::saved_server::select_device(s, None, tx);
        if !browse {
            return;
        }
    }
    if connected {
        launcher::browse(s, tx);
    } else {
        launcher::saved_server::select_for(s, profile.clone(), allow, browse, tx);
    }
}

fn device_row(
    props: &BrowseCard<'_>,
    l: &launcher::Launcher,
    device: &launcher::device_tabs::Device,
) -> El {
    let id = device.id.clone();
    let home = device.home;
    let current = props
        .selected_device
        .is_some_and(|selected| selected.id == id && selected.home == home);
    theme::source_row(
        &format!("launcher-device-{id}"),
        device_icon(device),
        &device.label,
        None,
        None,
        current,
        None,
        props.switch_blocked || l.project.is_some(),
        switch_action(props.scope, l, move |s, tx| {
            let Some(l) = s.screen.launcher() else { return };
            if !launcher::device_tabs::devices(s, l)
                .iter()
                .any(|d| d.id == id && d.home == home)
            {
                return;
            }
            let ready = if home {
                launcher::saved_server::use_home(s, tx)
            } else {
                l.saved_server
                    .as_ref()
                    .is_some_and(|selected| still_saved(s, &selected.profile))
            };
            if ready {
                launcher::saved_server::select_device(s, Some(&id), tx);
            }
        }),
    )
}

pub(super) fn browse_card(s: &State, l: &launcher::Launcher, props: BrowseCard<'_>) -> El {
    let remote = l.saved_server.as_ref();
    let (local_icon, local_label) = local_source_display(l);
    let (browse_count, browse_body) = {
        let count = Some(recent::format_item_count(
            1 + props.phones.len() + props.saved_servers.len() + props.server_phones.len(),
        ));
        let local_selected = remote.is_none() && props.selected_device.is_none();
        let local_trailing = theme::source_folder_action(
            "browse-folders",
            props.browse_folder_label,
            if remote.is_none() {
                props.browse_folder_help.to_owned()
            } else {
                props.browse_folder_label.to_owned()
            },
            props.switch_blocked,
            switch_action(props.scope, l, |s, tx| {
                if launcher::saved_server::use_home(s, tx) {
                    launcher::browse(s, tx);
                }
            }),
        );
        let local_help = if local_selected {
            Some(settings::with_shortcut_label(
                s,
                &local_label,
                "browse-folder",
            ))
        } else {
            Some(local_label.clone())
        };
        let local_disabled = if local_selected {
            l.pending || props.waiting
        } else {
            props.switch_blocked || l.project.is_some()
        };
        let (caller, other_phones) = match props.phones.split_first() {
            Some((first, rest))
                if first.id == "mobile" && launcher::device_tabs::caller_first(l) =>
            {
                (Some(first), rest)
            }
            _ => (None, props.phones),
        };
        let mut body = col()
            .full_width()
            .children(caller.map(|device| device_row(&props, l, device)))
            .child(theme::source_row(
                "browse",
                local_icon,
                &local_label,
                None,
                local_help,
                local_selected,
                Some(local_trailing),
                local_disabled,
                switch_action(props.scope, l, move |s, tx| {
                    let Some(l) = s.screen.launcher() else { return };
                    // A paired client starts on its own list, so the computer is an explicit choice.
                    let computer = launcher::device_tabs::paired(l).then_some("computer");
                    if l.saved_server.is_some() {
                        if launcher::saved_server::use_home(s, tx) && computer.is_some() {
                            launcher::saved_server::select_device(s, computer, tx);
                        }
                    } else if launcher::device_tabs::source(l) != "computer" {
                        launcher::saved_server::select_device(s, computer, tx);
                    } else {
                        launcher::browse(s, tx);
                    }
                }),
            ))
            .children(
                other_phones
                    .iter()
                    .map(|device| device_row(&props, l, device)),
            );
        for (index, profile) in props.saved_servers.iter().enumerate() {
            let name =
                codenomad_client::settings::servers::display_name(profile, props.saved_servers);
            let is_selected = props.selected_server == Some(index);
            let is_connecting = is_selected
                && l.saved_server_connecting
                && (l.connection.is_none()
                    || l.authentication_required
                    || remote::approval_active(l));
            let a11y_label = rune_theme_codenomad::catalogue::format(
                locale(),
                "folderSelection.remoteProject.openProject",
                &[("name", name.as_str())],
            );
            let row_key = format!("launcher-saved-server-{}", profile.id);
            let tooltip = format!("{name} — {}", profile.base_url);
            let row_disabled = if is_selected {
                props.waiting || is_connecting || (props.selected_device.is_none() && l.pending)
            } else {
                props.switch_blocked || l.project.is_some()
            };
            let folder_target = profile.clone();
            let trailing = theme::source_folder_action(
                &format!("{row_key}-browse"),
                props.browse_folder_label,
                if is_selected {
                    props.browse_folder_help.to_owned()
                } else {
                    props.browse_folder_label.to_owned()
                },
                row_disabled || (is_selected && remote::needs_inline_panel(l)),
                switch_action(props.scope, l, move |s, tx| {
                    select_server(s, &folder_target, true, tx);
                }),
            );
            let target = profile.clone();
            body = body.child(theme::source_row(
                &row_key,
                &theme::SERVER,
                &name,
                Some(&a11y_label),
                Some(tooltip),
                is_selected && props.selected_device.is_none(),
                Some(trailing),
                row_disabled,
                switch_action(props.scope, l, move |s, tx| {
                    select_server(s, &target, false, tx);
                }),
            ));
            if is_selected {
                body = body.children(
                    props
                        .server_phones
                        .iter()
                        .map(|device| device_row(&props, l, device)),
                );
            }
        }
        (count, body)
    };
    let browse_toolbar = server_add_supported(s, l)
        .then(|| launcher::server_add::view(s, props.switch_blocked, props.browse_height));
    let browse_footer = props.sidecars_supported.then(|| {
        col()
            .full_width()
            .child(theme::source_separator())
            .child(theme::browse_row(
                "launcher-browse-sidecars",
                &theme::SIDECAR,
                t("settings.nav.sidecars"),
                None,
                None,
                props.switch_blocked,
                switch_action(props.scope, l, |s, _| {
                    launcher::meta::invalidate_sidecar_access(s);
                    settings::open_sidecars(s);
                }),
            ))
    });

    theme::card_with_toolbar(
        theme::BROWSE_CARD_KEY,
        t("folderSelection.browseMenu.title"),
        t("folderSelection.browseMenu.title"),
        browse_count,
        None,
        browse_toolbar,
        browse_body,
        browse_footer,
        true,
    )
}
