use super::*;
use crate::shared::panic_guard::Lock;
use futures_util::stream::{self, StreamExt};
use std::sync::Weak;

const MAX_LOCATIONS: usize = 32;
const MAX_PAGE: usize = 1024;
const COUNTS: [&str; 5] = ["scanned", "candidates", "judged", "skipped", "prefilterBypassed"];
const MAX_SAFE: u64 = (1 << 53) - 1;

/// Names the daemon connection a continuation was made on.
fn generation(endpoint: &Arc<Endpoint>) -> uuid::Uuid {
    static LAST: Lock<Option<(Weak<Endpoint>, uuid::Uuid)>> = Lock::new(None);
    let mut last = LAST.lock().unwrap();
    let endpoint = Arc::downgrade(endpoint);
    if last.as_ref().is_none_or(|(known, _)| !known.ptr_eq(&endpoint)) {
        *last = Some((endpoint, uuid::Uuid::new_v4()));
    }
    last.as_ref().unwrap().1
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Continuation {
    examined: u64,
    pages: Vec<Page>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    index: usize,
    page: String,
}

pub(super) fn valid_dates(since: Option<&Value>, until: Option<&Value>) -> bool {
    fn date(input: &Value) -> Option<jiff::civil::Date> {
        let input = input.as_str()?;
        let date = jiff::civil::Date::strptime("%Y-%m-%d", input).ok()?;
        (input.len() == 10 && date.strftime("%Y-%m-%d").to_string() == input).then_some(date)
    }
    match (since.map(date), until.map(date)) {
        (Some(None), _) | (_, Some(None)) => false,
        (Some(Some(since)), Some(Some(until))) => since <= until,
        _ => true,
    }
}

pub(super) async fn run(scope: &Scope<'_>, mut input: Value, token: Option<&str>) -> Result<Response, Error> {
    let Some(root) = scope.workspace.location["directory"].as_str() else { return Ok(blocked()) };
    let root = scope.own(root).await;
    if !scope.current() {
        return Ok(blocked());
    }
    let root = root.ok_or_else(location_denied)?;
    let generation = generation(&scope.endpoint);
    let Some(directories) = scope.directories().await else { return Ok(blocked()) };
    let selected = &directories[..directories.len().min(MAX_LOCATIONS)];
    let binding =
        cursor::digest(&json!([scope.workspace.id, scope.workspace.location, directories, generation, input]));
    let prior: Continuation = if let Some(token) = token {
        let invalid = || error(Status::BAD_REQUEST, "Invalid ranked history cursor");
        let prior: Continuation = cursor::open(&binding, token).ok_or_else(invalid)?;
        if prior.examined > MAX_SAFE
            || prior.pages.is_empty()
            || prior.pages.len() > selected.len()
            || prior.pages.iter().any(|page| page.index >= selected.len() || !valid_page(&page.page))
            || prior.pages.iter().map(|page| page.index).collect::<HashSet<_>>().len() != prior.pages.len()
        {
            return Err(invalid());
        }
        prior
    } else {
        Continuation::default()
    };
    let Some(limit) = input["limit"].as_u64() else { return Ok(blocked()) };
    input["limit"] = json!(40);
    let mut capped = selected.len() < directories.len();
    // Capture deletion-fence display watches for BOTH the submitted raw path and the resolved
    // anchor of ALL selected worktrees BEFORE the first RPC (TS `session-history-ranked.ts:62-70`,
    // `worktree-display-identity.ts:9-17`) so deleting a symlinked checkout invalidates the page
    // even if its target remains intact or the target is skipped by a continuation.
    let selected_fences: Vec<Arc<AtomicBool>> = tokio::task::spawn_blocking({
        let app_scope = scope.app.scope.clone();
        let workspace_path = scope.workspace.path.clone();
        let dirs: Vec<String> = selected.to_vec();
        move || {
            let mut watched = Vec::with_capacity(dirs.len() * 2);
            for dir in dirs {
                let raw_path = PathBuf::from(&dir);
                watched.push(display(&raw_path));
                if let Some((_, anchor)) =
                    worktrees::ownership::resolve_media_path(&app_scope, Some(&workspace_path), &dir)
                    && anchor != raw_path
                {
                    watched.push(display(&anchor));
                }
            }
            watched
        }
    })
    .await
    .unwrap_or_default();
    if selected_fences.len() < selected.len() || selected_fences.iter().any(|f| !f.load(Relaxed)) || !scope.current() {
        return Ok(blocked());
    }
    let mut exclusions = Vec::new();
    let mut pages = Vec::new();
    let mut sessions = Vec::new();
    let mut hits = Vec::new();
    let mut seen = HashSet::new();
    let mut initial_contrib_fences: std::collections::HashMap<String, Vec<Arc<AtomicBool>>> =
        std::collections::HashMap::new();
    struct ReadyLocation {
        index: usize,
        owned: Owned,
        project: String,
        token: Option<String>,
    }
    async fn prepare_location(
        scope: &Scope<'_>,
        selected_fences: &[Arc<AtomicBool>],
        index: usize,
        directory: &str,
        page_token: Option<String>,
    ) -> Prepared<ReadyLocation, Result<Response, Error>> {
        if selected_fences.iter().any(|f| !f.load(Relaxed)) {
            return Prepared::Fail(Ok(blocked()));
        }
        let owned = scope.own(directory).await;
        if !scope.current() {
            return Prepared::Fail(Ok(blocked()));
        }
        let Some(owned) = owned else { return Prepared::Fail(Err(location_denied())) };
        let location = match scope.verify_native_location(&owned).await {
            Ok(location) => location,
            Err(Some(err)) => return Prepared::Fail(Err(err)),
            Err(None) => return Prepared::Fail(Ok(blocked())),
        };
        let Some(project) = scope.project(&owned.directory, None, location).await else {
            return Prepared::Fail(Ok(blocked()));
        };
        Prepared::Ready(ReadyLocation { index, owned, project, token: page_token })
    }
    let active: Vec<(usize, &str, Option<String>)> = selected
        .iter()
        .enumerate()
        .filter_map(|(index, directory)| {
            if token.is_some() {
                let page = prior.pages.iter().find(|page| page.index == index)?;
                Some((index, directory.as_str(), Some(page.page.clone())))
            } else {
                Some((index, directory.as_str(), None))
            }
        })
        .collect();
    let prepare_futs: Vec<_> = active
        .into_iter()
        .map(|(index, directory, page_token)| prepare_location(scope, &selected_fences, index, directory, page_token))
        .collect();
    let prepared = stream::iter(prepare_futs).buffered(8).collect().await;
    let (ready, trailing_failure) = split_prepared(prepared);
    let outputs = if ready.is_empty() {
        Vec::new()
    } else {
        let targets = ready
            .iter()
            .map(|item| history::RankedTarget {
                directory: item.owned.directory.clone(),
                project: item.project.clone(),
                token: item.token.clone(),
            })
            .collect();
        let Some(outputs) =
            history::native_ranked_batch(scope.app, &scope.endpoint, &input, targets, scope.deadline).await
        else {
            return Ok(blocked());
        };
        outputs
    };
    if selected_fences.iter().any(|f| !f.load(Relaxed)) || !scope.current() {
        return Ok(blocked());
    }
    async fn check_owned(scope: &Scope<'_>, owned: &Owned, output: &Value) -> bool {
        if output["status"] == "ranked" { scope.owned_current(owned).await } else { true }
    }
    let owned_futs: Vec<_> =
        ready.iter().zip(outputs.iter()).map(|(item, output)| check_owned(scope, &item.owned, output)).collect();
    let still_owned: Vec<bool> = stream::iter(owned_futs).buffered(8).collect().await;
    if selected_fences.iter().any(|f| !f.load(Relaxed)) || !scope.current() {
        return Ok(blocked());
    }
    for ((item, output), is_owned) in ready.into_iter().zip(outputs).zip(still_owned) {
        let index = item.index;
        if !contracts::valid(contracts::get("ranked", true), &output) {
            return Ok(blocked());
        }
        if output["status"] != "ranked" {
            if selected_fences.iter().any(|f| !f.load(Relaxed)) || !scope.owned_current(&root).await {
                return Ok(blocked());
            }
            return Ok(Json(output).into_response());
        }
        if !is_owned {
            return Ok(blocked());
        }
        let owners = list(&output["sessions"]);
        let found = list(&output["hits"]);
        if !valid_counts(&output, owners, found) {
            return Ok(blocked());
        }
        if let Some(page) = output["cursor"].as_str() {
            if !valid_page(page) {
                return Ok(blocked());
            }
            pages.push(Page { index, page: page.into() });
        }
        let Some((approved, contrib_fences)) = scope.filter(owners, None).await else { return Ok(blocked()) };
        if owners.len() != approved.len() {
            add_exclusion(&mut exclusions, "foreign_directory");
        }
        let ids: HashSet<_> = approved.iter().filter_map(|owner| owner["sessionID"].as_str()).collect();
        // Retain the initial deletion fence flags captured for each approved contributor's
        // own directory (TS `session-history-ranked.ts:107-109, 127-139`) so a delete+recreate
        // between first and final filtering is still caught for surviving contributors without
        // letting a contributor dropped by `worktree.updated` block the page.
        let fences_by_dir: Vec<(&str, &[Arc<AtomicBool>])> =
            contrib_fences.iter().map(|owned| (owned.directory.as_str(), owned.fences.as_slice())).collect();
        record_initial_contrib_fences(&mut initial_contrib_fences, &approved, &fences_by_dir);
        for (rank, hit) in found.iter().enumerate() {
            if hit["sessionID"].as_str().is_some_and(|id| ids.contains(id)) {
                hits.push((rank, index, hit.clone()));
            }
        }
        for owner in approved {
            if !seen.insert(owner["sessionID"].clone()) {
                return Ok(blocked());
            }
            sessions.push(owner.clone());
        }
        for reason in list(&output["exclusions"]).iter().filter_map(Value::as_str) {
            add_exclusion(&mut exclusions, reason);
        }
        capped |= output["capped"] == true;
    }
    if let Some(failure) = trailing_failure {
        return failure;
    }
    // Match TS `session-history-ranked.ts:127-139`: revalidate only surviving approved
    // contributors (`final_fences`) plus their initial deletion fence flags so a contributor
    // dropped by `worktree.updated` adds `foreign_directory` instead of blocking the page while
    // a deleted-and-recreated surviving contributor still blocks publication.
    let Some((approved, final_fences)) = scope.filter(&sessions, None).await else { return Ok(blocked()) };
    let surviving_ids: HashSet<_> = approved.iter().filter_map(|owner| owner["sessionID"].as_str()).collect();
    let initial_surviving_fences: Vec<Arc<AtomicBool>> = surviving_ids
        .iter()
        .filter_map(|sid| initial_contrib_fences.get(*sid))
        .flat_map(|flags| flags.iter().cloned())
        .collect();
    let fences = final_fences;
    if approved.len() != sessions.len() {
        add_exclusion(&mut exclusions, "foreign_directory");
    }
    if selected_fences.iter().any(|f| !f.load(Relaxed))
        || initial_surviving_fences.iter().any(|f| !f.load(Relaxed))
        || !scope.owned_current(&root).await
    {
        return Ok(blocked());
    }
    for fence in &fences {
        if !scope.owned_current(fence).await {
            return Ok(blocked());
        }
    }
    // Re-check ALL selected, initial surviving, and final contributor deletion fences
    // synchronously AFTER the final async revalidation (TS `session-history-ranked.ts:127-139`)
    // so a deletion during a later check cannot slip past publication.
    if selected_fences.iter().any(|f| !f.load(Relaxed))
        || initial_surviving_fences.iter().any(|f| !f.load(Relaxed))
        || fences.iter().any(|owned| owned.fences.iter().any(|f| !f.load(Relaxed)))
        || !scope.current()
    {
        return Ok(blocked());
    }
    let ids: HashSet<_> = approved.iter().filter_map(|owner| owner["sessionID"].as_str()).collect();
    hits.sort_by_key(|&(rank, index, _)| (rank, index));
    let mut displayed = HashSet::new();
    let (first, rest): (Vec<_>, Vec<_>) = hits
        .into_iter()
        .map(|(_, _, hit)| hit)
        .filter(|hit| hit["sessionID"].as_str().is_some_and(|id| ids.contains(id)))
        .partition(|hit| displayed.insert(hit["sessionID"].clone()));
    let mut output = json!({ "version":1, "status":"ranked", "capped":capped, "exclusions":exclusions,
        "matchedSessions":approved.iter().filter(|owner| positive(owner, "matchedMessages")).count(),
        "examinedBefore":prior.examined, "cursor":null, "hits":first.into_iter().chain(rest).take(limit as usize).collect::<Vec<_>>() });
    for key in COUNTS {
        let Some(count) = sum(&approved, key).filter(|&count| count <= MAX_SAFE) else { return Ok(blocked()) };
        output[key] = json!(count);
    }
    if !pages.is_empty() {
        let examined = prior.examined + output["scanned"].as_u64().unwrap();
        let Some(token) =
            cursor::seal(&binding, &Continuation { examined, pages }).filter(|token| token.len() <= 32768)
        else {
            return Ok(blocked());
        };
        if examined > MAX_SAFE {
            return Ok(blocked());
        }
        output["cursor"] = json!(token);
    }
    Ok(Json(output).into_response())
}

fn valid_page(page: &str) -> bool {
    !page.is_empty() && page.encode_utf16().count() <= MAX_PAGE
}
fn positive(owner: &Value, key: &str) -> bool {
    owner[key].as_u64().is_some_and(|value| value > 0)
}
fn add_exclusion(exclusions: &mut Vec<String>, reason: &str) {
    if !exclusions.iter().any(|value| value == reason) {
        exclusions.push(reason.into());
    }
}

fn valid_counts(output: &Value, owners: &[Value], hits: &[Value]) -> bool {
    let mut by_id = BTreeMap::new();
    for owner in owners {
        let [Some(matched), Some(judged), Some(candidates), Some(scanned)] =
            ["matchedMessages", "judged", "candidates", "scanned"].map(|key| owner[key].as_u64())
        else {
            return false;
        };
        if matched > judged || judged > candidates || candidates > scanned {
            return false;
        }
        if by_id.insert(owner["sessionID"].as_str(), matched).is_some() {
            return false;
        }
    }
    let matched_sessions = by_id.values().filter(|&&count| count > 0).count() as u64;
    if output["matchedSessions"].as_u64() != Some(matched_sessions) {
        return false;
    }
    let owners: Vec<_> = owners.iter().collect();
    if COUNTS.iter().any(|key| output[*key].as_u64() != sum(&owners, key)) {
        return false;
    }
    let mut messages = HashSet::new();
    for hit in hits {
        let id = hit["sessionID"].as_str();
        let Some(left) = by_id.get_mut(&id) else { return false };
        if *left == 0 || !messages.insert((id, hit["messageID"].as_str())) {
            return false;
        }
        *left -= 1;
    }
    true
}

fn record_initial_contrib_fences(
    target: &mut std::collections::HashMap<String, Vec<Arc<AtomicBool>>>,
    approved: &[&Value],
    contrib_fences: &[(&str, &[Arc<AtomicBool>])],
) {
    let by_dir: std::collections::HashMap<&str, &[Arc<AtomicBool>]> = contrib_fences.iter().copied().collect();
    for owner in approved {
        if let (Some(sid), Some(dir)) = (owner["sessionID"].as_str(), owner["directory"].as_str())
            && let Some(dir_fences) = by_dir.get(dir)
        {
            target.entry(sid.to_owned()).or_default().extend(dir_fences.iter().cloned());
        }
    }
}

enum Prepared<T, F> {
    Ready(T),
    Fail(F),
}

fn split_prepared<T, F>(prepared: Vec<Prepared<T, F>>) -> (Vec<T>, Option<F>) {
    let mut ready = Vec::with_capacity(prepared.len());
    for item in prepared {
        match item {
            Prepared::Ready(value) => ready.push(value),
            Prepared::Fail(failure) => return (ready, Some(failure)),
        }
    }
    (ready, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_prepared_keeps_prior_ready_locations_before_first_failure() {
        let (ready, failure) = split_prepared(vec![
            Prepared::Ready(0),
            Prepared::Ready(1),
            Prepared::Fail("denied"),
            Prepared::Ready(3),
            Prepared::Fail("blocked"),
        ]);
        assert_eq!(ready, vec![0, 1]);
        assert_eq!(failure, Some("denied"));

        let (ready, failure) = split_prepared::<usize, &str>(vec![Prepared::Ready(0), Prepared::Ready(2)]);
        assert_eq!(ready, vec![0, 2]);
        assert_eq!(failure, None);

        let (ready, failure) = split_prepared(vec![Prepared::Fail("first"), Prepared::Ready(1)]);
        assert!(ready.is_empty());
        assert_eq!(failure, Some("first"));
    }

    #[test]
    fn initial_contrib_fences_scope_each_session_to_its_own_directory() {
        let w1_live = Arc::new(AtomicBool::new(true));
        let w2_live = Arc::new(AtomicBool::new(true));
        let s1 = json!({"sessionID": "ses_1", "directory": "/work/w1"});
        let s2 = json!({"sessionID": "ses_2", "directory": "/work/w2"});
        let approved = vec![&s1, &s2];
        let w1_fences = [w1_live.clone()];
        let w2_fences = [w2_live.clone()];
        let contrib = [("/work/w1", w1_fences.as_slice()), ("/work/w2", w2_fences.as_slice())];

        let mut recorded = std::collections::HashMap::new();
        record_initial_contrib_fences(&mut recorded, &approved, &contrib);

        // Tripping W2's deletion fence must not taint S1's surviving fences.
        w2_live.store(false, Relaxed);
        assert!(
            recorded.get("ses_1").unwrap().iter().all(|f| f.load(Relaxed)),
            "tripping W2 fence must not trip S1 (in W1)"
        );
        assert!(
            recorded.get("ses_2").unwrap().iter().any(|f| !f.load(Relaxed)),
            "tripping W2 fence must trip S2 (in W2)"
        );

        // Tripping W1's deletion fence must still catch S1.
        w1_live.store(false, Relaxed);
        assert!(recorded.get("ses_1").unwrap().iter().any(|f| !f.load(Relaxed)));
    }
}
