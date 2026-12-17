use std::collections::HashSet;

pub(super) fn assignment(prompt: &str, mission: &str) -> Option<String> {
    let mut lines = prompt
        .lines()
        .skip_while(|line| *line != "# CodeNomad Mission Assignment");
    lines.next()?;
    if lines.next()? != "" {
        return None;
    }
    let actor = lines.next()?;
    if ![
        "native task actor",
        "visible independent root-session actor",
    ]
    .iter()
    .any(|kind| {
        actor
            .strip_prefix(&format!("You are a {kind} in mission "))
            .and_then(|s| s.strip_suffix('.'))
            == Some(mission)
    }) || lines.next()? != ""
        || !lines.next()?.starts_with("Playbook: ")
        || !lines.next()?.starts_with("Role: ")
    {
        return None;
    }
    let key = lines.next()?.strip_prefix("Task key: ")?;
    lines
        .next()?
        .starts_with("Blocked by: ")
        .then(|| key.to_owned())
}

pub(super) fn short_assignment(
    prompt: &str,
    mission: &str,
    keys: &HashSet<&str>,
) -> Option<String> {
    let line = prompt.trim_start().lines().next()?;
    let declared = line.strip_prefix("New ").unwrap_or(line);
    let declared = declared
        .strip_prefix("Declared ")
        .or_else(|| declared.strip_prefix("declared "));
    let line = declared.unwrap_or(line);
    let relation = line
        .strip_prefix("Mission ")
        .or_else(|| line.strip_prefix("mission "));
    if let Some(task) = relation
        .and_then(|relation| relation.strip_prefix(mission))
        .and_then(|tail| tail.strip_prefix(" task "))
    {
        let token = task
            .split(|c: char| c.is_whitespace() || ",;:)".contains(c))
            .next()?
            .trim_end_matches('.');
        return keys.contains(token).then(|| token.to_owned());
    }
    let declared = declared?;
    let rest = declared
        .strip_prefix("mission ")
        .unwrap_or(declared)
        .strip_prefix("task ")?;
    declared_task(rest, mission, keys)
}

fn declared_task(rest: &str, mission: &str, keys: &HashSet<&str>) -> Option<String> {
    let (key, suffix) = rest.split_once(' ')?;
    (keys.contains(key)
        && (suffix.starts_with(&format!("({mission})"))
            || suffix.strip_prefix("mission ").is_some_and(|s| {
                s.split(|c: char| c.is_whitespace() || ".,;:)".contains(c))
                    .next()
                    == Some(mission)
            })))
    .then(|| key.to_owned())
}
