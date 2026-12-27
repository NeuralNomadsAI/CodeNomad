use super::*;

pub(super) fn view(
    s: &Window,
    cx: &Cx<Window>,
    prefs: &Preferences,
    system_dark: bool,
    system_more: bool,
    layers: &mut Vec<El>,
) -> El {
    let workbench_width = cx
        .window_layout_with("palette-workbench", |rect| rect[2])
        .unwrap_or(0.0);
    let actions_width = cx
        .window_layout_with("palette-actions", |rect| rect[2])
        .unwrap_or(0.0);
    let server = s.server_settings.slot(
        &s.shared,
        s.servers_support(prefs),
        layers,
        |s: &mut Window| &mut *s.server_settings,
    );
    let memory = super::super::memory::card(
        &s.shared,
        s.server_settings.memory_server(prefs),
        &s.memory_help,
        layers,
        |s: &mut Window| {
            (s.section == Section::General && s.confirm_close.is_none() && !s.closing)
                .then_some(&mut s.memory_help)
        },
        |s: &mut Window| &mut *s.memory_editor,
    );
    // Below the server picker when there is one.
    let (memory, server_memory) = if server.split(&s.shared) {
        (None, memory)
    } else {
        (memory, None)
    };
    col()
        .full_width()
        .child(s.general.view(
            &s.shared,
            system_dark,
            system_more,
            workbench_width,
            actions_width,
            layout::touch_sizes(cx.touch_controls()),
            layers,
            |s: &mut Window| &mut *s.general,
        ))
        .children(memory)
        .child(super::super::startup_state::view(
            &s.shared,
            s.general.startup_help,
            |s: &mut Window| s.general.startup_help = !s.general.startup_help,
            s.data_profiles
                .view(prefs.window_wake.clone(), |s: &mut Window| {
                    &mut *s.data_profiles
                }),
        ))
        .children(
            s.behavior
                .view(&s.shared, server, true, |s: &mut Window| &mut s.behavior),
        )
        .children(server_memory)
}
