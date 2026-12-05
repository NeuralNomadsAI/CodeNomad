use codenomad_client::panel_scripts::transient_inventory_error;
use rune::Tx;

use super::{After, Catalogue, import, settled};
use crate::State;

/// Follows the window's backend and session, settles what was asked and runs the panels.
pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let wake = s.wake.clone();
    if let crate::Screen::Launcher(launcher) = &s.screen {
        s.panel_scripts.attach(launcher.project_backend().as_ref());
    }
    let ready_to_list = s.shell.visible(1)
        && !crate::shell::launcher_replaces_project(s)
        && (s.conversation_stream_connected
            || (s.loading_from_connected_workspace && !s.stream_offline)
            || s.screen
                .launcher()
                .is_some_and(|launcher| !launcher.authentication_required));
    let mut changed = false;
    let customizing = s.status_services.customize.popover_open;
    let host = &mut *s.panel_scripts;
    if !customizing {
        host.section_open = false;
    }
    if !host.section_open {
        host.forget_pending();
        host.invalidate_solid();
    }
    if ready_to_list && !host.list_demanded {
        host.revalidate();
    }
    host.list_demanded = ready_to_list;
    #[cfg(not(target_arch = "wasm32"))]
    let session = host
        .backend
        .as_ref()
        .map(|backend| backend.session.clone())
        .filter(|session| !session.is_empty());
    #[cfg(not(target_arch = "wasm32"))]
    let followed = *host.session.borrow() != session;
    #[cfg(not(target_arch = "wasm32"))]
    if followed {
        *host.session.borrow_mut() = session.clone();
    }
    if let Some(listed) = host.listing.as_ref().and_then(settled) {
        host.listing = None;
        if host.listed {
            host.list_failed = !matches!(listed, Some(Ok(_)));
            if matches!(&listed, Some(Err(error)) if transient_inventory_error(error)) {
                let delay = host.next_list_retry_delay();
                host.list_retry_at = Some(now + delay);
            }
            if let Some(Ok(packages)) = listed {
                host.list_retry_at = None;
                host.list_retry_failures = 0;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    host.list_generation = host.list_generation.wrapping_add(1);
                    host.failed_loads.retain(|id, failed| {
                        !failed.retry_once
                            && packages.iter().any(|package| {
                                package.enabled
                                    && &package.id == id
                                    && package.digest == failed.digest
                            })
                    });
                    host.panels.retain(|id, running| {
                        packages.iter().any(|package| {
                            package.enabled && &package.id == id && package.digest == running.digest
                        })
                    });
                    if host.active.as_ref().is_some_and(|id| {
                        !packages
                            .iter()
                            .any(|package| package.enabled && &package.id == id)
                    }) {
                        host.active = None;
                    }
                }
                host.packages = packages;
            }
            changed = true;
        }
    }
    if let Some(listed) = host.cataloguing.as_ref().and_then(settled) {
        host.cataloguing = None;
        host.catalogue = match listed {
            Some(Ok(packages)) => Catalogue::Listed(packages),
            _ => Catalogue::Failed,
        };
        changed = true;
    }
    if let Some(done) = host
        .changing
        .as_ref()
        .and_then(|(_, receive)| settled(receive))
    {
        let done = done.unwrap_or(Err("panelExtensions.error"));
        let after = host.changing.take().map(|(after, _)| after);
        host.error = done.err();
        match after {
            Some(After::CloseReview) if done == Err("panelExtensions.zip.conflict") => {
                host.close_review();
            }
            Some(After::CloseReview) if done.is_ok() => {
                host.close_review();
                host.query = rune::edit::TextEdit::default();
            }
            Some(After::CloseRemoval) if done.is_ok() => host.removal = None,
            _ => {}
        }
        #[cfg(not(target_arch = "wasm32"))]
        if done.is_ok() {
            host.failed_loads.clear();
        }
        host.revalidate();
        host.list(&wake);
        changed = true;
    }
    if let Some((stale, result)) = host
        .solid_read
        .as_ref()
        .and_then(|(stale, rx)| Some((*stale, settled(rx)?)))
    {
        host.solid_read = None;
        if !stale {
            host.solid = Some(result.unwrap_or(Err(())));
        }
        changed = true;
    }
    if customizing && host.section_open && ready_to_list {
        if host.solid.is_none() && host.solid_read.is_none() && host.can_review() {
            host.read_solid(&wake);
            changed = true;
        }
        changed |= import::settle(host);
    }
    if ready_to_list && host.backend.is_some() && host.listing.is_none() && host.changing.is_none()
    {
        if !host.listed || host.list_retry_at.is_some_and(|due| now >= due) {
            host.list(&wake);
        } else if let Some(due) = host.list_retry_at {
            tx.wake_at(due);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        changed |= super::runtime::poll_panels(s, session.clone(), followed, now, tx);
        let locale = crate::settings::app_locale(s);
        let dark = rune_theme_codenomad::layout::dark();
        changed |= super::detached::poll_detached(s, session, locale, dark, tx);
    }
    changed
}
