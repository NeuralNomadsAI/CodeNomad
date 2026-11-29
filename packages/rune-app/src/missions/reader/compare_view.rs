//! Compare mission verdict & criterion scores report renderer,
//! matching `packages/ui/src/components/mission-comparison-report.tsx`.
use super::{sections::local_section, view::Scoped};
use crate::{
    missions::{directory::Panel, task_rows::role_label},
    strings::t,
};
use codenomad_client::missions::{CompareArtifact, Profiles, compare_model_names};
use rune::El;
use rune_theme_codenomad::{Space, layout::Layout, missions as mtheme};

pub(super) fn render_compare_artifact<S: 'static>(
    panel: &Panel,
    scoped: &Scoped<S>,
    section_id: &str,
    artifact: &CompareArtifact,
    profiles: Option<&Profiles>,
) -> El {
    let fallback_a = role_label("model-a");
    let fallback_b = role_label("model-b");
    let models = compare_model_names(profiles, &fallback_a, &fallback_b);
    let verdict_card = mtheme::compare_verdict_card(
        t("missions.compare.verdict"),
        t(artifact.verdict.label_key()),
        &models[0],
        &models[1],
    )
    .key(format!("mission-compare-verdict-{section_id}"));
    let criteria_md = artifact.criteria_markdown();
    let criteria = local_section(
        panel,
        scoped,
        &format!("compare-criteria-{section_id}"),
        "missions.compare.criteria",
        &criteria_md,
        false,
        true,
    );
    mtheme::column()
        .separate(Space::Sm)
        .key(format!("mission-compare-report-{section_id}"))
        .child(verdict_card)
        .child(criteria)
}
