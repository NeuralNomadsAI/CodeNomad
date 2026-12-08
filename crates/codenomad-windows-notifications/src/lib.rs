//! Safe, thread-owned Windows notification delivery for the native Rune host.
#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::{rc::Rc, sync::Mutex};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
    },
    Win32::{
        Foundation::{E_INVALIDARG, ERROR_NOT_FOUND, RPC_E_CHANGED_MODE},
        System::{
            Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW},
            WinRT::{RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
        },
        UI::Shell::SetCurrentProcessExplicitAppUserModelID,
    },
    core::{HSTRING, PCWSTR, Result, w},
};

#[derive(Clone)]
pub struct Delivery {
    notifier: ToastNotifier,
    apartment: Rc<Apartment>,
}

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self> {
        // Match an already-initialized MTA instead of trying to change its apartment.
        unsafe {
            match RoInitialize(RO_INIT_SINGLETHREADED) {
                Err(error) if error.code() == RPC_E_CHANGED_MODE => {
                    RoInitialize(RO_INIT_MULTITHREADED)?
                }
                result => result?,
            }
        };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // This adapter lives and is dropped on the owning UI thread.
        unsafe { RoUninitialize() }
    }
}

impl Delivery {
    /// Use an identity already registered by the desktop host.
    fn new(identity: &str) -> Result<Self> {
        let apartment = Rc::new(Apartment::enter()?);
        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(identity))?;
        Ok(Self {
            notifier,
            apartment,
        })
    }

    pub fn for_rune_profile(profile: Option<&str>) -> Result<Self> {
        if profile.is_some_and(|p| {
            p.is_empty()
                || p.len() > 64
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        }) {
            return Err(windows::core::Error::from_hresult(E_INVALIDARG));
        }
        let identity = profile_identity(profile);
        let key = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{identity}"));
        let name = HSTRING::from("CodeNomad");
        let wide = HSTRING::from(&identity);
        // Both HSTRINGs are terminated and the registry copies the UTF-16 bytes.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                w!("DisplayName"),
                REG_SZ.0,
                Some(name.as_ptr().cast()),
                ((name.len() + 1) * size_of::<u16>()) as u32,
            )
            .ok()?;
            SetCurrentProcessExplicitAppUserModelID(PCWSTR(wide.as_ptr()))?;
        }
        Self::new(&identity)
    }

    /// Current Windows notification setting for this registered delivery identity.
    pub fn enabled(&self) -> Result<bool> {
        may_deliver(self.notifier.Setting())
    }

    /// The sender owns the returned action lifetime; dropping it removes the click handler.
    pub fn show(
        &self,
        title: &str,
        body: &str,
        click: impl FnOnce() + Send + 'static,
    ) -> Result<Option<Presented>> {
        if !self.enabled()? {
            return Ok(None);
        }
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(toast_xml(title, body)))?;
        let notification = ToastNotification::CreateToastNotification(&xml)?;
        let click = Mutex::new(Some(click));
        let activated = notification.Activated(&TypedEventHandler::new(move |_, _| {
            let callback = click.lock().ok().and_then(|mut pending| pending.take());
            if let Some(callback) = callback {
                callback();
            }
            Ok(())
        }))?;
        let presented = Presented {
            notification,
            activated,
            notifier: self.notifier.clone(),
            _apartment: self.apartment.clone(),
        };
        self.notifier.Show(&presented.notification)?;
        Ok(Some(presented))
    }
}

fn may_deliver(setting: Result<NotificationSetting>) -> Result<bool> {
    match setting {
        Ok(setting) => Ok(setting == NotificationSetting::Enabled),
        // A registered sender can lack a Windows notification settings entry until its
        // first toast. Attempt delivery and let Windows apply its current policy.
        Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(true),
        Err(error) => Err(error),
    }
}

fn profile_identity(profile: Option<&str>) -> String {
    let id = "ai.neuralnomads.codenomad.rune";
    match profile {
        Some(profile) => format!("{id}.scope.{profile}"),
        None => id.into(),
    }
}

pub struct Presented {
    notification: ToastNotification,
    activated: i64,
    notifier: ToastNotifier,
    _apartment: Rc<Apartment>,
}

impl Drop for Presented {
    fn drop(&mut self) {
        let _ = self.notification.RemoveActivated(self.activated);
        let _ = self.notifier.Hide(&self.notification);
    }
}

fn toast_xml(title: &str, body: &str) -> String {
    fn text(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        for ch in value.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '\t'
                | '\n'
                | '\r'
                | '\u{20}'..='\u{D7FF}'
                | '\u{E000}'..='\u{FFFD}'
                | '\u{10000}'..='\u{10FFFF}' => out.push(ch),
                _ => {}
            }
        }
        out
    }
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        text(title),
        text(body)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_sender_setting_admits_the_first_toast_but_a_denial_does_not() {
        use windows::core::Error;
        assert!(may_deliver(Err(Error::from_hresult(ERROR_NOT_FOUND.to_hresult()))).unwrap());
        assert!(may_deliver(Ok(NotificationSetting::Enabled)).unwrap());
        for denied in [
            NotificationSetting::DisabledForApplication,
            NotificationSetting::DisabledForUser,
            NotificationSetting::DisabledByGroupPolicy,
            NotificationSetting::DisabledByManifest,
        ] {
            assert!(!may_deliver(Ok(denied)).unwrap());
        }
        assert!(may_deliver(Err(Error::from_hresult(E_INVALIDARG))).is_err());
    }

    #[test]
    #[ignore = "probes the locally installed Rune sender without a desktop popup"]
    fn installed_rune_sender_submits_its_first_notification() {
        let delivery = Delivery::for_rune_profile(None).expect("initialize the installed sender");
        let xml = XmlDocument::new().unwrap();
        xml.LoadXml(&HSTRING::from(toast_xml("CodeNomad", "Notification test")))
            .unwrap();
        let toast = ToastNotification::CreateToastNotification(&xml).unwrap();
        toast.SetSuppressPopup(true).unwrap();
        assert!(
            delivery
                .enabled()
                .expect("query Windows notification settings")
        );
        delivery
            .notifier
            .Show(&toast)
            .expect("submit a toast to Windows");
        delivery
            .notifier
            .Hide(&toast)
            .expect("remove the test toast");
    }

    #[test]
    fn winrt_initialization_joins_the_callers_existing_apartment() {
        for mode in [RO_INIT_SINGLETHREADED, RO_INIT_MULTITHREADED] {
            std::thread::spawn(move || {
                unsafe { RoInitialize(mode).expect("initialize the caller's apartment") };
                let _caller = Apartment;
                drop(Apartment::enter().expect("join the existing apartment"));
                unsafe { RoInitialize(mode).expect("the caller's apartment remains available") };
                let _joined = Apartment;
            })
            .join()
            .unwrap();
        }
    }

    #[test]
    fn system_notification_keeps_session_content_as_silent_text() {
        let xml = super::toast_xml("Projet & <branche>", "</text><actions>🦀");
        assert!(xml.contains("<text>Projet &amp; &lt;branche&gt;</text>"));
        assert!(xml.contains("<text>&lt;/text&gt;&lt;actions&gt;🦀</text>"));
        assert!(xml.contains(r#"<audio silent="true"/>"#));
    }

    #[test]
    fn toast_xml_strips_xml_illegal_control_characters_and_loads_in_winrt() {
        let _apartment = Apartment::enter().expect("enter WinRT apartment");
        let raw = super::toast_xml(
            "Title \x1b[32mgreen\x1b[0m\0\u{8}\u{E}\u{D7FF}\u{E000}\u{FFFD}\u{10000}\u{10FFFF}",
            "Line 1\nLine\t2\r\n&<>\"']]>Bell\x07\x0b\x0c\x1f\u{FFFE}\u{FFFF}🦀",
        );
        assert!(raw.contains(
            "<text>Title [32mgreen[0m\u{D7FF}\u{E000}\u{FFFD}\u{10000}\u{10FFFF}</text>"
        ));
        assert!(raw.contains("<text>Line 1\nLine\t2\r\n&amp;&lt;&gt;\"']]&gt;Bell🦀</text>"));
        let doc = XmlDocument::new().expect("create XmlDocument");
        doc.LoadXml(&HSTRING::from(raw))
            .expect("WinRT XmlDocument accepts sanitized toast XML");
    }
}
