//! The chronological history read: one directory per page, with its own continuation.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueryCursor {
    index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<String>,
    binding: String,
}

impl QueryCursor {
    fn for_query(workspace: uuid::Uuid, input: &Value, directories: &[String], token: Option<&str>) -> Option<Self> {
        let binding = cursor::digest(&json!([
            workspace,
            input["sessionID"],
            input["query"],
            input["includeTechnical"],
            input["purpose"],
            directories
        ]));
        let Some(token) = token else { return Some(Self { index: 0, page: None, binding }) };
        let cursor: Self = cursor::decode(token)?;
        if cursor.binding != binding
            || cursor.index >= directories.len()
            || cursor.page.as_ref().is_some_and(|page| page.encode_utf16().count() > 4096)
        {
            return None;
        }
        Some(cursor)
    }

    fn next(mut self, page: Option<&str>, directory_count: usize) -> Option<Value> {
        self.page = page.filter(|page| !page.is_empty()).map(str::to_owned);
        if self.page.is_none() {
            self.index += 1;
            if self.index == directory_count {
                return Some(Value::Null);
            }
        }
        let token = Value::String(cursor::encode(&self)?);
        contracts::valid(&contracts::get("query", false)["properties"]["cursor"], &token).then_some(token)
    }
}

pub(super) async fn query(scope: &Scope<'_>, mut input: Value, token: Option<&str>) -> Result<Response, Error> {
    let session = input["sessionID"].as_str().map(str::to_owned);
    let source = if let Some(session) = &session {
        let left = scope.remaining();
        if left.is_zero() {
            return Ok(blocked());
        }
        let Ok(record) = crate::opencode::session_record_opaque_at(
            scope.app,
            &scope.endpoint,
            session,
            left,
            true,
            16 * 1024 * 1024,
        )
        .await
        else {
            return Ok(blocked());
        };
        if record["location"].get("workspaceID").is_some() {
            return Err(error(Status::FORBIDDEN, "Session does not belong to workspace"));
        }
        let Some(directory) = record["location"]["directory"].as_str() else { return Ok(blocked()) };
        let owned = scope.own(directory).await;
        if !scope.current() {
            return Ok(blocked());
        }
        if owned.is_none() {
            return Err(error(Status::FORBIDDEN, "Session does not belong to workspace"));
        }
        Some(record)
    } else {
        None
    };
    let directories = if let Some(record) = &source {
        vec![record["location"]["directory"].as_str().unwrap_or_default().to_owned()]
    } else {
        let Some(directories) = scope.directories().await else { return Ok(blocked()) };
        directories
    };
    let cursor = QueryCursor::for_query(scope.workspace.id, &input, &directories, token)
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid history cursor"))?;
    let directory =
        directories.get(cursor.index).ok_or_else(|| error(Status::NOT_FOUND, "History location not found"))?;
    let owned = scope.own(directory).await;
    if !scope.current() {
        return Ok(blocked());
    }
    let owned = owned.ok_or_else(location_denied)?;
    let location = if source.is_some() {
        None
    } else {
        match scope.verify_native_location(directory).await {
            Ok(location) => location,
            Err(Some(err)) => return Err(err),
            Err(None) => return Ok(blocked()),
        }
    };
    if let Some(page) = &cursor.page {
        input["cursor"] = json!(page);
    }
    let Some(Call::Result(mut output)) =
        scope.call(&owned, "history", &input, session.as_deref().zip(source.as_ref()), &[], location).await
    else {
        return Ok(blocked());
    };
    if output["status"] != "page" {
        return Ok(Json(output).into_response());
    }
    let owners = output.as_object_mut().and_then(|out| out.remove("sessions")).unwrap_or_default();
    let Some((approved, contributor_fences)) = scope.filter(list(&owners), session.as_deref()).await else {
        return Ok(blocked());
    };
    if !scope.owned_current(&owned).await {
        return Ok(blocked());
    }
    for fence in &contributor_fences {
        if !scope.owned_current(fence).await {
            return Ok(blocked());
        }
    }
    let ids: HashSet<_> = approved.iter().filter_map(|owner| owner["sessionID"].as_str()).collect();
    let Some(next) = cursor.next(output["cursor"].as_str(), directories.len()) else { return Ok(blocked()) };
    for key in ["scanned", "tools", "reasoning", "skipped"] {
        let Some(count) = sum(&approved, key) else { return Ok(blocked()) };
        output[key] = json!(count);
    }
    output["hits"] = json!(
        list(&output["hits"])
            .iter()
            .filter(|hit| hit["sessionID"].as_str().is_some_and(|id| ids.contains(id)))
            .collect::<Vec<_>>()
    );
    if !session.as_deref().is_some_and(|session| ids.contains(session)) {
        output["candidates"] = json!([]);
    }
    output["cursor"] = next;
    Ok(Json(output).into_response())
}
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn literal_continuation_fits_the_next_query_for_multibyte_directories() {
        // history-store.ts emits base64url JSON with two positions and a SHA-256 binding.
        let page = cursor::encode(&json!({"after": 1, "through": 33, "binding": "a".repeat(64)})).unwrap();
        let schema = contracts::get("query", false);
        let input = json!({"sessionID":"ses_1","query":"needle","includeTechnical":true,"purpose":"search"});
        for letter in ["a", "界"] {
            let root = if cfg!(windows) { "C:/repo" } else { "/repo" };
            let directory = format!("{root}{}", format!("/{}", letter.repeat(75)).repeat(14));
            let owner = json!({"sessionID":"ses_1","directory":directory,
                "scanned":32,"tools":0,"reasoning":0,"skipped":0});
            let native = json!({"status":"page","scanned":32,"tools":0,"reasoning":0,"skipped":0,
                "sessions":[owner],"hits":[],"candidates":[],"cursor":page});
            assert!(contracts::valid(contracts::get("query", true), &native));
            let directories = [directory];
            let cursor = QueryCursor::for_query(Uuid::nil(), &input, &directories, None).unwrap();
            let mut next = input.clone();
            next["cursor"] = cursor.next(native["cursor"].as_str(), directories.len()).unwrap();
            assert!(contracts::valid(schema, &next), "broker cursor rejected on the next query");
            let resumed = QueryCursor::for_query(Uuid::nil(), &input, &directories, next["cursor"].as_str()).unwrap();
            assert_eq!(resumed.index, 0);
            assert_eq!(resumed.page.as_deref(), Some(page.as_str()));
        }
    }

    #[test]
    fn literal_continuation_advances_only_within_the_bound_inventory() {
        let input = json!({"query":"needle","includeTechnical":true,"purpose":"search"});
        let directories = ["a".to_owned(), "b".to_owned()];
        let start = QueryCursor::for_query(Uuid::nil(), &input, &directories, None).unwrap();
        let token = start.next(None, directories.len()).unwrap();
        let resumed = QueryCursor::for_query(Uuid::nil(), &input, &directories, token.as_str()).unwrap();
        assert_eq!(resumed.index, 1);
        assert!(resumed.page.is_none());
        let reordered = [directories[1].clone(), directories[0].clone()];
        assert!(QueryCursor::for_query(Uuid::nil(), &input, &reordered, token.as_str()).is_none());
        let invalid = cursor::encode(&json!({"index":directories.len(),"binding":resumed.binding})).unwrap();
        assert!(QueryCursor::for_query(Uuid::nil(), &input, &directories, Some(&invalid)).is_none());
        assert_eq!(resumed.next(None, directories.len()), Some(Value::Null));
    }

    #[test]
    fn literal_continuation_rejects_an_oversized_envelope_instead_of_ending_the_scan() {
        let schema = contracts::get("query", false);
        let page = "a".repeat(4096);
        assert!(contracts::valid(schema, &json!({"cursor":page})));
        assert!(!contracts::valid(schema, &json!({"cursor":"a".repeat(4097)})));
        let cursor = QueryCursor::for_query(Uuid::nil(), &json!({}), &["a".into()], None).unwrap();
        assert!(cursor.next(Some(&page), 1).is_none());
    }
}
