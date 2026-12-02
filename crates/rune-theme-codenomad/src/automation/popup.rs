use rune::{PopupEntry, PopupMenu};

fn normalize_label(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) enum PopupMatch {
    Found {
        id: String,
        title: String,
        enabled: bool,
    },
    Missing,
}

pub(super) fn find_popup_item(menu: &PopupMenu, wanted: &str) -> PopupMatch {
    let mut items = Vec::new();
    collect_popup_items(menu, &mut items);
    if let Some(item) = items
        .iter()
        .find(|item| item.title() == wanted || item.id() == wanted)
    {
        return PopupMatch::Found {
            id: item.id().to_owned(),
            title: item.title().to_owned(),
            enabled: item.is_enabled(),
        };
    }
    let needle = normalize_label(wanted);
    if let Some(item) = items.iter().find(|item| {
        normalize_label(item.title()) == needle || normalize_label(item.id()) == needle
    }) {
        return PopupMatch::Found {
            id: item.id().to_owned(),
            title: item.title().to_owned(),
            enabled: item.is_enabled(),
        };
    }
    PopupMatch::Missing
}

pub(super) fn collect_popup_items<'a>(menu: &'a PopupMenu, out: &mut Vec<&'a rune::PopupItem>) {
    for entry in menu.entries() {
        match entry {
            PopupEntry::Item(item) => out.push(item),
            PopupEntry::Submenu { menu, enabled, .. } if *enabled => {
                collect_popup_items(menu, out);
            }
            _ => {}
        }
    }
}

pub fn missing_option_error<'a>(
    wanted: &str,
    target: &str,
    options: impl IntoIterator<Item = (&'a str, &'a str, bool)>,
) -> String {
    const MAX_OPTIONS: usize = 12;
    const MAX_LABEL_CHARS: usize = 80;
    let quote = |raw: &str| {
        let mut chars = raw.char_indices();
        let bounded = match chars.nth(MAX_LABEL_CHARS - 1) {
            Some((end, _)) if chars.next().is_some() => format!("{}…", &raw[..end]),
            _ => raw.to_owned(),
        };
        serde_json::Value::from(bounded).to_string()
    };
    let mut options = options.into_iter().take(MAX_OPTIONS + 1);
    let mut available = options
        .by_ref()
        .take(MAX_OPTIONS)
        .map(|(label, value, disabled)| {
            let label = if label.is_empty() { value } else { label };
            let mut option = quote(label);
            if !value.is_empty() && value != label {
                option.push_str(&format!(" ({})", quote(value)));
            }
            if disabled {
                option.push_str(" [disabled]");
            }
            option
        })
        .collect::<Vec<_>>();
    if options.next().is_some() {
        available.push("…".to_owned());
    }
    format!(
        "No option matching {} in {target}. Available options: {}",
        quote(wanted),
        available.join(", ")
    )
}
