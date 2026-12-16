//! Offscreen gallery of the right panel's customization popover, with synthetic content and no
//! backend. `RUNE_POPOVER_CASE` is `list` (default), `removal`, `review` or `details`;
//! `RUNE_POPOVER_PANEL` is the panel's width (320 by default), the window being as wide.
use rune::{Cx, El, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    layout,
    search_field::{FieldSize, SearchField},
    status_panel, tokens,
};
use std::rc::Rc;

struct Gallery {
    mode: String,
    width: f32,
    query: TextEdit,
}

fn init() -> Gallery {
    Gallery {
        mode: std::env::var("RUNE_POPOVER_CASE").unwrap_or_else(|_| "list".into()),
        width: std::env::var("RUNE_POPOVER_PANEL")
            .ok()
            .and_then(|width| width.parse().ok())
            .unwrap_or(320.0),
        query: TextEdit::default(),
    }
}

fn nothing(_: &mut Gallery, _: &mut Tx) {}

fn press() -> status_panel::Press<Gallery> {
    Rc::new(nothing)
}

fn item(key: &str, label: &str, checked: bool, indented: bool) -> El {
    status_panel::customization_item_row(
        key.to_owned(),
        label,
        checked,
        false,
        false,
        indented,
        nothing,
        None,
    )
}

fn extensions(s: &Gallery) -> Vec<El> {
    let mut out = vec![
        status_panel::customization_divider(),
        status_panel::customization_disclosure("Extensions", true, nothing),
    ];
    if s.mode == "review" || s.mode == "details" {
        out.push(status_panel::extension_review(
            "Design 0.1.1",
            "NeuralNomadsAI · MIT · API 1",
            (s.mode == "details").then_some((
                "https://github.com/NeuralNomadsAI/CodeNomad-Extensions",
                "3f0c9a8d1e2b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5",
            )),
            nothing,
            None,
            "Permissions, en plus de l'identifiant de la session actuelle, de la langue et de l'apparence :",
            &[
                "Lire les images renvoyées par l’outil read dans la conversation affichée.".into(),
                "Ajouter du texte à la zone de saisie de la conversation affichée. N’envoie jamais de message.".into(),
            ],
            rune_theme_codenomad::catalogue::message("fr", "panelExtensions.warning").unwrap(),
            "Je fais confiance à ce paquet et à son auteur",
            false,
            rune_theme_codenomad::catalogue::message("fr", "panelExtensions.confirm").unwrap(),
            "Annuler",
            false,
            nothing,
            nothing,
            nothing,
        ));
        return out;
    }
    let search = SearchField::boxed(
        layout::hinted_field(&s.query, "Rechercher des extensions")
            .label("Rechercher des extensions")
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(|s: &mut Gallery| &mut s.query),
        "panel-extension-search",
    )
    .field_size(FieldSize::Compact)
    .clear_button(
        !s.query.text.is_empty(),
        "Effacer",
        |s: &mut Gallery, tx| {
            s.query = TextEdit::new("");
            tx.focus("panel-extension-search", tx.focus_visible());
        },
    )
    .build();
    out.push(status_panel::extension_toolbar(
        search,
        "Actualiser",
        false,
        nothing,
        Some(("Installer depuis un ZIP…", false, press())),
    ));
    let removal = (s.mode == "removal").then(|| {
        status_panel::extension_removal(
            "Supprimer cette extension, ses réglages d’activation et les notes qu’elle a gardées de ce profil CodeNomad ?",
            "Confirmer la suppression",
            "Annuler",
            false,
            nothing,
            nothing,
        )
    });
    out.push(status_panel::extension_row(
        "assets",
        "MCP Assets",
        "1.0.0",
        "details",
        None,
        Some(("Supprimer…", false, press())),
        removal,
    ));
    out.push(status_panel::extension_row(
        "design",
        "Design",
        "1.0.0",
        "details",
        Some(("Changer de version…", false, press())),
        Some(("Supprimer…", false, press())),
        None,
    ));
    out.push(status_panel::extension_row(
        "notes",
        "Notes",
        "1.0.0",
        "details",
        Some(("Installer…", false, press())),
        None,
        None,
    ));
    out
}

fn view(s: &Gallery, cx: &mut Cx<Gallery>) -> El {
    layout::render(cx, |_| {
        let t = tokens(layout::dark());
        let rows = vec![
            status_panel::customization_status_parent_row("Statut", true, nothing),
            item("permissions", "Permissions", true, true),
            item("usage", "Utilisation", true, true),
            item("tokens", "Tokens", true, true),
            item("plugins", "Plugins", true, true),
            item("shells", "Shells en arrière-plan", true, true),
            item("mcp", "Serveurs MCP", false, true),
            item("files", "Fichiers", true, false),
            item("missions", "Missions", true, false),
            item("design", "Design", false, false),
        ];
        rune::col()
            .w_full()
            .h_full()
            .fill(t.color("surface-canvas"))
            .child(status_panel::customization_popover(
                "Personnaliser le panneau droit",
                s.width,
                false,
                false,
                rows,
                "Réinitialiser",
                nothing,
                nothing,
                extensions(s),
            ))
    })
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if !args.iter().any(|a| a == "--tree") || !args.iter().any(|a| a == "--snap") {
        std::process::exit(2)
    }
    rune::run(layout::app_spec("Customization popover", init, view));
}
