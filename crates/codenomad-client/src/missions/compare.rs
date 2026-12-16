//! Compare mission structured report parser and Markdown formatter,
//! matching `packages/server/src/missions/compare-artifact.ts` and
//! `packages/ui/src/components/mission-comparison-report.tsx`.
use super::Profiles;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CompareVerdict {
    A,
    B,
    Equivalent,
    Inconclusive,
}

impl CompareVerdict {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::A => "missions.compare.verdict.a",
            Self::B => "missions.compare.verdict.b",
            Self::Equivalent => "missions.compare.verdict.equivalent",
            Self::Inconclusive => "missions.compare.verdict.inconclusive",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum CompareEvidence {
    Native {
        #[serde(rename = "sessionID")]
        session_id: String,
        #[serde(rename = "messageID")]
        message_id: String,
        #[serde(rename = "partID")]
        part_id: String,
    },
    File {
        path: String,
        sha256: String,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CompareResult {
    pub criterion: String,
    pub a: f64,
    pub b: f64,
    pub observation: String,
    pub evidence: Vec<CompareEvidence>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompareArtifact {
    pub version: u8,
    pub kind: String,
    pub run_refs: [String; 2],
    pub verdict: CompareVerdict,
    pub results: Vec<CompareResult>,
}

impl CompareArtifact {
    pub fn parse(value: &Value) -> Option<Self> {
        let parsed: Self = serde_json::from_value(value.clone()).ok()?;
        if parsed.version != 1
            || parsed.kind != "comparison"
            || parsed.results.is_empty()
            || parsed.results.len() > 32
        {
            return None;
        }
        for item in &parsed.results {
            if item.criterion.is_empty()
                || item.observation.is_empty()
                || !item.a.is_finite()
                || !item.b.is_finite()
                || !(0.0..=10.0).contains(&item.a)
                || !(0.0..=10.0).contains(&item.b)
                || item.evidence.is_empty()
                || item.evidence.len() > 32
            {
                return None;
            }
        }
        Some(parsed)
    }

    /// Formats the criterion scores table and evidence list matching `comparisonText()`.
    pub fn criteria_markdown(&self) -> String {
        let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
        let mut out = String::from("| | A | B |\n|---|---|---|\n");
        for item in &self.results {
            out.push_str(&format!(
                "| {} | {} | {} |\n",
                cell(&item.criterion),
                format_score(item.a),
                format_score(item.b)
            ));
        }
        for item in &self.results {
            out.push_str(&format!("\n{}: {}\n\n", item.criterion, item.observation));
            for ev in &item.evidence {
                let label = match ev {
                    CompareEvidence::File { path, .. } => path.clone(),
                    CompareEvidence::Native {
                        message_id,
                        part_id,
                        ..
                    } => format!(
                        "{}/{}",
                        truncate_chars(message_id, 20),
                        truncate_chars(part_id, 20)
                    ),
                };
                out.push_str("- ");
                out.push_str(&escape_md(&label));
                out.push('\n');
            }
        }
        out
    }
}

pub fn compare_model_names(
    profiles: Option<&Profiles>,
    fallback_a: &str,
    fallback_b: &str,
) -> [String; 2] {
    let name_for = |role: &str, fallback: &str| {
        profiles
            .and_then(|p| p.roles.as_ref())
            .and_then(|r| r.get(role))
            .and_then(|p| p.model.as_ref())
            .map(|m| match &m.variant {
                Some(v) if !v.is_empty() => format!("{}/{} ({v})", m.provider_id, m.id),
                _ => format!("{}/{}", m.provider_id, m.id),
            })
            .unwrap_or_else(|| fallback.to_owned())
    };
    [
        name_for("model-a", fallback_a),
        name_for("model-b", fallback_b),
    ]
}

fn format_score(score: f64) -> String {
    if score.fract() == 0.0 {
        format!("{}", score as i64)
    } else {
        format!("{score}")
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn escape_md(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::missions::{ExecutionProfile, ModelRef};
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn parses_compare_artifact_and_formats_scores_table() {
        let raw = json!({
            "version": 1,
            "kind": "comparison",
            "runRefs": ["run-a", "run-b"],
            "verdict": "a",
            "results": [{
                "criterion": "Correctness",
                "a": 9,
                "b": 7.5,
                "observation": "Model A caught the edge case.",
                "evidence": [{
                    "kind": "file",
                    "path": "src/lib.rs",
                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                }]
            }]
        });
        let artifact = CompareArtifact::parse(&raw).unwrap();
        assert_eq!(artifact.verdict, CompareVerdict::A);
        let md = artifact.criteria_markdown();
        assert!(md.contains("| Correctness | 9 | 7.5 |"));
        assert!(md.contains("src/lib.rs"));

        let profiles = Profiles {
            coordinator: None,
            roles: Some(BTreeMap::from([
                (
                    "model-a".into(),
                    ExecutionProfile {
                        agent: None,
                        model: Some(ModelRef {
                            provider_id: "anthropic".into(),
                            id: "claude-opus".into(),
                            variant: Some("high".into()),
                        }),
                    },
                ),
                (
                    "model-b".into(),
                    ExecutionProfile {
                        agent: None,
                        model: Some(ModelRef {
                            provider_id: "openai".into(),
                            id: "gpt-5".into(),
                            variant: None,
                        }),
                    },
                ),
            ])),
        };
        assert_eq!(
            compare_model_names(Some(&profiles), "Model A", "Model B"),
            [
                "anthropic/claude-opus (high)".to_owned(),
                "openai/gpt-5".to_owned()
            ]
        );
        assert_eq!(
            compare_model_names(None, "Model A", "Model B"),
            ["Model A".to_owned(), "Model B".to_owned()]
        );
    }

    #[test]
    fn rejects_invalid_compare_artifacts() {
        assert!(CompareArtifact::parse(&json!({"version": 2, "kind": "comparison"})).is_none());
        assert!(
            CompareArtifact::parse(&json!({
                "version": 1,
                "kind": "comparison",
                "runRefs": ["a", "b"],
                "verdict": "a",
                "results": [{
                    "criterion": "Score",
                    "a": 11,
                    "b": 5,
                    "observation": "Out of range",
                    "evidence": [{"kind": "file", "path": "a.rs", "sha256": "0"}]
                }]
            }))
            .is_none()
        );
    }
}
