use super::*;

#[test]
fn small_height_workspace_without_git_owner_reaches_last_row_and_hoisted_menu() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "files-no-git-owner");
        ui.panel = true;
        ui.tree.activate(true);
        let read = ui.tree.take_refresh().pop().unwrap();
        let long_name = format!("{}.txt", "long-name-".repeat(12));
        let mut rows: Vec<Entry> = (0..40)
            .map(|i| {
                let name = format!("file{i:02}.txt");
                Entry {
                    path: name.clone(),
                    name,
                    kind: EntryKind::File,
                    absolute_path: None,
                    directory_identity: None,
                    size: None,
                    modified_at: None,
                }
            })
            .collect();
        rows.push(Entry {
            path: long_name.clone(),
            name: long_name.clone(),
            kind: EntryKind::File,
            absolute_path: None,
            directory_identity: None,
            size: None,
            modified_at: None,
        });
        assert!(ui.tree.complete(read, Ok(rows), Ok));

        let mut rt = shell_runtime(ui);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        rt.update(|s, _| {
            s.git.owner = None;
        });
        rt.set_viewport((1000.0, 200.0), 1.0);
        let settle_shell = |rt: &mut Runtime<State>| {
            for _ in 0..20 {
                rt.update(|s, tx| {
                    crate::shell::sync(s);
                    crate::files::view::poll_actions(s, tx);
                });
                rt.frame(0.025);
            }
        };
        settle_shell(&mut rt);

        assert!(rt.state.git.owner.is_none());
        assert!(accessible(&rt.accessibility_json(), "git-panel").is_some());

        rt.update(|_, tx| tx.focus("file-row-file00.txt", true));
        rt.frame(0.02);
        rt.key(KeyEvent {
            key: Key::End,
            mods: Mods::NONE,
        });
        settle_shell(&mut rt);

        let prefix = format!("workspace-actions:{long_name}");
        rt.click(&format!("{prefix}:pinned:preview"));
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .map(|target| target.path.as_str()),
            Some(long_name.as_str())
        );
        rt.click(&format!("{prefix}:pinned:preview"));
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());

        rt.click(&format!("{prefix}:trigger"));
        settle_shell(&mut rt);
        rt.click(&format!("{prefix}:item:copy-path"));
        settle_shell(&mut rt);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some(long_name.as_str())
        );

        http.quiet().await;
    });
}
