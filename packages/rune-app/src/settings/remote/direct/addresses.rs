use super::{DirectAccess, Preferences, Remote, qr};
use crate::strings::t;
use codenomad_client::settings::remote::NetworkAddress;
use rune::{El, col, text};
use rune_theme_codenomad::{Space, TextRole, layout::Layout, settings as chrome};
use std::{cell::RefCell, rc::Rc};

impl DirectAccess {
    pub(super) fn addresses_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_card_header(
                "network",
                t("remoteAccess.sections.addresses.label"),
                None,
            ));

        if let Some(err) = &self.meta_error {
            return chrome::card(
                card.child(rune_theme_codenomad::feedback::inline_error(err.as_str())),
            );
        }
        if !self.meta_verified {
            return chrome::card(
                card.child(
                    text(t("remoteAccess.addresses.loading"))
                        .text_role(TextRole::Small)
                        .role("status")
                        .wrap(),
                ),
            );
        }

        let local_url = self.meta.as_ref().and_then(|m| m.local_url.as_deref());
        let (recommended, hidden) = self.remote_addresses();

        if local_url.is_none() && recommended.is_none() {
            return chrome::card(
                card.child(
                    text(t("remoteAccess.addresses.none"))
                        .text_role(TextRole::Small)
                        .wrap(),
                ),
            );
        }

        if let Some(url) = local_url {
            card = card.child(self.address_row(
                url,
                t("remoteAccess.address.scope.loopback"),
                false,
                shared,
                available,
                access,
            ));
        }
        if let Some(address) = recommended {
            card = card.child(self.network_address_row(address, shared, available, access));
        }
        if !hidden.is_empty() {
            let label = if self.show_other_addresses {
                t("remoteAccess.addresses.actions.hideOther").to_owned()
            } else {
                t("remoteAccess.addresses.actions.showOther")
                    .replace("{count}", &hidden.len().to_string())
            };
            card = card.child(chrome::remote_address_disclosure_toggle(
                "remote-addresses-toggle-other",
                &label,
                self.show_other_addresses,
                move |s: &mut S| {
                    if let Some(state) = access(s) {
                        state.direct.show_other_addresses = !state.direct.show_other_addresses;
                    }
                },
            ));
            if self.show_other_addresses {
                for address in hidden {
                    card = card.child(self.network_address_row(address, shared, available, access));
                }
            }
        }
        if self.open_failed {
            card = card.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.info.actions.failed",
            )));
        }
        chrome::card(card)
    }

    fn network_address_row<S: 'static>(
        &self,
        address: &NetworkAddress,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let scope = match address.scope.as_str() {
            "external" => t("remoteAccess.address.scope.network"),
            "loopback" => t("remoteAccess.address.scope.loopback"),
            _ => t("remoteAccess.address.scope.internal"),
        };
        let meta = format!(
            "{} · {scope} · {}",
            address.family.to_uppercase(),
            address.ip
        );
        self.address_row(
            &address.remote_url,
            &meta,
            address.scope != "loopback",
            shared,
            available,
            access,
        )
    }

    fn address_row<S: 'static>(
        &self,
        url: &str,
        subtitle: &str,
        can_show_qr: bool,
        shared: &Rc<RefCell<Preferences>>,
        available: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
    ) -> El {
        let open_url = url.to_owned();
        let copy_url = url.to_owned();
        let copy_shared = shared.clone();
        let open_label = t("remoteAccess.address.open");
        let matrix = if can_show_qr {
            self.address_qrs.get(url)
        } else {
            None
        };
        let toggle_qr = can_show_qr.then(|| {
            let qr_url = url.to_owned();
            let label = t(if matrix.is_some() {
                "remoteAccess.address.hideQr"
            } else {
                "remoteAccess.address.showQr"
            });
            chrome::secondary_action_icon(
                label,
                chrome::ActionIcon::Link,
                false,
                move |s: &mut S| {
                    if let Some(state) = access(s)
                        && state.direct.address_qrs.remove(&qr_url).is_none()
                        && let Some(matrix) = qr::encode(&qr_url)
                    {
                        state.direct.address_qrs.insert(qr_url.clone(), matrix);
                    }
                },
            )
            .label(&format!("{label} · {url}"))
            .expanded(matrix.is_some())
            .key(format!("remote-address-qr-{url}"))
        });
        let copy_label = t(if self.address_copy.copied(url) {
            "remoteControl.pairing.copied"
        } else {
            "remoteControl.pairing.copy"
        });
        let mut actions = vec![
            chrome::secondary_action_icon_tx(
                open_label,
                chrome::ActionIcon::ExternalLink,
                !available || !self.meta_verified,
                move |s: &mut S, tx| {
                    let Some(state) = access(s) else { return };
                    if !state.direct.meta_verified {
                        return;
                    }
                    state.direct.open_seq = state.direct.open_seq.wrapping_add(1);
                    state.direct.open_failed = false;
                    let seq = state.direct.open_seq;
                    let launch = tx.open_url_then(&open_url, move |s: &mut S, result, _| {
                        if let Some(state) = access(s)
                            && state.direct.open_seq == seq
                        {
                            state.direct.open_failed = result.is_err();
                        }
                    });
                    if launch.is_err() {
                        state.direct.open_failed = true;
                    }
                },
            )
            .label(&format!("{open_label} · {url}")),
            chrome::secondary_action_tx(
                copy_label,
                !available || !self.meta_verified,
                move |s: &mut S, tx| {
                    let Some(state) = access(s) else { return };
                    if !state.direct.meta_verified {
                        return;
                    }
                    let prefs = copy_shared.borrow();
                    state.direct.address_copy.write(&copy_url, &prefs, tx);
                },
            )
            .label(&format!("{copy_label} · {url}")),
        ];
        if let Some(toggle_qr) = toggle_qr {
            actions.push(toggle_qr);
        }
        let qr = matrix.map(|matrix| {
            chrome::qr::code(
                matrix.side,
                &matrix.modules,
                &t("remoteAccess.address.qrAlt").replace("{url}", url),
            )
            .key(format!("remote-address-qr-image-{url}"))
        });
        let copy_error = self.address_copy.failed(url).then(|| {
            rune_theme_codenomad::feedback::inline_error(t("messageSection.quote.copyFailed"))
        });
        chrome::remote_address_card(
            format!("remote-address-{url}"),
            url,
            subtitle,
            actions,
            qr,
            copy_error,
        )
    }
}
