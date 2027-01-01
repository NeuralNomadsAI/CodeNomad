# CodeNomad

CodeNomad is an app for working with OpenCode agents. Keep several projects and conversations open side by side, on your computer, in a browser or from your phone.

[Download CodeNomad](download.md)

{{tour-video}}

## Get your first answer {#read-this-first}

1. [Install CodeNomad](install.md) and open it. If OpenCode is missing, install it from **Settings → OpenCode**.
2. In the empty tab, choose **Browse** and pick your project's folder.
3. Open **Settings → Providers** and [connect a model provider](providers.md#connect).
4. Back in your project, choose **New session**, then pick a model below the message field.
5. Write what you want and press Enter.

The agent works in the folder you opened: it can read and change files and run commands there. To approve edits and commands first, switch the conversation to [Supervised](permissions.md#conversation-mode).

## Already use OpenCode? {#from-opencode}

Open the same folder: your conversations, providers and configuration are already there. CodeNomad uses the same OpenCode service as your terminal, so a conversation started in one continues in the other. It needs OpenCode 2.6.7 or later. See [OpenCode setup](opencode.md) to choose which installation it uses.

## Find what you need {#explore-by-task}

- **Talk to an agent**: [conversations, models, undo and commands](conversations.md)
- **Answer its requests**: [permissions and questions](permissions.md)
- **Check its work**: [files, changes and commits](files.md), [web preview](browser-sidecars.md)
- **Run several agents without conflicts**: [projects and worktrees](projects.md)
- **Find or clean up old conversations**: [history](history.md)
- **Connect models and tools**: [providers](providers.md), [MCP, plugins and skills](integrations.md), [extensions](extensions.md)
- **Make it yours**: [settings](settings.md), [shortcuts](shortcuts.md), [voice](voice.md)
- **Run it on a server**: [standalone server](server.md), [network and TLS](remote-access.md), [security](security.md)
- **Fix a problem**: [troubleshooting](troubleshooting.md), [report a bug](support.md)

## Hand long work to Missions {#missions}

Describe a result once. A coordinator splits the work into tasks, gives them to other agents and reports back. A Mission can run once, on a schedule or when something changes in your project. See [Missions](missions.md) and [Playbooks](playbooks.md).

## Keep working from your phone {#phone-access}

Scan a QR code to connect a phone, a tablet or another computer to CodeNomad running on yours. You can follow conversations, answer questions and send new requests, while the work stays on your computer. See [Remote Control](remote-control.md) and [Mobile access](mobile.md).

## Find your way through long histories {#large-histories}

Search everything said in a conversation, or in the whole project, and jump to any point with the timeline. See [History](history.md).

## What keeps running when you close {#state-and-scope}

- **A tab**: its conversations continue. Open the folder again to find them.
- **The window**: conversations, Missions and connected phones continue.
- **Everything**: choose **Settings → Info → Troubleshooting → Stop server** to stop the CodeNomad server too, then quit. Missions and phone access then wait for the next launch. OpenCode itself keeps running.

## Choose where to use it {#choose-your-client}

- **Desktop app**: does everything, on the computer that holds your projects.
- **Browser**: connects to a computer that runs CodeNomad, without installing anything on yours.
- **Phone**: the [Android or iPhone app](mobile.md), or its browser, connected the same way.
