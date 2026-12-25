# Integrations

An integration gives OpenCode's agents new tools, while an [extension](extensions.md) adds a panel to CodeNomad.

## What you can add {#integration-scopes}

| To get | Add it | Use it |
| --- | --- | --- |
| Control of an application, such as Blender | [**Add an integration…**](#integration-rows) | **Status → Plugins** |
| An OpenCode plugin | [**Add a plugin…**](#plugin-sources) | **Status → Plugins** |
| Tools from an MCP server | [OpenCode's configuration](#mcp) | **Status → MCP Servers** |
| Skills and commands of your own | OpenCode's configuration | [`@`](#skills) and [`/`](#commands) in the message field |

Unlike extensions, these are not sandboxed: they run on the computer where OpenCode runs, with your rights, subject to OpenCode's permissions.

## Add an integration {#integration-rows}

1. In **Status → Plugins**, open **+** and choose **Add an integration…**.
2. Pick one from the reviewed list, choose the scope and select **Install**. Some work only as **Global**.
3. If its line offers **Install in Blender**, or the name of another application, [install the application part](#application-installation).
4. With a document open in the application, choose **Attach** to link the conversation to it.

The integration's **…** menu shows its connection, documentation, updates and removal. To unlink the conversation, select the attached document: the application stays open and other conversations keep their link.

## Install the application part {#application-installation}

Some integrations also need a part inside the application. Choose **Install in application…**, **Update application…** or **Reinstall in application…** in the **…** menu, then confirm.

It is installed on the computer where OpenCode runs, which may not be yours. It is not possible when OpenCode runs in WSL.

If the result is uncertain, check the application before you try again.

## Add or remove a plugin {#plugin-sources}

1. In **Status → Plugins**, open **+** and choose **Add a plugin…**.
2. Enter an npm package, such as `name` or `name@1.2.3`, or a Git repository, such as `github:owner/repo`.
3. Keep **Global**, or choose **Project** for this folder only, then select **Add**.

A plugin's code runs with your rights inside OpenCode: add only code you trust. A **Project** plugin runs whenever that folder is opened in OpenCode.

To add a local plugin, declare it in OpenCode's configuration file.

To remove one, open the menu beside its name and choose **Remove from Global** or **Remove from Project**. Removal can interrupt conversations that use it, and a **Global** removal affects other projects too.

## Turn a plugin on or off {#plugins}

In **Status → Plugins**, use the **Global** or **Project** switch. A project setting wins over the global one.

The menu beside a packaged plugin offers **Check updates for …**, then **Update …**. An update applies to every project that uses the package.

If the state looks wrong, use **Refresh plugin controls**. Hovering the name shows where the plugin comes from and why it failed.

## MCP servers {#mcp}

1. Add the server to OpenCode's configuration, as described in the [OpenCode MCP documentation](https://opencode.ai/v2/docs/mcp-servers/).
2. Open **Status → MCP Servers** and use its switch to connect or disconnect it.

Disconnecting does not remove or uninstall the server. Other clients working in the same folder see the change.

For a server marked **Sign in required**, choose **Sign in** and finish in your browser. For **Client registration required**, correct the server's configuration.

## Attach skills {#skills}

Type `@` and choose a skill to attach it to your next message; remove it before sending if you change your mind. The list holds the skills OpenCode finds for the conversation's folder. To write one, see [OpenCode skills](https://opencode.ai/v2/docs/skills/).

## Custom commands {#commands}

Type `/`, choose your command and add its arguments. To write one, see [OpenCode commands](https://opencode.ai/v2/docs/commands/). If a new skill or command is missing, [reload the configuration](opencode.md#maintenance): this can interrupt work in progress.
