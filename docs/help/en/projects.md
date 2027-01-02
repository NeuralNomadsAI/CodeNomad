# Projects and worktrees

- A project is a folder you opened in a CodeNomad tab. Its conversations read and change the files in that folder.
- A worktree is a second copy of a Git repository's files, in its own folder and on its own branch. Conversations in different worktrees can work at the same time without touching each other's files.

## Open a project {#open-project}

In an empty tab, do one of these:

- Under **Browse**, choose the computer, pick a folder and choose **Open**.
- Choose a project under **Recent tabs**.
- Choose **Clone repository** to copy one from a Git address.
- Choose **Temporary tab** to [try something without a folder](#temporary-workspaces).

To get an empty tab, choose **+** or press Ctrl+N (Cmd+N on macOS).

When you choose a server under **Browse**, you see its folders, not those of your device. See [Open a remote project in a tab](remote-access.md#remote-project-tabs). **Clone repository** and **Temporary tab** then work on that server too.

### Find a conversation after a move {#moved-conversation}

If an agent moves the conversation to an open project or one of its worktrees, choose **Open conversation** to continue in that project's tab. If you see **Browse for a folder**, open the destination folder itself and select the conversation. Your unsent draft and attachments stay in the original tab.

### Clone a repository {#clone-repository}

Enter the **Repository URL**, check the **Destination folder** that CodeNomad suggests, then choose **Clone**.

The option **Remove the destination folder first if it already exists.** deletes everything in that folder. Leave it off if you are not sure.

### Details about recent tabs {#recent-details}

- **Search recent tabs** filters by name or path. The list keeps the last 200.
- **Recent tabs** updates a project's time when you open it, switch to or create a conversation, or send a message in it.
- For a project that is already open, click its row to open a second tab, or choose **Open** to go to the first one.
- **Open elsewhere** means the project is also open outside this window.
- **Project actions** offers **Rename workspace** and **Remove from recent**. Removing deletes no file and no conversation.

## Use the new tab launcher {#new-instance-launcher}

To open a recent project or a SideCar without leaving your tab, right-click or long-press **+**, or click the small arrow in its corner. From the keyboard, focus **+** and press Alt+Down. Type to filter, use the arrow keys, then Enter. Esc closes the launcher. In a tab of a saved server, it lists that server's projects and SideCars and opens them there.

## Give each conversation its own worktree {#select-create-worktree}

Do this before you let two agents change the same repository.

1. Choose **New session**.
2. Near the message field, open the worktree selector. **Workspace** is your original folder.
3. Choose **+ Create worktree**, enter a **Name**, then **Create and use worktree**.
4. Send your request. Repeat for each task that runs in parallel.

To use an existing worktree, choose it in the same list.

### Details and limits {#worktree-details}

- The name is also the branch. A new branch starts from the latest commit of the conversation's current worktree, so the repository needs at least one commit. An existing branch is used as it is, unless it is already checked out elsewhere.
- Uncommitted changes stay where they are; the new worktree does not get them.
- New worktrees go in `.codenomad/worktrees` inside the repository.
- A conversation moves together with its subsessions, and only while none of them is working.
- If your project is a folder inside a repository, Git must track that folder before you can create a worktree.
- **Worktree to browse** in [Files](files.md#browse-workspace) only changes what you read, not where a conversation works.

## Remove a worktree {#remove-worktree}

1. In the worktree selector, choose **Delete worktree** on its row.
2. Leave **Force delete (discard local changes)** off unless you accept losing them.
3. Confirm.

The folder is deleted, including files that Git ignores such as `.env`, and there is no undo. Its conversations move back to **Workspace**.

Deletion is refused while the worktree has uncommitted changes (unless forced), has a working conversation or a running terminal, or is open in another tab. If a program still uses the folder, close editors, terminals and watchers, then try again. **Copy sanitized** copies the error to share it; read it first.

## Close a project tab {#close-stop}

Choose the tab's close button, or press Ctrl+W (Cmd+W on macOS). Your conversations keep running and your files stay. Open the folder again to find them. To stop an agent, use **Stop session** in its conversation.

Unsent text and attachments come back when you reopen the folder in the same window, for the last 16 closed projects.

## Restore remote tabs {#restore-remote-tabs}

With **Restore previous state** on, tabs from other servers come back with your drafts.

- If a server does not answer, its tab waits. Choose **Retry** when it is back.
- If the pairing expired, paste a fresh link in **New pairing link**, then choose **Connect**.
- **Server not found** means that the saved server is gone.

Before you send something again, check the conversation: it may have arrived the first time.

## Temporary tabs {#temporary-workspaces}

Choose **Temporary tab** to work in an empty folder that CodeNomad creates, without Git. When you close it, choose:

| Choice | What happens |
| --- | --- |
| **Keep** | The folder and conversations stay, and the project joins **Recent tabs**. |
| **Discard** | Its conversations, files and drafts are deleted. There is no undo. |
| **Cancel** | The tab stays open. |

A temporary tab you never used is discarded without asking. **Keep as project** in the tab's menu keeps it at any time. **Discard** is refused while a conversation is working or the folder is open elsewhere.

## Initialize Git or work without it {#initialize-git}

Without Git, or in a folder that is not a repository, you can still talk to agents and read and edit files. Worktrees, changes and commits need both: see [Initialize Git](files.md#initialize-git).
