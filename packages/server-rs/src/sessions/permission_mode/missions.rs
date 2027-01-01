//! The conversations the Missions plugin made for its coordinators, once this server runs their Mission.
use super::{Arc, Endpoint, Error, ProofReadBudget, Rule, Target, opencode, rules, session_lock};
use crate::App;

/// The plugin allowed it in its own conversations only, next to Code Mode.
const MARK: &str = "codenomad_mission_tick";

/// Allows the tools of the server where the plugin allowed its own: nobody may be there to answer. Conversations of
/// the user keep their rules.
pub(crate) async fn allow_mission_tools(
    app: &App,
    endpoint: &Arc<Endpoint>,
    id: &str,
    actions: &[String],
) -> Result<(), Error> {
    let _lock = session_lock(id).await;
    let session = opencode::session_record_at(app, endpoint, id).await?;
    let Ok(original) = rules::parse(&session["permissions"]) else { return Ok(()) };
    let Some(mark) = original.iter().position(|rule| rule.is_allow(MARK)) else { return Ok(()) };
    let missing: Vec<Rule> = actions
        .iter()
        .filter(|action| !original.iter().any(|rule| rule.is_allow(action)))
        .map(|action| Rule::allow(action))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    // Rules the user added after those of the plugin still decide.
    let updated = [&original[..=mark], &missing, &original[mark + 1..]].concat();
    let budget = ProofReadBudget::new();
    let target = Target { app, endpoint, session: &session, authority: &|| true, budget: &budget, dispatched: None };
    target.replace(&original, &updated, || Ok(())).await
}
