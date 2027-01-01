pub use crate::composer::icons::STOP_SQUARE;
pub use crate::icons::{
    ARROW_LEFT, BOOK_OPEN, BRAIN, CHECK_SQUARE, CODE, COINS, FLAG, GLOBE, GRADUATION_CAP,
    HELP_CIRCLE, INFO, LAYERS, LAYOUT_GRID, LINK_2, LOCK, LOG_IN, MIC, MONITOR_UP, PAPERCLIP,
    PENCIL, PLUG_ZAP, PLUS, SHIELD_CHECK, STETHOSCOPE, TERMINAL, TRASH_2,
};
use rune::Icon;

pub static NETWORK: Icon = Icon {
    name: "lucide-network",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3m-7-4V8"/></g>"#,
};

static SLIDERS_HORIZONTAL: Icon = Icon {
    name: "lucide-sliders-horizontal",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/></g>"#,
};
static KEYBOARD: Icon = Icon {
    name: "lucide-keyboard",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 8h.01"/><path d="M12 12h.01"/><path d="M14 8h.01"/><path d="M16 12h.01"/><path d="M18 8h.01"/><path d="M6 8h.01"/><path d="M7 16h10"/><path d="M8 12h.01"/><rect width="20" height="16" x="2" y="4" rx="2"/></g>"#,
};
pub static VOLUME_2: Icon = Icon {
    name: "lucide-volume-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/></g>"#,
};
pub static SERVER: Icon = Icon {
    name: "lucide-server",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" x2="6.01" y1="6" y2="6"/><line x1="6" x2="6.01" y1="18" y2="18"/></g>"#,
};
pub static EXTERNAL_LINK: Icon = Icon {
    name: "lucide-external-link",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/></g>"#,
};
static BAR_CHART_3: Icon = Icon {
    name: "lucide-bar-chart-3",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 3v16a2 2 0 0 0 2 2h16"/><path d="M18 17V9"/><path d="M13 17V5"/><path d="M8 17v-3"/></g>"#,
};
static PUZZLE: Icon = Icon {
    name: "lucide-puzzle",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"/></g>"#,
};
static FILE_COG: Icon = Icon {
    name: "lucide-file-cog",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M4.677 21.5a2 2 0 0 0 1.313.5H18a2 2 0 0 0 2-2V7l-5-5H6a2 2 0 0 0-2 2v2.5"/><circle cx="6" cy="14" r="3"/><path d="m3.2 12.9-.9-.4"/><path d="m3.2 15.1-.9.4"/><path d="m4.9 11.2-.4-.9"/><path d="m4.9 16.8-.4.9"/><path d="m7.5 10.3-.4.9"/><path d="m7.5 17.7-.4-.9"/><path d="m9.7 12.5-.9.4"/><path d="m9.7 15.5-.9-.4"/></g>"#,
};
pub static LANGUAGES: Icon = Icon {
    name: "lucide-languages",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m5 8 6 6"/><path d="m4 14 6-6 2-3"/><path d="M2 5h12"/><path d="M7 2h1"/><path d="m22 22-5-10-5 10"/><path d="M14 18h6"/></g>"#,
};
pub static FILE_EDIT: Icon = Icon {
    name: "lucide-file-pen-line",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m18 5-2.414-2.414A2 2 0 0 0 14.172 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2"/><path d="M21.378 12.626a1 1 0 0 0-3.004-3.004l-4.01 4.012a2 2 0 0 0-.506.854l-.837 2.87a.5.5 0 0 0 .62.62l2.87-.837a2 2 0 0 0 .854-.506z"/><path d="M8 18h1"/></g>"#,
};
pub static UNPLUG: Icon = Icon {
    name: "lucide-unplug",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m19 5 3-3"/><path d="m2 22 3-3"/><path d="M6.3 20.3a2.4 2.4 0 0 0 3.4 0L12 18l-6-6-2.3 2.3a2.4 2.4 0 0 0 0 3.4Z"/><path d="M7.5 13.5 10 11"/><path d="M10.5 16.5 13 14"/><path d="m12 6 6 6 2.3-2.3a2.4 2.4 0 0 0 0-3.4l-2.6-2.6a2.4 2.4 0 0 0-3.4 0Z"/></g>"#,
};
static CLIPBOARD_CHECK: Icon = Icon {
    name: "lucide-clipboard-check",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="8" height="4" x="8" y="2" rx="1" ry="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/><path d="m9 14 2 2 4-4"/></g>"#,
};
pub static SAVE: Icon = Icon {
    name: "lucide-save",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7"/><path d="M7 3v4a1 1 0 0 0 1 1h7"/></g>"#,
};

pub(super) fn section_icon(key: &str) -> &'static rune::Icon {
    match key {
        "settings-general" => &SLIDERS_HORIZONTAL,
        "settings-conversation" => &crate::shell::icons::CONVERSATION,
        "settings-hotkeys" => &KEYBOARD,
        "settings-notifications" => &crate::shell::icons::BELL,
        "settings-voice" => &VOLUME_2,
        "settings-remote" => &MONITOR_UP,
        "settings-servers" => &SERVER,
        "settings-opencode" => &TERMINAL,
        "settings-providers" => &PLUG_ZAP,
        "settings-missions" => &FLAG,
        "settings-stats" => &BAR_CHART_3,
        "settings-sidecars" => &crate::icons::APP_WINDOW,
        "settings-integrations" => &PUZZLE,
        "settings-config-files" => &FILE_COG,
        "settings-advanced" => &crate::shell::icons::SETTINGS,
        "settings-info" => &INFO,
        _ => &crate::shell::icons::SETTINGS,
    }
}

pub(crate) fn content_icon(key: &str) -> &'static rune::Icon {
    let bytes = key.as_bytes();
    if bytes.len() > 11 {
        return &LAYOUT_GRID;
    }
    let mut buf = [0u8; 11];
    for (dst, &src) in buf.iter_mut().zip(bytes) {
        *dst = src.to_ascii_lowercase();
    }
    match &buf[..bytes.len()] {
        b"thinking" => &BRAIN,
        b"diagnostics" => &STETHOSCOPE,
        b"inputs" => &LOG_IN,
        b"usage" => &COINS,
        b"system" => &INFO,
        b"toolgroups" => &LAYERS,
        b"bash" | b"shell" | b"terminal" | b"command" => &TERMINAL,
        b"read" => &BOOK_OPEN,
        b"write" => &FILE_EDIT,
        b"edit" => &crate::shell::icons::PENCIL,
        b"patch" => &PAPERCLIP,
        b"apply_patch" | b"apply-patch" => &LINK_2,
        b"webfetch" | b"web_fetch" | b"websearch" => &GLOBE,
        b"glob" | b"grep" => &crate::shell::icons::SEARCH,
        b"todowrite" | b"todo" | b"todo_write" => &CLIPBOARD_CHECK,
        b"task" | b"subagent" => &CHECK_SQUARE,
        b"execute" => &CODE,
        b"skill" => &GRADUATION_CAP,
        b"question" => &HELP_CIRCLE,
        b"invalid" => &crate::icons::X_MARK,
        _ => &LAYOUT_GRID,
    }
}
