# Panel extensions

An extension adds a tab to CodeNomad's right panel, while an [integration](integrations.md) gives OpenCode's agents new tools.

## Find an extension {#browse}

Open **Customize right panel**, expand **Extensions** and use **Search extensions**. The list holds your installed extensions and the [online catalogue](https://github.com/NeuralNomadsAI/CodeNomad-Panels).

## Install one {#install}

1. Choose **Install…** on a catalogue entry, or **Install from ZIP…** for a package you got elsewhere.
2. Check the author, repository and permissions.
3. Select **I trust this package and its author**, then **Install**.

A new extension is turned on for all projects.

An extension runs someone else's code, and neither its listing nor the author name proves who wrote it. When you can, compare its SHA-256 with one published by a source you trust.

## Desktop and web {#rune}

Extensions work in the desktop app and in the web client. In the desktop app, **Detach to floating window** moves one out of the right panel, and **Reattach to panel** brings it back.

## Turn one on or off {#activate-scope}

Use the checkbox of the extension in **Customize right panel**. It applies to every project on the server you are connected to, not only to your device. **Reset** restores the layout and leaves extensions as they are.

## Update or remove {#replace-remove}

- **Change version…**, or a ZIP with the same ID, replaces the extension after a new review. Its settings are kept.
- **Remove…**, then **Confirm removal**, deletes the extension with its settings and its notes.

A panel that comes with an OpenCode integration or plugin updates itself when the newer version has the same author and repository and asks for no new permission. If an extension behaves unexpectedly, turn it off first.

## What an extension can do {#permissions-sandbox}

An extension runs in a sandbox with no direct access to your files, network, credentials or OpenCode. It only gets what the review lists, all at once when it is on. Agents and skills that it adds are different: they go into OpenCode's global configuration and work outside the sandbox, in OpenCode's own apps too.

The sandbox is not a guarantee: a hostile extension can still disrupt the app, so never give it secrets. One that may read image prompts could pass them on.

Adding text to the message box never sends it.

### Issues, pull requests and notes {#work-items}

- Issues and pull requests come from the project's `upstream` remote, or else `origin`, read with your signed-in `gh`, `glab` or `tea`. Public repositories on github.com, gitlab.com, codeberg.org and gitea.com can be read without them. CodeNomad stores no token.
- When an extension asks for a worktree, CodeNomad asks you first, then moves the conversation and its subagents there. A `pr-N` branch has no upstream: push with your usual Git command.
- Notes are kept on the server, per project, and need Git. Clones and worktrees of the same repository share them.

## Create images with the Design extension {#design}

**Design** is an extension for making images with an agent and reviewing them side by side.

1. [Connect a provider](providers.md#images) that offers an image model.
2. [Install **Design**](#install), open its tab and choose **Open the Design conversation**.
3. Describe what you need and send it. The agent asks a few questions, says how many images it will make, then makes and reviews them.

Images are saved in `.codenomad/design/` of the project folder. CodeNomad keeps them out of Git; to commit one, use `git add -f`.

Undoing a turn or overwriting an image can lose files: copy the ones you want to keep elsewhere.

### Design conversation {#design-conversation}

Each project folder or worktree has its own. Opening it sends nothing. **New Design conversation** starts over with an empty light table. Use a model that accepts images, so that the agent can see what it made.

### Light table {#design-light-table}

The **Light table** shows the images of the displayed conversation, newest first. Select one to see it larger and at small sizes, or use **Compare** for two side by side.

**Start from**, **Refine**, **Variants**, **Save to project…** and the other actions only write a request in the message box. Nothing is generated until you send it. **Images per turn** goes from 1 to 4, 3 by default.

### Use it without CodeNomad {#design-without-codenomad}

While Design is on, its agent and skills are ordinary files in OpenCode's global configuration, so OpenCode's terminal and desktop app have them too, even with CodeNomad closed. Turn Design off to remove them. CodeNomad keeps a file you edited and stops updating it, and your own `design` agent or `design-*` skills win.

On a computer without CodeNomad, copy the [Design content folder](https://github.com/NeuralNomadsAI/CodeNomad-Panels/tree/main/design/opencode), with its `NOTICE.md` and licence, into a project's `.opencode/` folder or `~/.config/opencode/`, then choose the **design** agent.

The agent and skills adapt [Open Design](https://github.com/nexu-io/open-design) (Apache-2.0) and [taste-skill](https://github.com/Leonxlnx/taste-skill) (MIT). The extension reuses code from the MCP Assets extension (MIT).
