use super::Ui;

impl Ui {
    pub fn navigate_event(
        &mut self,
        path: &str,
        event: &rune::KeyEvent,
        rtl: bool,
        tx: &mut rune::Tx,
    ) -> bool {
        use rune_theme_codenomad::workspace_tree::{TreeNavAction, TreeNodeState, decode_tree_key};
        let Some(index) = self.rows.iter().position(|row| row.entry.path == path) else {
            return false;
        };
        let row = &self.rows[index];
        let action = decode_tree_key(event, self.rows.len(), Some(index), 10, false, rtl, |r| {
            let current = &self.rows[r];
            let has_visible_children = self
                .rows
                .get(r + 1)
                .is_some_and(|child| child.parent == current.entry.path);
            let parent_row = (current.parent != ".")
                .then(|| {
                    self.rows
                        .iter()
                        .position(|cand| cand.entry.path == current.parent)
                })
                .flatten();
            TreeNodeState {
                is_branch: current.expanded.is_some(),
                expanded: current.expanded == Some(true),
                has_visible_children,
                parent_row,
            }
        });
        match action {
            TreeNavAction::Activate { .. } => {
                if !tx.key_repeat() {
                    self.select(path.into(), row.expanded.is_some());
                }
                true
            }
            TreeNavAction::Expand { .. } | TreeNavAction::Collapse { .. } => {
                if !tx.key_repeat() {
                    self.select(path.into(), true);
                }
                true
            }
            TreeNavAction::Move { row: target, .. } => {
                let next = self.rows[target].entry.path.clone();
                self.focus_row(next, tx);
                true
            }
            TreeNavAction::Consume => {
                let forward = if rtl {
                    rune::Key::Left
                } else {
                    rune::Key::Right
                };
                !(row.expanded.is_none() && event.key == forward)
            }
            TreeNavAction::Ignored | TreeNavAction::SelectAll | TreeNavAction::TypeAhead(_) => {
                false
            }
        }
    }

    fn focus_row(&mut self, path: String, tx: &mut rune::Tx) {
        let key = format!("file-row-{path}");
        tx.focus_when_shown(&key, true);
        rune_theme_codenomad::files_panel::reveal_viewport(tx, "workspace-tree-scroll");
        tx.scroll_into_view_in("workspace-tree-scroll", key);
        self.tree.select(path);
    }
}
