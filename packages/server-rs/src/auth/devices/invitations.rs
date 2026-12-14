use super::*;
use chrono::{Days, SecondsFormat};

const MAX_INVITATIONS: usize = 32;
pub(crate) const DEFAULT_DAYS: u8 = 7;

pub(crate) fn valid_days(days: u8) -> bool {
    (1..=30).contains(&days)
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty() && name == name.trim() && name.encode_utf16().count() <= 80 && !name.chars().any(char::is_control)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Invitation {
    id: Uuid,
    name: String,
    code_hash: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    use_count: u8,
    last_used_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Attribution {
    id: Uuid,
    pub name: String,
}

impl Invitation {
    pub fn matches_hash(&self, hashed: &str) -> bool {
        bool::from(self.code_hash.as_bytes().ct_eq(hashed.as_bytes()))
    }

    pub fn unusable_reason(&self) -> Option<&'static str> {
        if self.use_count != 0 {
            return Some("invitation used");
        }
        (self.expires_at <= Utc::now()).then_some("expired")
    }

    pub fn consume(&mut self) -> Attribution {
        self.use_count = 1;
        self.last_used_at = Some(Utc::now());
        Attribution { id: self.id, name: self.name.clone() }
    }

    fn public(&self) -> Value {
        json!({
            "name": self.name,
            "createdAt": self.created_at,
            "expiresAt": self.expires_at,
            "used": self.use_count != 0,
            "useCount": self.use_count,
            "lastUsedAt": self.last_used_at,
        })
    }
}

pub(super) fn valid_registry(invites: &[Invitation]) -> bool {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    invites.len() <= MAX_INVITATIONS
        && invites.iter().all(|i| {
            valid_name(&i.name)
                && ids.insert(i.id)
                && names.insert(&i.name)
                && i.code_hash.len() == 64
                && i.code_hash.bytes().all(|b| b.is_ascii_hexdigit())
                && i.expires_at > i.created_at
                && matches!((i.use_count, i.last_used_at), (0, None) | (1, Some(_)))
        })
}

pub(crate) async fn create(devices: &Arc<Lock<Devices>>, base: &str, name: String, days: u8) -> Result<Value, String> {
    if !valid_name(&name) {
        return Err("Use an invitation name of 1–80 characters without control characters".into());
    }
    if !valid_days(days) {
        return Err("Invitation days must be between 1 and 30".into());
    }
    let code = URL_SAFE_NO_PAD.encode(entropy::<24>().map_err(|e| e.to_string())?);
    let created_at = Utc::now();
    let expires_at = created_at + Days::new(days.into());
    let invitation = Invitation {
        id: Uuid::new_v4(),
        name,
        code_hash: hex(&hash(&code)),
        created_at,
        expires_at,
        use_count: 0,
        last_used_at: None,
    };
    mutate_persisted_async(devices, move |doc| {
        if doc.invitations.iter().any(|i| i.name == invitation.name) {
            return Err("An invitation with this name already exists; revoke it before creating another");
        }
        if doc.invitations.len() >= MAX_INVITATIONS {
            return Err("Invitation limit reached; revoke an invitation before creating another");
        }
        doc.invitations.push(invitation);
        Ok(())
    })
    .await??;
    Ok(pairing_link(base, &code, expires_at.to_rfc3339_opts(SecondsFormat::Millis, true)))
}

pub(crate) async fn list(devices: &Arc<Lock<Devices>>) -> Result<Value, String> {
    Ok(access_persisted_async(devices, true, |_, doc| {
        Ok(Ok::<_, &'static str>((Value::Array(doc.invitations.iter().map(Invitation::public).collect()), false)))
    })
    .await??)
}

pub(crate) async fn revoke(app: &Shared, name: String, with_devices: bool) -> Result<Value, String> {
    let devices = app.devices.clone().ok_or("Remote Control registry unavailable")?;
    let app = app.clone();
    // Complete the device and preview teardown even if the CLI disconnects after dispatch.
    tokio::spawn(async move {
        let removed = mutate_persisted_async(&devices, move |doc| {
            let index = doc.invitations.iter().position(|i| i.name == name).ok_or("Invitation not found")?;
            let invitation = doc.invitations.remove(index);
            let mut removed = Vec::new();
            if with_devices {
                doc.devices.retain(|d| {
                    if d.invitation.as_ref().is_some_and(|source| source.id == invitation.id) {
                        removed.push(d.id);
                        return false;
                    }
                    true
                });
            }
            Ok(removed)
        })
        .await??;
        for id in &removed {
            app.previews.revoke_device(*id);
        }
        if !removed.is_empty() {
            approval::changed(&app);
        }
        Ok(json!({"revokedDevices": removed.len()}))
    })
    .await
    .map_err(|_| "Invitation revocation unavailable")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn invitations_refuse_direct_https_expiry_and_full_capacity_without_consuming() {
        let dir = crate::shared::test_dir("rc-invite-capacity");
        let origin = "https://example.test";
        let devices = open_for_test(&dir, origin.into(), vec![origin.into()]);
        let link = create(&devices, origin, "Ada".into(), 1).await.unwrap();
        let url = reqwest::Url::parse(link["url"].as_str().unwrap()).unwrap();
        let code = url.fragment().unwrap();
        let mut d = devices.lock().unwrap();
        assert!(d.prepare_exchange(code, "Direct".into(), Some(origin), true, false).unwrap().is_err());
        let prepare = |d: &mut Devices| d.prepare_exchange(code, "Phone".into(), None, true, false).unwrap().unwrap();
        let mut doc = Devices::read_disk(&d.file).unwrap().unwrap();
        let mut oldest = Uuid::nil();
        for i in 0..MAX_DEVICES {
            let link = d.issue_tunnel(origin).unwrap();
            let link = reqwest::Url::parse(link["url"].as_str().unwrap()).unwrap();
            let paired =
                d.prepare_exchange(link.fragment().unwrap(), format!("Phone {i}"), None, true, false).unwrap().unwrap();
            if i == 0 {
                oldest = paired.device.id;
            }
            register_device(&mut doc, paired).unwrap();
        }
        assert_eq!(register_device(&mut doc, prepare(&mut d)).unwrap_err(), INVITATION_FULL);
        assert_eq!(doc.devices.len(), MAX_DEVICES);
        assert_eq!(doc.devices.first().unwrap().id, oldest);
        assert_eq!(doc.invitations[0].use_count, 0);

        doc.devices.pop();
        let pending = prepare(&mut d);
        let until = doc.invitations[0].expires_at;
        doc.invitations[0].expires_at = Utc::now() - chrono::Duration::seconds(1);
        assert_eq!(register_device(&mut doc, pending).unwrap_err(), "expired");
        assert_eq!(doc.invitations[0].use_count, 0);
        doc.invitations[0].expires_at = until;
        let (public, evicted) = register_device(&mut doc, prepare(&mut d)).unwrap();
        assert_eq!(public["invitationName"], "Ada");
        assert_eq!(doc.devices.len(), MAX_DEVICES);
        assert_eq!(evicted, None);
        assert_eq!(doc.invitations[0].use_count, 1);
        assert_eq!(register_device(&mut doc, prepare(&mut d)).unwrap_err(), "invitation used");
        drop(d);
        fs::remove_dir_all(dir).unwrap();
    }
}
