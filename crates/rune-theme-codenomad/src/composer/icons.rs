use rune::Icon;

pub const SEND_PLAY: Icon = Icon {
    name: "composer-send-play",
    view: 24.0,
    body: r#"<polygon fill="currentColor" stroke="none" points="6,4 20,12 6,20"/>"#,
};

pub const STOP_SQUARE: Icon = Icon {
    name: "composer-stop-square",
    view: 20.0,
    body: r#"<rect fill="currentColor" stroke="none" x="4" y="4" width="12" height="12"/>"#,
};

pub const SHELL_PROMPT: Icon = Icon {
    name: "composer-shell-prompt",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 7l5 4-5 4"/><path d="M13 16h6"/></g>"#,
};

pub use crate::icons::CHEVRON_DOWN;

pub const MIC: Icon = crate::icons::lucide_24("composer-mic", crate::icons::svg::MIC);

pub use crate::icons::LOADER_CIRCLE as LOADER;

pub const COPY: Icon = crate::icons::lucide_24("composer-copy", crate::icons::svg::COPY);

pub const PAPERCLIP: Icon =
    crate::icons::lucide_24("composer-paperclip", crate::icons::svg::PAPERCLIP);

pub const CHECK_SQUARE: Icon =
    crate::icons::lucide_24("composer-check-square", crate::icons::svg::CHECK_SQUARE);

pub const SQUARE: Icon = crate::icons::lucide_24("composer-square", crate::icons::svg::SQUARE);

// Lucide Expand, matching Solid PromptAttachmentsBar's pasted-text action.
pub const EXPAND: Icon = crate::icons::lucide_24(
    "composer-expand",
    r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m15 15 6 6"/><path d="m15 9 6-6"/><path d="M21 16v5h-5"/><path d="M21 8V3h-5"/><path d="M3 16v5h5"/><path d="m3 21 6-6"/><path d="M3 8V3h5"/><path d="M9 9 3 3"/></g>"#,
);

pub const SCROLL_TO_FIRST: Icon = Icon {
    name: "composer-scroll-first",
    view: 10.0,
    body: r#"<path fill="currentColor" stroke="none" d="M0 0h10v1.6H0zM5 3l5 7H0z"/>"#,
};

pub const SCROLL_TO_LATEST: Icon = Icon {
    name: "composer-scroll-latest",
    view: 10.0,
    body: r#"<path fill="currentColor" stroke="none" d="M0 8.4h10V10H0zM5 7 0 0h10z"/>"#,
};

pub const ARROW_UP: Icon = Icon {
    name: "composer-arrow-up",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="m5 12 7-7 7 7M12 19V5"/>"#,
};

pub const ARROW_DOWN: Icon = Icon {
    name: "composer-arrow-down",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M12 5v14M19 12l-7 7-7-7"/>"#,
};

pub const CLOSE_X: Icon = Icon {
    name: "composer-close-x",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M18 6 6 18M6 6l12 12"/>"#,
};
