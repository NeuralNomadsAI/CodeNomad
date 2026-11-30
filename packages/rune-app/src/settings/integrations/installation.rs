use super::{format_template, host_action_key};
use crate::{backend::Backend, strings::t};
use codenomad_client::settings::integrations::{
    self as api, InstallOutcome, IntegrationError, IntegrationFamily, IntegrationScope,
    IntegrationView,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct ScopeChoices(BTreeMap<String, IntegrationScope>);

impl ScopeChoices {
    pub(crate) fn get(&self, entry: &IntegrationView, project_available: bool) -> IntegrationScope {
        if entry.family == IntegrationFamily::Native || !project_available {
            return IntegrationScope::Global;
        }
        self.0
            .get(&entry.id)
            .copied()
            .unwrap_or(IntegrationScope::Global)
    }

    pub(crate) fn set(&mut self, id: &str, scope: IntegrationScope) {
        self.0.insert(id.to_owned(), scope);
    }
}

pub(crate) enum Install {
    Catalog {
        id: String,
        name: String,
        scope: IntegrationScope,
    },
    Host {
        entry: Box<IntegrationView>,
        action: &'static str,
    },
}

impl Install {
    pub(crate) fn catalog(entry: &IntegrationView, scope: IntegrationScope) -> Option<Self> {
        (entry.installable()
            && (entry.family != IntegrationFamily::Native || scope == IntegrationScope::Global))
            .then(|| Self::Catalog {
                id: entry.id.clone(),
                name: entry.display_name.clone(),
                scope,
            })
    }

    pub(crate) fn host(entry: &IntegrationView) -> Option<Self> {
        Some(Self::Host {
            entry: Box::new(entry.clone()),
            action: host_action_key(entry)?,
        })
    }

    pub(crate) fn is_catalog(&self) -> bool {
        matches!(self, Self::Catalog { .. })
    }

    pub(crate) fn applies(&self, entries: &[IntegrationView], project_available: bool) -> bool {
        match self {
            Self::Catalog { id, scope, .. } => entries.iter().any(|entry| {
                entry.id == *id
                    && entry.installable()
                    && (*scope == IntegrationScope::Global
                        || (project_available && entry.family != IntegrationFamily::Native))
            }),
            Self::Host { entry, .. } => entries.contains(entry),
        }
    }

    pub(crate) fn prompt(&self) -> (&'static str, String, &'static str) {
        match self {
            Self::Catalog { name, scope, .. } => {
                let scope_label = t(match scope {
                    IntegrationScope::Global => "instanceServiceStatus.plugins.scope.global",
                    IntegrationScope::Project => "instanceServiceStatus.plugins.scope.project",
                });
                let mut message = format_template(
                    "integrations.install.confirm",
                    &[("name", name), ("scope", scope_label)],
                );
                if *scope == IntegrationScope::Project {
                    message.push('\n');
                    message.push_str(t("instanceServiceStatus.plugins.sources.projectWarning"));
                }
                (
                    t("integrations.install.title"),
                    message,
                    t("integrations.catalog.install"),
                )
            }
            Self::Host { entry, action } => (
                t(action),
                format_template(
                    "integrations.installHost.warning",
                    &[
                        ("app", &entry.app.name),
                        ("name", &entry.display_name),
                        (
                            "version",
                            entry
                                .status
                                .as_ref()
                                .map_or("", |status| status.version.as_str()),
                        ),
                    ],
                ),
                t(action),
            ),
        }
    }

    pub(crate) async fn send(
        self,
        backend: &Backend,
        workspace: &str,
        directory: &str,
    ) -> InstallReply {
        match self {
            Self::Catalog { id, scope, .. } => InstallReply::Catalog(
                super::catalog_receipt::install(backend, workspace, directory, &id, scope).await,
            ),
            Self::Host { entry, .. } => InstallReply::Host(
                api::install_host(backend, workspace, directory, &entry.id).await,
            ),
        }
    }
}

pub(crate) enum InstallReply {
    Catalog(Result<String, IntegrationError>),
    Host(Result<InstallOutcome, IntegrationError>),
}

impl InstallReply {
    pub(crate) fn notice(&self) -> (&'static str, bool) {
        match self {
            Self::Catalog(Ok(_)) => ("integrations.message.installRequested", false),
            Self::Catalog(Err(IntegrationError::Code(code))) if code == "global-only" => {
                ("integrations.section.scopeGlobalOnly", true)
            }
            Self::Catalog(Err(_)) => ("integrations.install.error", true),
            Self::Host(Ok(InstallOutcome::Installed)) => {
                ("integrations.installHost.installed", false)
            }
            Self::Host(Ok(InstallOutcome::Updated)) => ("integrations.installHost.updated", false),
            Self::Host(Ok(InstallOutcome::Unchanged)) => {
                ("integrations.installHost.unchanged", false)
            }
            Self::Host(Ok(InstallOutcome::Refused)) => ("integrations.installHost.refused", true),
            Self::Host(Ok(InstallOutcome::Failed)) => ("integrations.installHost.failed", true),
            Self::Host(Err(IntegrationError::Code(code))) if code == "unsupported" => {
                ("integrations.installHost.unsupported", true)
            }
            Self::Host(Err(_)) => ("integrations.installHost.error", true),
        }
    }
}
