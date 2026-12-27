# Files and Git

Read and edit your project's files, check what agents changed and commit it. Open **Files** in the right panel: **Workspace** shows the files, **Changes** what is not committed yet, **Commits** the history.

## Browse files {#browse-workspace}

1. Choose **Workspace** and open folders.
2. Choose the eye button on a file to read it beside the conversation. Choose it again to close.

To read another worktree, select it under **Worktree to browse**. The conversation stays where it is.

Files and folders have actions such as **Copy path**. In the desktop app, for a project on this computer, you can also open them with your system.

For a remote file, choose **Open a copy**. The desktop app saves it in **Downloads/CodeNomad**. On a phone, the share sheet opens. In a browser, choose **Download a copy**. Edits to the copy leave the original unchanged.

### Details about the file list {#file-list-details}

- Changes made on disk appear by themselves in open folders, at most every five seconds. **Refresh** checks now.
- Files ignored by Git are shown. To hide them, turn on **Settings → Advanced → Respect .gitignore files**.

## Search text in files {#search-file-contents}

In **Workspace**, type in **Search in files…** and press Enter. Choose a result to open the file at that line. **Back to files** keeps your results, which **Show results** brings back.

The search takes one line of exact text, up to 512 bytes, with **Match case** if you want. It returns up to 100 matching lines and tells you when results are cut short.

## Edit and save {#edit-save}

1. Open a text file. For Markdown, HTML or Mermaid (`.mmd`), choose **Show source**.
2. Edit, then choose **Save** or press Ctrl+S (Cmd+S on macOS). See [shortcuts](shortcuts.md) to change it.

If the file changed on disk meanwhile, CodeNomad asks before overwriting it. Choose **Cancel** to keep your draft and leave the file alone. Saving does not stage or commit anything.

### Details about drafts {#file-drafts}

- In the desktop app, **Floating window** lets you read or edit while you chat. **Dock in conversation** brings the file back.
- With **Restore previous state** on, unsaved drafts return after a restart, up to 32 files and 256 KiB in total.
- If a draft cannot be kept when you close a window, a separate window lets you **Copy** it.
- **Refresh** asks before it discards a draft.

## Preview other files and diffs {#preview-limits}

| File | What you see |
| --- | --- |
| Markdown | A formatted page. [Choose where links open](browser-sidecars.md#links) just as in a conversation. |
| HTML | On desktop and in a browser, a page rendered offline: it loads no other file and its links do not leave it. |
| Mermaid | A diagram, with the [same limits as in replies](conversations.md#mermaid). |
| Image | **+** and **-** zoom, drag to move, **Fit to window** resets. |
| Video | Open the file from a reply or the file list. Press **Play**, drag the playhead or mute the sound. Supported formats depend on your device. |
| Other binary file | No preview. |

Videos load as you watch, even from another computer. After a disconnect, an unchanged video reopens paused where you left off. Other previews are limited to 5 MiB.

If playback fails, choose **Refresh** or, for a local file, **Open with default application**. The Linux app uses GStreamer. For MP4 with H.264 and AAC on Ubuntu, install `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good` and `gstreamer1.0-libav`.

## Review and commit changes {#stage-commit}

**Changes** and **Commits** need an open conversation.

1. Choose **Changes**, then the eye button on a file to read its diff.
2. Choose **Stage file** to put it in the next commit, or drag it to **Staged Changes**. **Unstage file** takes it out without losing your edit.
3. Write a message at the top of **Staged Changes** and choose **Commit**. Only staged content is committed.

To throw a change away, open the file's menu and choose **Discard changes**. This cannot be undone, and a new file is deleted. Discarding a staged file also discards its other edits; the confirmation says so.

Check the staged files before you commit, especially while agents are working.

### Details and limits {#commit-details}

- Select several files with Ctrl or Shift and click (Cmd on macOS) to stage them together.
- **Replace** amends the last commit of the branch shown beside it. It skips Git hooks and needs a branch, not a detached HEAD.
- A long list shows 200 files, then **Show 200 more**. Bulk actions only include files you can see.
- Each worktree keeps its own commit message.
- If your project is a folder inside a repository, **Commit** is refused while files outside it are staged. Open the whole repository to commit them.

## Read commit history {#commit-history}

Choose **Commits**, select a commit, then the eye button on one of its files. Each file is compared with the commit's first parent. Nothing is checked out.

**Filter loaded commits…** searches only the commits already listed. **Load older commits** adds more, and **Refresh** shows new ones.

## Whitespace and line endings {#whitespace-line-endings}

**Settings → Advanced → Hide whitespace-only changes** is on. **Changes** then leaves out unstaged files that differ only in whitespace or line endings, and diffs ignore indentation and trailing spaces. Turn it off to see them. Staged, new, deleted, renamed and binary files are always listed, and commits always use the real content.

Diffs never highlight line endings or a byte-order mark. When nothing else changed, a note says so.

## Initialize Git {#initialize-git}

In a folder that is not a repository, open **Changes** or **Commits** and choose **Initialize Git**. It runs at once, in the folder you opened, and makes no first commit.

This needs [Git installed](install.md#requirements) on the computer that holds your project.
