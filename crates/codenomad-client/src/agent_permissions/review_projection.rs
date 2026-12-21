//! Typed, bounded permission review projections and v2 proofs shared by client and server.
use serde_json::{Map, Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const MAX_REVIEW_FIELD_BYTES: usize = 4096;
pub const MAX_REVIEW_ITEMS: usize = 64;
pub const MAX_AUTOMATION_NAME_BYTES: usize = 512;
pub const MAX_TRIGGER_VALUE_BYTES: usize = 256;
pub const MAX_TRIGGER_TZ_BYTES: usize = 128;
pub const MAX_AUTOMATION_BODY_BYTES: usize = 256 * 1024;
pub const MAX_AUTOMATION_TOOLS: usize = 128;
pub const MAX_AUTOMATION_TOOL_BYTES: usize = 256;
pub const MAX_ARTIFACT_TITLE_BYTES: usize = 512;
pub const MAX_ARTIFACT_PROVIDER_BYTES: usize = 256;
pub const MAX_ARTIFACT_DESTINATION_BYTES: usize = 1024;

pub const MAX_RAW_SCALAR_JSON_BYTES: usize = 16 * 1024;
pub const MAX_RAW_TOOLS_JSON_BYTES: usize = 256 * 1024;
pub const MAX_RAW_BODY_JSON_BYTES: usize = 2 * 1024 * 1024;

pub const REVIEW_V2_HEADER: &str = "v2";
pub const REVIEW_PROOF_PREFIX: &str = "v2:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactVisibility {
    Local,
    Private,
    Public,
}

impl ArtifactVisibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Private => "private",
            Self::Public => "public",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "local" => Some(Self::Local),
            "private" => Some(Self::Private),
            "public" => Some(Self::Public),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationTrigger {
    At { at: String, tz: Option<String> },
    Every { every: String, tz: Option<String> },
    Cron { cron: String, tz: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationPayload {
    Command(Arc<str>),
    Code { code: Arc<str>, tools: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationReview {
    pub name: String,
    pub trigger: AutomationTrigger,
    pub payload: AutomationPayload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactPublishReview {
    pub title: String,
    pub provider: String,
    pub destination: String,
    pub visibility: ArtifactVisibility,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionReviewDetail {
    Automation(Box<AutomationReview>),
    ArtifactPublish(Box<ArtifactPublishReview>),
    Deferred,
    Unavailable,
}

#[derive(Default)]
pub struct RawReviewMetadata {
    pub automation: Option<Box<RawValue>>,
    pub unattended: Option<Box<RawValue>>,
    pub trigger: Option<Box<RawValue>>,
    pub command: Option<Box<RawValue>>,
    pub code: Option<Box<RawValue>>,
    pub tools: Option<Box<RawValue>>,
    pub title: Option<Box<RawValue>>,
    pub provider: Option<Box<RawValue>>,
    pub destination: Option<Box<RawValue>>,
    pub visibility: Option<Box<RawValue>>,
    pub has_automation_key: bool,
    pub required_invalid: bool,
    pub deferred: bool,
    pub unavailable: bool,
    pub overflow: bool,
    pub has_duplicate_key: bool,
    pub has_unqualified_key: bool,
}

impl RawReviewMetadata {
    fn capture_slot(
        slot: &mut Option<Box<RawValue>>,
        raw: Box<RawValue>,
        max_json_bytes: usize,
        overflow: &mut bool,
        has_duplicate_key: &mut bool,
    ) {
        if slot.is_some() {
            *has_duplicate_key = true;
        }
        if raw.get().len() > max_json_bytes {
            *overflow = true;
        } else {
            *slot = Some(raw);
        }
    }

    pub fn capture_field(&mut self, key: &str, raw: Box<RawValue>) {
        if matches!(key, "automation" | "unattended") && raw.get() != "null" {
            self.has_automation_key = true;
        }
        let (slot, max_bytes) = match key {
            "automation" => (&mut self.automation, MAX_RAW_SCALAR_JSON_BYTES),
            "unattended" => (&mut self.unattended, MAX_RAW_SCALAR_JSON_BYTES),
            "trigger" => (&mut self.trigger, MAX_RAW_SCALAR_JSON_BYTES),
            "command" => (&mut self.command, MAX_RAW_BODY_JSON_BYTES),
            "code" => (&mut self.code, MAX_RAW_BODY_JSON_BYTES),
            "tools" => (&mut self.tools, MAX_RAW_TOOLS_JSON_BYTES),
            "title" => (&mut self.title, MAX_RAW_SCALAR_JSON_BYTES),
            "provider" => (&mut self.provider, MAX_RAW_SCALAR_JSON_BYTES),
            "destination" => (&mut self.destination, MAX_RAW_SCALAR_JSON_BYTES),
            "visibility" => (&mut self.visibility, MAX_RAW_SCALAR_JSON_BYTES),
            _ => {
                if raw.get() != "null" {
                    self.has_unqualified_key = true;
                }
                return;
            }
        };
        Self::capture_slot(
            slot,
            raw,
            max_bytes,
            &mut self.overflow,
            &mut self.has_duplicate_key,
        );
    }

    pub fn has_automation_marker(&self) -> bool {
        self.has_automation_key
            || raw_non_null(self.unattended.as_deref())
            || raw_non_null(self.automation.as_deref())
    }

    #[allow(dead_code)]
    pub fn is_guarded(&self, action: &str) -> bool {
        action == "artifact_publish" || self.has_automation_marker()
    }

    pub fn parse_detail(
        &self,
        action: &str,
        resources: &[String],
        save: &[String],
        metadata_is_object: bool,
    ) -> Option<PermissionReviewDetail> {
        if self.unavailable {
            return Some(PermissionReviewDetail::Unavailable);
        }
        if self.deferred {
            return Some(PermissionReviewDetail::Deferred);
        }
        let is_artifact = action == "artifact_publish";
        let is_automation = metadata_is_object && self.has_automation_marker();
        if !is_artifact && !is_automation {
            return None;
        }
        if !metadata_is_object
            || (is_artifact && is_automation)
            || self.overflow
            || self.has_duplicate_key
            || self.has_unqualified_key
            || self.required_invalid
        {
            return Some(PermissionReviewDetail::Unavailable);
        }
        if is_automation {
            self.parse_automation()
                .map(|review| PermissionReviewDetail::Automation(Box::new(review)))
                .or(Some(PermissionReviewDetail::Unavailable))
        } else {
            self.parse_artifact_publish(resources, save)
                .map(|review| PermissionReviewDetail::ArtifactPublish(Box::new(review)))
                .or(Some(PermissionReviewDetail::Unavailable))
        }
    }

    fn parse_automation(&self) -> Option<AutomationReview> {
        if raw_non_null(self.title.as_deref())
            || raw_non_null(self.provider.as_deref())
            || raw_non_null(self.destination.as_deref())
            || raw_non_null(self.visibility.as_deref())
        {
            return None;
        }
        let unattended: bool = parse_raw(self.unattended.as_deref()?)?;
        if !unattended {
            return None;
        }
        let name: String = parse_raw(self.automation.as_deref()?)?;
        if !valid_single_line(&name, MAX_AUTOMATION_NAME_BYTES) {
            return None;
        }
        let trigger = parse_trigger(self.trigger.as_deref()?)?;
        let has_command = raw_non_null(self.command.as_deref());
        let has_code = raw_non_null(self.code.as_deref());
        let has_tools = raw_non_null(self.tools.as_deref());
        let payload = match (has_command, has_code, has_tools) {
            (true, false, false) => {
                let command: String = parse_raw(self.command.as_deref()?)?;
                if !valid_body(&command, MAX_AUTOMATION_BODY_BYTES) {
                    return None;
                }
                AutomationPayload::Command(command.into())
            }
            (false, true, true) => {
                let code: String = parse_raw(self.code.as_deref()?)?;
                if !valid_body(&code, MAX_AUTOMATION_BODY_BYTES) {
                    return None;
                }
                let tools_val: Value = parse_raw(self.tools.as_deref()?)?;
                let tools = parse_tools(&tools_val)?;
                AutomationPayload::Code {
                    code: code.into(),
                    tools,
                }
            }
            _ => return None,
        };
        Some(AutomationReview {
            name,
            trigger,
            payload,
        })
    }

    fn parse_artifact_publish(
        &self,
        resources: &[String],
        save: &[String],
    ) -> Option<ArtifactPublishReview> {
        if raw_non_null(self.automation.as_deref())
            || raw_non_null(self.unattended.as_deref())
            || raw_non_null(self.trigger.as_deref())
            || raw_non_null(self.command.as_deref())
            || raw_non_null(self.code.as_deref())
            || raw_non_null(self.tools.as_deref())
        {
            return None;
        }
        let title: String = parse_raw(self.title.as_deref()?)?;
        let provider: String = parse_raw(self.provider.as_deref()?)?;
        let destination: String = parse_raw(self.destination.as_deref()?)?;
        let visibility_raw: String = parse_raw(self.visibility.as_deref()?)?;
        if !valid_single_line(&title, MAX_ARTIFACT_TITLE_BYTES)
            || !valid_token(&provider, MAX_ARTIFACT_PROVIDER_BYTES)
            || !valid_single_line(&destination, MAX_ARTIFACT_DESTINATION_BYTES)
        {
            return None;
        }
        let visibility = ArtifactVisibility::parse(&visibility_raw)?;
        let expected_resource = format!("{destination}:{}", visibility.as_str());
        if resources.len() != 1 || resources[0] != expected_resource {
            return None;
        }
        if save.len() > 1 || save.iter().any(|s| s != &expected_resource) {
            return None;
        }
        Some(ArtifactPublishReview {
            title,
            provider,
            destination,
            visibility,
        })
    }
}

fn raw_non_null(raw: Option<&RawValue>) -> bool {
    raw.is_some_and(|v| v.get() != "null")
}

fn parse_raw<T: serde::de::DeserializeOwned>(raw: &RawValue) -> Option<T> {
    serde_json::from_str(raw.get()).ok()
}

fn valid_single_line(text: &str, max_bytes: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max_bytes && !text.chars().any(char::is_control)
}

fn valid_token(text: &str, max_bytes: usize) -> bool {
    !text.is_empty()
        && text.len() <= max_bytes
        && !text.chars().any(|ch| ch.is_control() || ch.is_whitespace())
}

fn valid_body(text: &str, max_bytes: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max_bytes && !text.contains('\0')
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTrigger {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    every: Option<String>,
    #[serde(default)]
    cron: Option<String>,
    #[serde(default)]
    tz: Option<String>,
}

fn parse_trigger(raw: &RawValue) -> Option<AutomationTrigger> {
    let parsed: RawTrigger = serde_json::from_str(raw.get()).ok()?;
    let tz = match parsed.tz {
        None => None,
        Some(zone) if valid_token(&zone, MAX_TRIGGER_TZ_BYTES) => Some(zone),
        Some(_) => return None,
    };
    match (parsed.kind.as_str(), parsed.at, parsed.every, parsed.cron) {
        ("at", Some(at), None, None) if valid_single_line(&at, MAX_TRIGGER_VALUE_BYTES) => {
            Some(AutomationTrigger::At { at, tz })
        }
        ("every", None, Some(every), None)
            if valid_single_line(&every, MAX_TRIGGER_VALUE_BYTES) =>
        {
            Some(AutomationTrigger::Every { every, tz })
        }
        ("cron", None, None, Some(cron)) if valid_single_line(&cron, MAX_TRIGGER_VALUE_BYTES) => {
            Some(AutomationTrigger::Cron { cron, tz })
        }
        _ => None,
    }
}

fn parse_tools(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?;
    if items.len() > MAX_AUTOMATION_TOOLS {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let tool = item.as_str()?;
        if !valid_token(tool, MAX_AUTOMATION_TOOL_BYTES) {
            return None;
        }
        out.push(tool.to_owned());
    }
    Some(out)
}

#[allow(dead_code)]
pub fn is_valid_review_proof_v2(value: &str) -> bool {
    value.strip_prefix(REVIEW_PROOF_PREFIX).is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn update_str(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value.as_bytes());
}

fn update_slice(hasher: &mut Sha256, items: &[String]) {
    hasher.update((items.len() as u64).to_be_bytes());
    for item in items {
        update_str(hasher, item);
    }
}

fn update_opt_str(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        None => hasher.update([0u8]),
        Some(text) => {
            hasher.update([1u8]);
            update_str(hasher, text);
        }
    }
}

pub fn review_proof_v2(
    session: &str,
    request_id: &str,
    action: &str,
    resources: &[String],
    save: &[String],
    diff_fingerprint: &str,
    detail: Option<&PermissionReviewDetail>,
) -> Option<String> {
    let mut hasher = Sha256::new();
    update_str(&mut hasher, "codenomad-permission-review-v2");
    update_str(&mut hasher, session);
    update_str(&mut hasher, request_id);
    update_str(&mut hasher, action);
    update_slice(&mut hasher, resources);
    update_slice(&mut hasher, save);
    update_str(&mut hasher, diff_fingerprint);
    match detail {
        None => hasher.update([0u8]),
        Some(PermissionReviewDetail::Automation(review)) => {
            hasher.update([1u8]);
            update_str(&mut hasher, &review.name);
            match &review.trigger {
                AutomationTrigger::At { at, tz } => {
                    hasher.update([1u8]);
                    update_str(&mut hasher, at);
                    update_opt_str(&mut hasher, tz.as_deref());
                }
                AutomationTrigger::Every { every, tz } => {
                    hasher.update([2u8]);
                    update_str(&mut hasher, every);
                    update_opt_str(&mut hasher, tz.as_deref());
                }
                AutomationTrigger::Cron { cron, tz } => {
                    hasher.update([3u8]);
                    update_str(&mut hasher, cron);
                    update_opt_str(&mut hasher, tz.as_deref());
                }
            }
            match &review.payload {
                AutomationPayload::Command(command) => {
                    hasher.update([1u8]);
                    update_str(&mut hasher, command);
                }
                AutomationPayload::Code { code, tools } => {
                    hasher.update([2u8]);
                    update_str(&mut hasher, code);
                    update_slice(&mut hasher, tools);
                }
            }
        }
        Some(PermissionReviewDetail::ArtifactPublish(review)) => {
            hasher.update([2u8]);
            update_str(&mut hasher, &review.title);
            update_str(&mut hasher, &review.provider);
            update_str(&mut hasher, &review.destination);
            update_str(&mut hasher, review.visibility.as_str());
        }
        Some(PermissionReviewDetail::Deferred | PermissionReviewDetail::Unavailable) => {
            return None;
        }
    }
    Some(format!("{REVIEW_PROOF_PREFIX}{:x}", hasher.finalize()))
}

#[allow(dead_code)]
pub fn insert_projected_detail_fields(
    out: &mut Map<String, Value>,
    detail: Option<&PermissionReviewDetail>,
) {
    match detail {
        None => {}
        Some(PermissionReviewDetail::Automation(review)) => {
            out.insert("automation".into(), json!(review.name));
            out.insert("unattended".into(), json!(true));
            let mut trig = Map::new();
            match &review.trigger {
                AutomationTrigger::At { at, tz } => {
                    trig.insert("type".into(), json!("at"));
                    trig.insert("at".into(), json!(at));
                    if let Some(zone) = tz {
                        trig.insert("tz".into(), json!(zone));
                    }
                }
                AutomationTrigger::Every { every, tz } => {
                    trig.insert("type".into(), json!("every"));
                    trig.insert("every".into(), json!(every));
                    if let Some(zone) = tz {
                        trig.insert("tz".into(), json!(zone));
                    }
                }
                AutomationTrigger::Cron { cron, tz } => {
                    trig.insert("type".into(), json!("cron"));
                    trig.insert("cron".into(), json!(cron));
                    if let Some(zone) = tz {
                        trig.insert("tz".into(), json!(zone));
                    }
                }
            }
            out.insert("trigger".into(), Value::Object(trig));
            match &review.payload {
                AutomationPayload::Command(command) => {
                    out.insert("command".into(), json!(command.as_ref()));
                }
                AutomationPayload::Code { code, tools } => {
                    out.insert("code".into(), json!(code.as_ref()));
                    out.insert("tools".into(), json!(tools));
                }
            }
        }
        Some(PermissionReviewDetail::ArtifactPublish(review)) => {
            out.insert("title".into(), json!(review.title));
            out.insert("provider".into(), json!(review.provider));
            out.insert("destination".into(), json!(review.destination));
            out.insert("visibility".into(), json!(review.visibility.as_str()));
        }
        Some(PermissionReviewDetail::Deferred) => {
            out.insert("codenomadReviewDeferred".into(), json!(true));
        }
        Some(PermissionReviewDetail::Unavailable) => {
            out.insert("codenomadReviewUnavailable".into(), json!(true));
        }
    }
}

#[allow(dead_code)]
pub fn parse_bounded_string_array(
    value: Option<&Value>,
    allow_absent: bool,
) -> Option<Vec<String>> {
    let Some(value) = value else {
        return allow_absent.then(Vec::new);
    };
    if value.is_null() {
        return allow_absent.then(Vec::new);
    }
    let items = value.as_array()?;
    if items.len() > MAX_REVIEW_ITEMS {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item.as_str()?;
        if text.len() > MAX_REVIEW_FIELD_BYTES {
            return None;
        }
        out.push(text.to_owned());
    }
    Some(out)
}
