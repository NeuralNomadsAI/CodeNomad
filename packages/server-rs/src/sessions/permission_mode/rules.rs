use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    action: String,
    resource: String,
    effect: Effect,
}

impl Rule {
    pub(super) fn allow(action: &str) -> Self {
        Self { action: action.into(), resource: "*".into(), effect: Effect::Allow }
    }

    pub(super) fn is_allow(&self, action: &str) -> bool {
        self.effect == Effect::Allow && self.action == action && self.resource == "*"
    }

    pub(super) fn deny(&self) -> bool {
        self.effect == Effect::Deny
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Effect {
    Allow,
    Ask,
    Deny,
}

pub(super) fn parse(value: &Value) -> Result<Vec<Rule>, ()> {
    if value.is_null() { Ok(vec![]) } else { Vec::<Rule>::deserialize(value).map_err(|_| ()) }
}

pub(super) fn start() -> Vec<Rule> {
    ["edit", "shell"].map(|action| Rule { action: action.into(), resource: "*".into(), effect: Effect::Ask }).into()
}

fn is_start_pair(window: &[Rule]) -> bool {
    matches!(
        window,
        [
            Rule { action: a0, resource: r0, effect: Effect::Ask },
            Rule { action: a1, resource: r1, effect: Effect::Ask },
        ] if a0 == "edit" && r0 == "*" && a1 == "shell" && r1 == "*"
    )
}

pub(super) fn starts_with_default(rules: &[Rule]) -> bool {
    rules.get(..2).is_some_and(is_start_pair)
}

pub(super) fn contains_default(rules: &[Rule]) -> bool {
    rules.windows(2).any(is_start_pair)
}

pub(super) fn config(entries: &Value) -> Result<Vec<Rule>, ()> {
    let mut block = start();
    for entry in entries.as_array().ok_or(())? {
        match entry["type"].as_str() {
            Some("document") if entry["info"].is_object() => {
                project(&mut block, &parse(&entry["info"]["permissions"])?, cfg!(windows), true)?;
            }
            Some("directory") => {}
            _ => return Err(()),
        }
    }
    Ok(block)
}

fn matches_char(pc: char, tc: char, ignore_case: bool) -> bool {
    let pc = if pc == '\\' { '/' } else { pc };
    if ignore_case { pc.to_ascii_lowercase() == tc } else { pc == tc }
}

fn wildcard_match(pattern: &str, text: &str, ignore_case: bool) -> bool {
    let mut p = pattern.chars();
    let mut t = text.chars();
    let mut star: Option<(std::str::Chars<'_>, std::str::Chars<'_>)> = None;
    loop {
        match (p.clone().next(), t.clone().next()) {
            (Some('*'), _) => {
                p.next();
                star = Some((p.clone(), t.clone()));
            }
            (Some('?'), Some(_)) => {
                p.next();
                t.next();
            }
            (Some(pc), Some(tc)) if matches_char(pc, tc, ignore_case) => {
                p.next();
                t.next();
            }
            (None, None) => return true,
            _ => {
                let Some((sp, mut st)) = star.clone() else {
                    return false;
                };
                if st.next().is_none() {
                    return false;
                }
                p = sp;
                t = st.clone();
                star = Some((p.clone(), st));
            }
        }
    }
}

pub(super) fn project(block: &mut Vec<Rule>, rules: &[Rule], ignore_case: bool, from_config: bool) -> Result<(), ()> {
    for rule in rules {
        // `"edit"` and `"shell"` contain no spaces, so an optional trailing `(?: .*)?`
        // from a `" *"` suffix can only match empty.
        let pattern = rule.action.strip_suffix(" *").unwrap_or(&rule.action);
        for action in ["edit", "shell"] {
            if !wildcard_match(pattern, action, ignore_case) {
                continue;
            }
            // Only the native config loader expands these resources.
            if from_config
                && rule.action == "edit"
                && action == "edit"
                && (rule.resource == "~"
                    || rule.resource.starts_with("~/")
                    || rule.resource == "$HOME"
                    || rule.resource.strip_prefix("$HOME").is_some_and(|tail| tail.starts_with(['/', '\\'])))
            {
                return Err(());
            }
            block.push(Rule {
                action: action.into(),
                resource: rule.resource.clone(),
                effect: if rule.effect == Effect::Allow { Effect::Ask } else { rule.effect },
            });
        }
    }
    Ok(())
}

pub(super) fn positions<'a>(rules: &'a [Rule], block: &'a [Rule]) -> impl Iterator<Item = usize> + 'a {
    rules.windows(block.len()).enumerate().filter_map(move |(i, candidate)| (candidate == block).then_some(i))
}

/// Active and pending revisions can be prefixes of one another at a single position.
pub(super) fn span(
    rules: &[Rule],
    active: Option<&[Rule]>,
    pending: Option<&[Rule]>,
) -> Result<Option<(usize, usize)>, ()> {
    let mut span: Option<(usize, usize)> = None;
    for block in [active, pending].into_iter().flatten() {
        for pos in positions(rules, block) {
            if span.is_some_and(|(index, _)| index != pos) {
                return Err(());
            }
            span = Some((pos, span.map_or(block.len(), |(_, len)| len.max(block.len()))));
        }
    }
    Ok(span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn project_order_wildcards_and_effects_without_altering_other_actions() {
        let docs = json!([
            {"type":"directory"},
            {"type":"document","info":{"permissions":[
                {"action":"*","resource":"all","effect":"allow"},
                {"action":"edit *","resource":"src/**","effect":"deny"},
                {"action":"read","resource":"*","effect":"deny"},
                {"action":"sh?ll","resource":"literal","effect":"ask"},
                {"action":"[shell]","resource":"ignored","effect":"deny"}
            ]}},
            {"type":"document","info":{"permissions":[{"action":"edit","resource":"src/specific","effect":"ask"}]}}
        ]);
        assert_eq!(
            serde_json::to_value(config(&docs).unwrap()).unwrap(),
            json!([
                {"action":"edit","resource":"*","effect":"ask"}, {"action":"shell","resource":"*","effect":"ask"},
                {"action":"edit","resource":"all","effect":"ask"}, {"action":"shell","resource":"all","effect":"ask"},
                {"action":"edit","resource":"src/**","effect":"deny"},
                {"action":"shell","resource":"literal","effect":"ask"},
                {"action":"edit","resource":"src/specific","effect":"ask"}
            ])
        );
        assert!(
            config(&json!([{"type":"document","info":{"permissions":[
            {"action":"edit","resource":"$HOME\\private","effect":"deny"}]}}]))
            .is_err()
        );
        assert!(config(&json!({})).is_err());
        let mut block = vec![];
        let upper = parse(&json!([{"action":"EDIT","resource":"*","effect":"deny"}])).unwrap();
        project(&mut block, &upper, false, true).unwrap();
        assert!(block.is_empty());
        project(&mut block, &upper, true, true).unwrap();
        assert_eq!(block[0].action, "edit");
    }

    #[test]
    fn wildcard_matcher_and_default_helpers_preserve_parity() {
        let matches = |raw: &str, text: &str, ignore_case: bool| {
            let pattern = raw.strip_suffix(" *").unwrap_or(raw);
            wildcard_match(pattern, text, ignore_case)
        };
        for pattern in ["*", "**", "edit *", "sh*l", "e*i*t", "edit*"] {
            let target = if pattern.starts_with("sh") { "shell" } else { "edit" };
            assert!(matches(pattern, target, false), "expected {pattern} to match {target}");
        }
        for (pattern, target, ignore_case, expected) in [
            ("* *", "edit", false, true),
            (" *", "edit", false, false),
            ("edit * *", "edit", false, false),
            ("SH*L", "shell", false, false),
            ("SH*L", "shell", true, true),
            ("e*i*x", "edit", false, false),
            ("edit?", "edit", false, false),
            ("e.it", "edit", false, false),
            ("[shell]", "shell", false, false),
            ("^edit$", "edit", false, false),
            ("ed(i)t", "edit", false, false),
            ("e\\dit", "edit", false, false),
            ("e\\dit", "e/dit", false, true),
            ("edit\\ *", "edit", false, false),
            ("edit\\ *", "edit/", false, true),
            ("", "edit", false, false),
            ("", "", false, true),
        ] {
            assert_eq!(matches(pattern, target, ignore_case), expected, "{pattern:?} vs {target:?} ({ignore_case})");
        }

        let base = start();
        assert!(starts_with_default(&base));
        assert!(contains_default(&base));
        assert!(!starts_with_default(&[]));
        assert!(!contains_default(&[]));

        let mut prefixed = vec![Rule::allow("read")];
        prefixed.extend(base.clone());
        assert!(!starts_with_default(&prefixed));
        assert!(contains_default(&prefixed));

        let mut reversed = base.clone();
        reversed.reverse();
        assert!(!starts_with_default(&reversed));
        assert!(!contains_default(&reversed));

        let mut denied = base;
        denied[0].effect = Effect::Deny;
        assert!(!starts_with_default(&denied));
        assert!(!contains_default(&denied));

        assert!(Rule::allow("x").is_allow("x"));
        assert!(!Rule::allow("x").is_allow("y"));
        assert!(!Rule { action: "x".into(), resource: "sub".into(), effect: Effect::Allow }.is_allow("x"));
        assert!(!Rule { action: "x".into(), resource: "*".into(), effect: Effect::Ask }.is_allow("x"));
        assert!(!Rule { action: "x".into(), resource: "*".into(), effect: Effect::Deny }.is_allow("x"));

        assert!(parse(&Value::Null).unwrap().is_empty());
        assert!(parse(&json!([{"action":"edit","resource":"*","effect":"ask","extra":true}])).is_err());
    }
}
