//! Desktop data profile manager folded inside Startup State.
#[cfg(not(target_arch = "wasm32"))]
use crate::platform::data_profiles::{
    self, ChooseOutcome, DeleteOutcome, OtherProfileInfo, ProfileListing, ProfileStatus,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::strings::{locale, t};
#[cfg(not(target_arch = "wasm32"))]
use rune::{El, TextEdit, col, row, text};
#[cfg(not(target_arch = "wasm32"))]
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings as chrome,
};

#[derive(Default)]
pub(super) struct DataProfiles {
    #[cfg(not(target_arch = "wasm32"))]
    listing: Option<ProfileListing>,
    #[cfg(not(target_arch = "wasm32"))]
    open: bool,
    #[cfg(not(target_arch = "wasm32"))]
    creating: bool,
    #[cfg(not(target_arch = "wasm32"))]
    draft: TextEdit,
    #[cfg(not(target_arch = "wasm32"))]
    draft_invalid: bool,
    #[cfg(not(target_arch = "wasm32"))]
    confirm_delete: Option<OtherProfileInfo>,
    #[cfg(not(target_arch = "wasm32"))]
    feedback: Option<(String, bool)>,
    #[cfg(not(target_arch = "wasm32"))]
    loaded: bool,
    #[cfg(not(target_arch = "wasm32"))]
    busy: bool,
    #[cfg(not(target_arch = "wasm32"))]
    flight: Option<codenomad_client::Receiver<FlightOutcome>>,
}

#[cfg(not(target_arch = "wasm32"))]
enum FlightOutcome {
    Listed(ProfileListing),
    Chosen(ChooseOutcome, ProfileListing),
    Deleted(DeleteOutcome, ProfileListing),
}

impl DataProfiles {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn poll(&mut self, active: bool, wake: &rune::Waker) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(outcome) => {
                    self.flight = None;
                    self.busy = false;
                    match outcome {
                        FlightOutcome::Listed(listing) => {
                            self.listing = Some(listing);
                            self.loaded = true;
                        }
                        FlightOutcome::Chosen(result, listing) => {
                            self.listing = Some(listing);
                            self.loaded = true;
                            self.feedback = match result {
                                ChooseOutcome::Updated => None,
                                ChooseOutcome::Pinned => Some((
                                    t("settings.appearance.startup.profiles.pinned").to_owned(),
                                    true,
                                )),
                                ChooseOutcome::Invalid => Some((
                                    t("settings.appearance.startup.profiles.chooseError.invalid")
                                        .to_owned(),
                                    true,
                                )),
                                ChooseOutcome::Failed => Some((
                                    t("settings.appearance.startup.profiles.chooseError.failed")
                                        .to_owned(),
                                    true,
                                )),
                            };
                        }
                        FlightOutcome::Deleted(result, listing) => {
                            self.listing = Some(listing);
                            self.loaded = true;
                            self.feedback = match result {
                                DeleteOutcome::Deleted => Some((
                                    t("settings.appearance.startup.otherProfiles.result.success.one")
                                        .replace("{count}", "1"),
                                    false,
                                )),
                                DeleteOutcome::InUse => Some((
                                    t("settings.appearance.startup.otherProfiles.deleteError")
                                        .to_owned(),
                                    true,
                                )),
                                DeleteOutcome::Missing | DeleteOutcome::Failed => Some((
                                    t("settings.appearance.startup.otherProfiles.deleteError")
                                        .to_owned(),
                                    true,
                                )),
                            };
                        }
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    self.busy = false;
                    if !self.loaded {
                        self.loaded = true;
                        self.feedback = Some((
                            t("settings.appearance.startup.otherProfiles.loadError").to_owned(),
                            true,
                        ));
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if active && !self.loaded && self.flight.is_none() {
            self.start_list(wake);
            changed = true;
        }
        changed
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_list(&mut self, wake: &rune::Waker) {
        let (tx, rx) = codenomad_client::bounded(1);
        self.flight = Some(rx);
        self.busy = true;
        let wake = wake.clone();
        crate::platform::spawn(async move {
            let Ok(listing) = tokio::task::spawn_blocking(data_profiles::list).await else {
                wake();
                return;
            };
            let _ = tx.send(FlightOutcome::Listed(listing)).await;
            wake();
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_choose(&mut self, name: String, wake: Option<rune::Waker>) {
        if self.busy {
            return;
        }
        let (tx, rx) = codenomad_client::bounded(1);
        self.flight = Some(rx);
        self.busy = true;
        self.feedback = None;
        crate::platform::spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let res = data_profiles::choose_next_launch(&name);
                let listing = data_profiles::list();
                FlightOutcome::Chosen(res, listing)
            })
            .await;
            if let Ok(outcome) = outcome {
                let _ = tx.send(outcome).await;
            }
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_delete(&mut self, id: String, wake: Option<rune::Waker>) {
        if self.busy {
            return;
        }
        let (tx, rx) = codenomad_client::bounded(1);
        self.flight = Some(rx);
        self.busy = true;
        self.confirm_delete = None;
        self.feedback = None;
        crate::platform::spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let res = data_profiles::delete_profile(&id);
                let listing = data_profiles::list();
                FlightOutcome::Deleted(res, listing)
            })
            .await;
            if let Ok(outcome) = outcome {
                let _ = tx.send(outcome).await;
            }
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn fixture_dev(&mut self, open: bool) {
        self.loaded = true;
        self.open = open;
        self.listing = Some(ProfileListing {
            current: data_profiles::CurrentProfileInfo {
                name: "dev".into(),
                size_bytes: 18_400_000,
                size_complete: true,
                created_at_ms: None,
                last_used_at_ms: None,
            },
            next_launch: None,
            pinned: true,
            profiles: vec![OtherProfileInfo {
                id: "default".into(),
                name: "default".into(),
                scope_dir_name: None,
                is_default: true,
                selectable: true,
                status: ProfileStatus::Available,
                size_bytes: 4_200_000,
                size_complete: true,
                created_at_ms: None,
                last_used_at_ms: None,
            }],
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn submit_create(&mut self, wake: Option<rune::Waker>) {
        if self.busy || self.listing.as_ref().is_some_and(|l| l.pinned) {
            return;
        }
        let Some(name) = data_profiles::normalize_profile_input(&self.draft.text) else {
            self.draft_invalid = true;
            return;
        };
        self.creating = false;
        self.draft = TextEdit::default();
        self.draft_invalid = false;
        self.start_choose(name, wake);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn dismiss_overlay(&mut self) -> bool {
        if self.confirm_delete.is_some() {
            if !self.busy {
                self.confirm_delete = None;
            }
            return true;
        }
        if self.creating {
            self.creating = false;
            self.draft = TextEdit::default();
            self.draft_invalid = false;
            return true;
        }
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn view<S: 'static>(
        &self,
        wake: Option<rune::Waker>,
        access: fn(&mut S) -> &mut Self,
    ) -> Option<El> {
        let listing = self.listing.as_ref()?;
        let current_label = if listing.current.name == "default" {
            t("settings.appearance.startup.profiles.default").to_owned()
        } else {
            listing.current.name.clone()
        };
        let summary =
            t("settings.appearance.startup.profiles.summary").replace("{name}", &current_label);
        let disclosure = |body| {
            chrome::disclosure(&summary, self.open, body, move |s: &mut S| {
                let p = access(s);
                p.open = !p.open;
            })
            .key("data-profiles-settings")
        };
        if !self.open {
            return Some(disclosure(col()));
        }
        let next_name = listing
            .next_launch
            .as_deref()
            .unwrap_or(&listing.current.name);
        let loc = locale();
        let details = |bytes, complete, created, last_used| {
            let sz = data_profiles::format_size(bytes, loc);
            let mut details = if complete {
                sz
            } else {
                t("settings.appearance.startup.otherProfiles.sizeAtLeast").replace("{size}", &sz)
            };
            for (key, millis) in [
                ("settings.appearance.startup.profiles.created", created),
                ("settings.appearance.startup.profiles.lastUsed", last_used),
            ] {
                if let Some(ms) = millis
                    && let Some(date) = codenomad_host_process::local_date_medium(ms, loc, "")
                {
                    details.push_str(" · ");
                    details.push_str(&t(key).replace("{date}", &date));
                }
            }
            details
        };
        let profile_label = |other: &OtherProfileInfo| {
            let name = if other.is_default {
                t("settings.appearance.startup.profiles.default")
            } else {
                other.name.as_str()
            };
            if !other.selectable
                && let Some(scope) = &other.scope_dir_name
                && let Some((_, suffix)) = scope.rsplit_once('-')
            {
                format!("{name} ({suffix})")
            } else {
                name.to_owned()
            }
        };

        let mut profile_rows = Vec::with_capacity(listing.profiles.len() + 1);

        let cur_name = listing.current.name.clone();
        let cur_wake = wake.clone();
        profile_rows.push(chrome::profile_entry_row::<S>(
            "data-profile-current".into(),
            &current_label,
            &details(
                listing.current.size_bytes,
                listing.current.size_complete,
                listing.current.created_at_ms,
                listing.current.last_used_at_ms,
            ),
            Some((t("settings.appearance.startup.profiles.open"), true)),
            next_name == listing.current.name,
            listing.pinned || self.busy,
            move |s| access(s).start_choose(cur_name.clone(), cur_wake.clone()),
            None::<(String, String, bool, fn(&mut S))>,
        ));

        for other in &listing.profiles {
            let other_label = profile_label(other);
            let is_next = other.selectable && !listing.pinned && next_name == other.name;
            let other_name = other.name.clone();
            let select_wake = wake.clone();
            let delete_target = other.clone();
            let delete_label =
                t("settings.appearance.startup.profiles.delete").replace("{name}", &other_label);
            let rm_disabled = self.busy || other.status != ProfileStatus::Available;
            let delete_action = other.scope_dir_name.is_some().then(|| {
                (
                    format!("data-profile-delete-{}", other.id),
                    delete_label,
                    rm_disabled,
                    move |s: &mut S| {
                        let profiles = access(s);
                        if !profiles.busy {
                            profiles.confirm_delete = Some(delete_target.clone());
                        }
                    },
                )
            });
            let mut row_details = details(
                other.size_bytes,
                other.size_complete,
                other.created_at_ms,
                other.last_used_at_ms,
            );
            let status = match other.status {
                ProfileStatus::Available => None,
                ProfileStatus::InUse => {
                    Some("settings.appearance.startup.otherProfiles.status.inUse")
                }
                ProfileStatus::Unknown => {
                    Some("settings.appearance.startup.otherProfiles.status.unknown")
                }
            };
            if let Some(key) = status {
                row_details.push_str(" · ");
                row_details.push_str(t(key));
            }
            profile_rows.push(chrome::profile_entry_row::<S>(
                format!("data-profile-{}", other.id),
                &other_label,
                &row_details,
                is_next.then_some((t("settings.appearance.startup.profiles.next"), false)),
                is_next,
                !other.selectable || listing.pinned || self.busy,
                move |s| access(s).start_choose(other_name.clone(), select_wake.clone()),
                delete_action,
            ));
        }

        let rows = rune_theme_codenomad::selection_controls::RadioGroup::new(
            "data-profiles-list",
            t("settings.appearance.startup.profiles.nextLaunch"),
        )
        .roving(false)
        .container(col().full_width().separate(Space::Xxs))
        .children(profile_rows)
        .build();

        let mut body = col().full_width().separate(Space::Sm).child(rows);

        if let Some(target) = &self.confirm_delete {
            let target_name = profile_label(target);
            let title = t("settings.appearance.startup.profiles.confirmTitle")
                .replace("{name}", &target_name);
            let note = if cfg!(target_os = "macos") {
                t("settings.appearance.startup.otherProfiles.confirmNoteMacOS")
            } else {
                t("settings.appearance.startup.otherProfiles.confirmNote")
            };
            let id = target.id.clone();
            let del_wake = wake.clone();
            body = body.child(
                rune_theme_codenomad::card::Card::inset()
                    .key("data-profile-confirm-delete")
                    .role("alertdialog")
                    .label(&title)
                    .separate(Space::Xs)
                    .child(rune_theme_codenomad::feedback::inline_alert(&title))
                    .child(text(note).text_role(TextRole::Small).wrap())
                    .child(rune_theme_codenomad::button::confirm_footer(
                        chrome::secondary_action(
                            t("settings.appearance.startup.profiles.cancel"),
                            self.busy,
                            move |s: &mut S| access(s).confirm_delete = None,
                        )
                        .autofocus(),
                        layout::danger_button(
                            t("settings.appearance.startup.profiles.confirmAction"),
                            self.busy,
                            move |s: &mut S| access(s).start_delete(id.clone(), del_wake.clone()),
                        ),
                    ))
                    .build()
                    .on_key(move |s: &mut S, event, tx| {
                        if event.key == rune::Key::Escape && event.mods == rune::Mods::default() {
                            if !tx.key_repeat() && !access(s).busy {
                                access(s).confirm_delete = None;
                            }
                            true
                        } else {
                            false
                        }
                    }),
            );
        }

        let refresh_wake = wake.clone();
        let mut actions = layout::action_row();
        if self.creating {
            let save_wake = wake.clone();
            let submit_wake = wake.clone();
            let new_name_label = t("settings.appearance.startup.profiles.newName");
            let submit_disabled = self.busy || listing.pinned;
            actions = chrome::input_with_actions(
                layout::hinted_literal_field(&self.draft, new_name_label)
                    .label(new_name_label)
                    .invalid(self.draft_invalid)
                    .disabled(submit_disabled)
                    .on_edit(move |s: &mut S| {
                        let p = access(s);
                        p.draft_invalid = false;
                        &mut p.draft
                    })
                    .on_submit(move |s: &mut S, _| {
                        access(s).submit_create(submit_wake.clone());
                    })
                    .on_key(move |s: &mut S, event, tx| {
                        if event.key == rune::Key::Escape && event.mods == rune::Mods::default() {
                            if !tx.key_repeat() {
                                let p = access(s);
                                p.creating = false;
                                p.draft = TextEdit::default();
                                p.draft_invalid = false;
                            }
                            true
                        } else {
                            false
                        }
                    })
                    .build(&rune_theme_codenomad::field_kit(layout::dark()))
                    .key("data-profile-new-input"),
                [
                    chrome::primary_action(
                        t("settings.appearance.startup.profiles.create"),
                        submit_disabled,
                        move |s: &mut S| {
                            access(s).submit_create(save_wake.clone());
                        },
                    ),
                    chrome::secondary_action(
                        t("settings.appearance.startup.profiles.cancel"),
                        false,
                        move |s: &mut S| {
                            let p = access(s);
                            p.creating = false;
                            p.draft = TextEdit::default();
                            p.draft_invalid = false;
                        },
                    ),
                ],
            );
        } else {
            actions = actions.child(
                chrome::secondary_action(
                    t("settings.appearance.startup.profiles.new"),
                    self.busy || listing.pinned,
                    move |s: &mut S| {
                        let p = access(s);
                        p.creating = true;
                        p.draft_invalid = false;
                    },
                )
                .key("data-profile-new-button"),
            );
            if !listing.pinned && next_name != listing.current.name {
                let expected = next_name.to_owned();
                let next_label = if next_name == "default" {
                    t("settings.appearance.startup.profiles.default").to_owned()
                } else {
                    next_name.to_owned()
                };
                let restart_label = t("settings.appearance.startup.profiles.restart")
                    .replace("{name}", &next_label);
                actions = actions.child(
                    chrome::secondary_action_tx(&restart_label, self.busy, move |s: &mut S, tx| {
                        if data_profiles::relaunch(&expected) {
                            crate::platform::close_reason::arm(
                                crate::platform::close_reason::CloseCause::DataProfileRelaunch,
                            );
                            tx.quit();
                        } else {
                            access(s).feedback = Some((
                                t("settings.appearance.startup.profiles.restartError").to_owned(),
                                true,
                            ));
                        }
                    })
                    .key("data-profile-restart-button"),
                );
            }
            actions = actions.child(
                chrome::server_action_icon_button(
                    "refresh-cw",
                    t("settings.appearance.startup.profiles.refresh"),
                    self.busy,
                    move |s: &mut S| {
                        if let Some(wake) = &refresh_wake {
                            access(s).start_list(wake);
                        }
                    },
                )
                .key("data-profile-refresh"),
            );
        }
        body = body.child(actions);

        if self.draft_invalid {
            body = body.child(rune_theme_codenomad::feedback::inline_error(t(
                "settings.appearance.startup.profiles.invalidName",
            )));
        }
        if listing.pinned {
            body = body.child(
                row().full_width().child(
                    text(t("settings.appearance.startup.profiles.pinned"))
                        .text_role(TextRole::Small)
                        .role("status")
                        .wrap(),
                ),
            );
        }
        if let Some((message, is_error)) = &self.feedback {
            body = body.child(if *is_error {
                rune_theme_codenomad::feedback::inline_error(message)
            } else {
                text(message)
                    .text_role(TextRole::Small)
                    .role("status")
                    .wrap()
            });
        }

        Some(disclosure(body))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn profiles() -> rune::Runtime<DataProfiles> {
        let mut state = DataProfiles::default();
        state.fixture_dev(true);
        let listing = state.listing.as_mut().unwrap();
        let mut other = listing.profiles[0].clone();
        other.name = "work".into();
        other.is_default = false;
        other.created_at_ms = Some(1_600_000_000_000);
        other.last_used_at_ms = Some(1_700_000_000_000);
        for suffix in ["1111111111111111", "2222222222222222"] {
            other.id = format!("scope:work-{suffix}");
            other.scope_dir_name = Some(format!("work-{suffix}"));
            other.selectable = false;
            listing.profiles.push(other.clone());
        }
        let mut rt = rune::Runtime::new(
            state,
            |state, cx| {
                chrome::render(cx, true, None, |_| {
                    state.view(None, |s: &mut DataProfiles| s).unwrap()
                })
            },
            (760.0, 900.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    }

    #[test]
    fn audit_prefs_delete_distinguishes_profiles_with_the_same_name() {
        fn dialog(node: &serde_json::Value) -> Option<&str> {
            if node["role"] == "alert-dialog" {
                return node["name"].as_str();
            }
            node["children"].as_array()?.iter().find_map(dialog)
        }
        let mut rt = profiles();
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("work (1111111111111111)") && tree.contains("work (2222222222222222)")
        );
        let mut title = |key: &'static str| {
            rt.update(|_, tx| tx.focus(key, true));
            rt.frame(0.02);
            rt.key(rune::Key::Enter.into());
            rt.frame(0.02);
            let name = dialog(&rt.accessibility_json())
                .expect("delete confirmation")
                .to_owned();
            rt.update(|state, _| {
                state.dismiss_overlay();
            });
            rt.frame(0.02);
            name
        };
        assert_ne!(
            title("data-profile-delete-scope:work-1111111111111111"),
            title("data-profile-delete-scope:work-2222222222222222")
        );
    }

    #[test]
    fn audit_prefs_data_profiles_show_creation_and_last_use() {
        let render = |locale| {
            crate::strings::with_locale(locale, || profiles().accessibility_json().to_string())
        };
        let tree = render("en");
        assert!(tree.contains("created ") && tree.contains("last used "));
        let french = render("fr");
        assert!(french.contains("créé le ") && french.contains("utilisé le "));
        assert!(french.contains("sept") && french.contains("2020"));
        assert!(french.contains("nov") && french.contains("2023"));
    }
}
