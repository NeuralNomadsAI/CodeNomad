use crate::{State, strings::t};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

pub(in crate::shell::sidebar) struct WorktreeOption {
    pub(in crate::shell::sidebar) value: String,
    pub(super) host_directory: String,
    pub(super) service_directory: Option<String>,
    pub(in crate::shell::sidebar) label: String,
}

pub(in crate::shell::sidebar) fn worktree_filter_options(s: &State) -> Vec<WorktreeOption> {
    let Some(inventory) = crate::git::worktrees_inventory(s) else {
        return Vec::new();
    };
    let root_label = t("sessionList.worktree.workspace");
    let mut used_labels = HashSet::from([t("sessionList.worktreeFilter.all").to_owned()]);
    let mut out = Vec::with_capacity(inventory.trees.len());
    for tree in inventory.trees.iter().filter(|tree| !tree.missing) {
        let value = tree
            .service_directory
            .clone()
            .unwrap_or_else(|| tree.directory.clone());
        let base_label = if tree.slug == "root" {
            root_label.to_owned()
        } else {
            tree.label.clone().unwrap_or_else(|| tree.slug.clone())
        };
        let label = if used_labels.insert(base_label.clone()) {
            base_label
        } else {
            let disambiguated = format!("{base_label} ({})", tree.slug);
            used_labels.insert(disambiguated.clone());
            disambiguated
        };
        out.push(WorktreeOption {
            value,
            host_directory: tree.directory.clone(),
            service_directory: tree.service_directory.clone(),
            label,
        });
    }
    out
}

pub(in crate::shell::sidebar) fn worktree_matches_dir(opt: &WorktreeOption, dir: &str) -> bool {
    !dir.is_empty()
        && (codenomad_client::same_server_path(dir, &opt.host_directory)
            || opt
                .service_directory
                .as_deref()
                .is_some_and(|svc| codenomad_client::same_server_path(dir, svc)))
}

fn worktree_dir_key(path: &str) -> Option<(bool, String)> {
    codenomad_client::server_path_comparison_key(path)
        .map(|key| (path.starts_with('/'), key.into_owned()))
}

pub(super) fn build_worktree_label_map(
    options: &[WorktreeOption],
    project_path: Option<&str>,
) -> HashMap<(bool, String), String> {
    let mut labels = HashMap::with_capacity(options.len().saturating_mul(2) + 1);
    for opt in options {
        if let Some(key) = worktree_dir_key(&opt.host_directory) {
            labels.entry(key).or_insert_with(|| opt.label.clone());
        }
        if let Some(svc) = opt.service_directory.as_deref()
            && let Some(key) = worktree_dir_key(svc)
        {
            labels.entry(key).or_insert_with(|| opt.label.clone());
        }
    }
    if let Some(root) = project_path
        && let Some(key) = worktree_dir_key(root)
    {
        labels
            .entry(key)
            .or_insert_with(|| t("sessionList.worktree.workspace").to_owned());
    }
    labels
}

pub(super) fn worktree_label_for_dir(
    worktree_labels: &HashMap<(bool, String), String>,
    dir: &str,
) -> String {
    // A conversation in a subfolder belongs to the nearest checkout containing it.
    if let Some((posix, key)) = worktree_dir_key(dir) {
        let mut folder = key.as_str();
        loop {
            if let Some(label) = worktree_labels.get(&(posix, folder.to_owned())) {
                return label.clone();
            }
            let Some((parent, _)) = folder.rsplit_once('/') else {
                break;
            };
            folder = parent;
        }
    }
    dir.to_owned()
}

pub(super) fn hash_worktree_options(options: &[WorktreeOption]) -> u64 {
    let mut hasher = DefaultHasher::new();
    options.len().hash(&mut hasher);
    for opt in options {
        opt.value.hash(&mut hasher);
        opt.host_directory.hash(&mut hasher);
        opt.service_directory.hash(&mut hasher);
        opt.label.hash(&mut hasher);
    }
    hasher.finish()
}
