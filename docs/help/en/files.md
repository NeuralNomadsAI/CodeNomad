# Files and Git

The **Files** right-panel tab combines checkout browsing, local changes and commit history. Selecting a row is separate from opening its central reader.

## Browse a checkout {#browse-workspace}

1. Open **Files** and choose **Workspace**.
2. Select **Worktree to browse** when you want a different checkout; expand folders as needed.
3. Click a file row to select it. Use its eye action to open or close the central preview, even without an active session. Closing the preview returns to the project view; starting or selecting a conversation closes it.
4. Use **Refresh** if the visible snapshot needs rechecking.

| Mode | Reads | Effect on the conversation |
| --- | --- | --- |
| Workspace | Files in the browsed checkout | No session move or branch checkout |
| Changes | Index and working-tree changes | Git mutations happen only through explicit actions |
| Commits | Paginated commit history and revision contents | Read-only history; no checkout |

Expanded folders survive mode changes. Visible Workspace folders pick up files created, edited, renamed or deleted on the backend host by themselves, at most once every five seconds during continuous activity; collapsed folders and other worktrees are reread only when you show them.

Gitignored files and folders stay visible by default. Turn on **Settings → Advanced → Respect .gitignore files** to hide them from Workspace and `@` file search. `.ignore` rules (including `!` negations) always apply to `@` file search and override `.gitignore` when both match.

Row actions include **Copy path** and, where the client supports opening backend paths, file-manager/editor/terminal actions such as **Open with default application**, **Show in folder**, **Open in file manager** and **Open terminal here**. Actions can move into **More actions for {name}** when space is limited; the file or folder name replaces `{name}`. A remote browser cannot assume a server path is a local-device path; see [Remote Control](remote-control.md). On Android, attaching device files and saving attachments or diagnostics open Android's native system file picker (Storage Access Framework).

Workspace `.mmd` files open as diagrams. Use **Show source** to edit and **Show diagram** to preview the current draft; Save remains explicit. The same [Mermaid formats and limits](conversations.md#mermaid) apply.

Workspace `.html` and `.htm` files open as a rendered preview. Use **Show source** to edit and **Preview HTML** to see the current draft. The preview stays offline: it loads no external or sibling files, and links inside it do not leave the page.

## Search text in files {#search-file-contents}

1. Open **Files** and choose **Workspace** on the folder or worktree you want to search. This works even without an active session.
2. Enter a single line of literal Unicode text in **Search in files…** (spaces are preserved, up to 512 bytes) and toggle **Match case** when needed.
3. Press **Enter** or choose **Search** to run the search. Choose **Cancel** while searching to stop it.
4. Select a result row to open that file in the source reader at the matching 1-based line.

Results count matching lines (up to 100 lines per search), rather than individual occurrences within a line. Each row highlights matched spans inside a 400-byte line excerpt budget (which can expand to fit a longer first match); an excerpt may still be shortened even when the search itself is not truncated. When the scan budget or the 100-line limit stops the search early, CodeNomad shows a truncation notice.

Opening a result keeps your composer draft, unsaved file drafts, the Workspace file tree, and the search results intact when you close the reader. Use **Back to files** to return to the file tree while keeping your results available under **Show results**, or **Clear search** to clear the query and results. If the connected server does not support text search or is busy, CodeNomad reports that text search is unavailable without falling back to a local scan. In-file search (**Ctrl/Cmd+F** inside an open file) stays separate.

## Edit source and save safely {#edit-save}

1. Open a Workspace text file with its eye action.
2. For Markdown, choose **Show source** to edit, or **Preview Markdown** to read the rendering.
3. Edit and choose **Save**, or press **Ctrl/Cmd+S** while the editor has focus. Change or clear **Save file** in [Keyboard shortcuts](shortcuts.md).
4. If the file changed externally, review the overwrite confirmation; choose **Cancel** to keep your draft without overwriting that change.

If the desktop app opens a draft recovery window, use **Copy** to keep each listed edit before closing it.

Save writes the actual file in the browsed checkout, including a linked worktree; it does not send a prompt or stage/commit the edit. The conflict dialog says **File was modified by the agent. Overwrite agent's changes?**; treat any external writer's changes with the same care. Save checks the file version before replacing it; if a change is detected while saving, the save is refused and your draft is kept so you can **Refresh** or **Save** again.

With **Restore previous state** enabled, reopen the same file in the same project and checkout after restarting the desktop app to recover your draft. If the file changed on disk, CodeNomad keeps the draft and flags the conflict. The original changes only when you explicitly save. Each desktop window retains up to 32 file drafts, with a total limit of 256 KiB. Closing a window proceeds with an unsaved file draft; edits that could not be preserved open in a separate recovery window with **Copy**. **Refresh** asks before discarding a draft.

Closing the reader with its trailing close button returns to the conversation; the composer remains available below the reader. Hiding the panel with **Right panel**, or a window too narrow for it, leaves the reader open with the freed width; showing the panel again keeps it as it was. Changing session/worktree clears the selected reader, not a promise to save its draft. Opening a browser preview replaces the reader; opening a file returns that view to chat mode.

On Windows, macOS and Linux, choose **Floating window** in the reader toolbar to read the document while chatting in the main window. Choose **Dock in conversation** or close the document window to return the reader to the chat and keep your draft without saving. Closing a floating web preview closes that preview. The document window hides when you switch project tabs and reappears when you return if the reader is still open.

Reader replacement and closure affect only the current project tab. Duplicate tabs can read different files or keep a file beside chat/web/Mission content. Source/rendered choice, editor selection and scroll survive tab switches while their in-memory target/model is retained. Files mode is restored per tab; diff and wrap preferences remain shared.

The source reader remembers word wrap across files and project tabs, and restores it with the saved window state.
Reopening a recently viewed source file in the same project tab restores its selection and scroll position.
The first visible source line stays in view when the file refreshes or the reader is resized.

## Read-only and bounded previews {#preview-limits}

In the rendered Markdown preview, select a details summary to expand or collapse its contents. Details start collapsed unless marked `open` in the file. Relative-path links open the linked file in the reader, and external `http`/`https` and `mailto` links open in your system browser.

1. Open an image, binary file or historical change with the eye action.
2. For a diff, use **Switch to split view** / **Switch to unified view**, word wrap and unchanged-region controls as needed.
3. Close the reader to return to chat.

| Content | Available behavior |
| --- | --- |
| Workspace text, including Markdown source | Editable with explicit Save |
| Workspace `.html` / `.htm` | Offline rendered preview; **Show source** edits |
| Workspace image | Read-only preview. Use **+** and **−** to zoom, drag to pan, or select **Fit to window** to reset. |
| Other binary content | Read-only unavailable-preview fallback |
| Changes/Commits text diff | Read-only comparison, not an editor for either side |
| Git image diff | Before/After images from the exact compared revisions |

Preview reads are bounded; large/unsupported content may be unavailable rather than loaded without limit. Historical images never substitute the current worktree file. Open the file with an appropriate external application where available, without changing its revision just to obtain a preview.

## Stage, unstage and commit {#stage-commit}

1. Choose **Changes** and inspect **Staged Changes** and **Changes**.
2. Use **Stage file** / **Unstage file**, select several rows for the corresponding selected-files action, or drag rows between the sections.
3. Enter a message at the top of **Staged Changes**, then choose **Commit**.

Use **Replace** to amend the commit and branch shown next to it. **Replace** skips Git commit hooks and is unavailable on a detached HEAD. If HEAD changes, CodeNomad refreshes the checkout and keeps your commit-message draft. Review the refreshed target before choosing **Replace** again.

Tabs open at a worktree’s root and its subfolders share the same Git index. If staged changes lie outside the opened folder, **Commit** is refused. Open the checkout root to review and commit them.

Collapsed section headers remain drop targets. Collapsing sections or changing modes preserves their state and the commit-message draft. A long section shows its first 200 files, then a line such as **480 files not shown** with **Show 200 more** to reveal the next ones in place; section counts remain full totals, and the current, previewed and selected files stay shown. Shift-click ranges cover shown rows only, so a bulk action never includes a file you cannot see. Staging/unstaging changes the index in the browsed worktree; committing records staged content only. Unstaging does not discard the worktree edit.

Each worktree keeps its own commit-message draft. Staged discard confirmation includes affected unstaged edits even when the whitespace filter hides them.

Review staged files before committing, especially when agents or another client also write there.

## Read commit history {#commit-history}

1. Choose **Commits** and select a commit to read its message and changed files.
2. Use **Filter loaded commits…** to filter the loaded set, or **Load older commits** to fetch another page.
3. Open a changed file with its eye action.

Text history compares the commit with its first parent (or an empty base for a root commit) and keeps HEAD and session placement unchanged. The filter searches only the commits already loaded. Refresh to start from current history after new commits; existing pagination retains its starting history snapshot.

## Whitespace and line endings {#whitespace-line-endings}

1. Open **Settings → Advanced → Hide whitespace-only changes**.
2. Turn it off if you need to inspect unstaged whitespace-only edits omitted from Changes.
3. Review the actual diff and staged content before committing.

The setting is on by default. Its main effect is hiding qualifying unstaged tracked text modifications from the Changes list, counts, selection, bulk staging and drag actions. Hidden files remain unstaged. Staged files remain visible, as do untracked, added/deleted/renamed and binary files.

Git’s list detection can ignore inner whitespace, CRLF-only changes and added or removed final newlines. With **Hide whitespace-only changes** on, the diff reader ignores indentation and trailing spaces or tabs. With it off, CodeNomad compares untrimmed lines: replacing a trailing space with a tab marks the line as changed. Stage and Commit act on the actual content regardless of the display preference.

The diff reader normalizes line endings and strips an initial byte-order mark before comparing lines, regardless of the whitespace setting. If only those bytes changed, CodeNomad shows a note instead of highlighting lines. Inspect the file bytes when exact differences matter.

## Initialize Git {#initialize-git}

1. Open **Changes** or **Commits** in a folder that is not a repository.
2. Choose **Initialize Git**; it runs immediately without confirmation.
3. Wait for the project/session refresh, then stage and commit explicitly when ready.

Initialization creates `.git` in the explicitly opened folder; it does not initialize a parent directory or create a first commit. If Git is missing on the backend, directory-only conversations and Workspace browsing remain possible, but initialization and Git operations are unavailable. See [Projects](projects.md).
