//! Query parsing and strict parameter admission for Settings › Stats (`service-usage`).

use axum::http::StatusCode as Status;

use crate::{
    Error, error,
    search::query::{number, part},
};

use super::{DAY, MAX_EPOCH_MS, MAX_SPAN_DAYS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StatsScope {
    Service,
    Project,
}

impl StatsScope {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Project => "project",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolMode {
    None,
    Summary,
    Detail,
}

impl ToolMode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Summary => "summary",
            Self::Detail => "detail",
        }
    }
}

pub(super) struct ReadQuery {
    pub from: u64,
    pub to: u64,
    pub zone: String,
    pub restore: bool,
    pub scope: StatsScope,
    pub tools: ToolMode,
    /// True whenever the caller passed explicit `scope` or `tools` filter parameters.
    /// Filtered reads never alter or read the global default period selection or display cache.
    pub filtered: bool,
}

/// fast-querystring as Fastify parses the query: each key's values.
pub(super) fn query(raw: Option<&str>) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for segment in raw.unwrap_or("").split('&').filter(|s| !s.is_empty()) {
        let (key, value) = segment.split_once('=').unwrap_or((segment, ""));
        let (key, value) = (part(key), part(value));
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, values)) => values.push(value),
            None => out.push((key, vec![value])),
        }
    }
    out
}

/// `z.object(shape).strict()` over the parsed query: the single value of each known key.
pub(super) fn strict<'a>(fields: &'a [(String, Vec<String>)], keys: &[&str]) -> Option<Vec<Option<&'a str>>> {
    if fields.iter().any(|(k, v)| !keys.contains(&k.as_str()) || v.len() > 1) {
        return None;
    }
    Some(keys.iter().map(|key| fields.iter().find(|(k, _)| k == key).map(|(_, v)| v[0].as_str())).collect())
}

pub(super) fn timezone(value: Option<&str>) -> Option<String> {
    value.filter(|v| v.chars().count() <= 128 && crate::missions::time_zone::valid(v)).map(str::to_owned)
}

fn is_forbidden_project_key(key: &str) -> bool {
    matches!(
        key,
        "project"
            | "projectID"
            | "projectId"
            | "project_id"
            | "location[project]"
            | "location[projectID]"
            | "location[projectId]"
    )
}

pub(super) fn parse_read_query(raw: Option<&str>) -> Result<ReadQuery, Error> {
    let fields = query(raw);
    if fields.iter().any(|(k, _)| is_forbidden_project_key(k)) {
        return Err(error(Status::FORBIDDEN, "Service usage does not accept a caller-supplied project"));
    }
    let bad = || error(Status::BAD_REQUEST, "Invalid bounded service usage query");
    let v = strict(&fields, &["from", "to", "timezone", "restorePeriod", "scope", "tools"]).ok_or_else(bad)?;
    let int = |text: Option<&str>, min: f64| {
        text.map(number)
            .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= min && *n <= MAX_EPOCH_MS as f64)
            .map(|n| n as u64)
    };
    let from = int(v[0], 0.0).ok_or_else(bad)?;
    let to = int(v[1], 1.0).ok_or_else(bad)?;
    let zone = timezone(v[2]).ok_or_else(bad)?;
    let restore = match v[3] {
        None => false,
        Some("true") => true,
        Some(_) => return Err(bad()),
    };
    let scope = match v[4] {
        None | Some("service") => StatsScope::Service,
        Some("project") => StatsScope::Project,
        Some(_) => return Err(bad()),
    };
    let tools = match v[5] {
        None | Some("none") => ToolMode::None,
        Some("summary") => ToolMode::Summary,
        Some("detail") => ToolMode::Detail,
        Some(_) => return Err(bad()),
    };
    let filtered = v[4].is_some() || v[5].is_some();
    if filtered && restore {
        return Err(bad());
    }
    if to <= from || to - from > MAX_SPAN_DAYS * DAY {
        return Err(bad());
    }
    Ok(ReadQuery { from, to, zone, restore, scope, tools, filtered })
}
