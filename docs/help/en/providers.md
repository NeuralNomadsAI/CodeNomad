# Providers and accounts

Connect the services that run your models, then follow what they have left. Sign-ins are saved by the OpenCode server, so they apply to all your projects and to other apps that use it.

## Connect a model or search provider {#connect}

1. With a folder open, open **Settings → Providers**.
2. Under **Models**, choose a provider in **Select provider**, then **Connect**.
3. Pick an **Authentication method** if asked: API key, OAuth or command. For OAuth, use **Open authorization page**, and paste a code only if asked.
4. In a conversation, open the **Model** selector and pick a model.

Do not share the authorization link or code. A connection that comes from an environment variable is read-only here: change the variable instead.

Search providers connect the same way under **Web search**, with an API key.

## Choose which models you see {#models}

- In the **Model** selector, search by name and use **Add to favorites**. Favorites and recent models come first.
- To shorten the list, choose **Manage models** beside a provider and clear the boxes. **Show all** brings them back. Models are only hidden in CodeNomad.
- Some models offer levels of **Thinking**, chosen next to the model. It applies to your next messages.

## Select and manage accounts {#accounts}

You can save several sign-ins for one provider.

- **Add account** (+) adds one.
- **Active account** chooses the one in use.
- **Rename account** and **Remove account** act on the active one.

**Remove account** acts at once, without a confirmation. A change here applies to every project and app that uses this OpenCode server. Removing a sign-in does not delete your conversations or your account at the provider.

### Automatic selection limits {#automatic-selection}

**Auto-select account** appears once a provider has two saved accounts and supports it. CodeNomad then moves to another account as quotas run out.

| Provider | Accounts it can switch between |
| --- | --- |
| OpenAI | Codex subscription sign-ins (not API keys, nor the ChatGPT sign-in without usage figures) |
| OpenCode Go | Go keys, or OpenCode Console sign-ins and keys for Go only |
| Anthropic | OpenCode's Claude Pro/Max sign-in (not the Claude Code one) |
| Google | `gemini-cli` or `antigravity` sign-ins; quota is checked per model family |
| GitHub Copilot | Sign-ins with readable premium requests (not Enterprise) |
| Coding plans | Keys for Z.AI, Zhipu AI, Kimi for Coding and MiniMax |

- It leaves a full account before your next message or after a quota refusal.
- While an agent works, it also leaves an account at 95% of a quota window, or 90% with three or more conversations on that provider. An account you pick yourself above that stays until it is full.
- An account whose remaining quota is unknown can be tried for OpenCode Go, Console, Anthropic and Google.

### After a quota runs out {#quota-restart}

The conversation shows **Quota exhausted**. If the reset is announced within 26 hours, CodeNomad restarts the conversation at that time, and **Cancel** on the notice stops it. Providers in the table above need **Auto-select account** on, which takes two saved accounts; others need nothing.

With **Auto-select account** on and another account free, it switches and restarts at once. If the restart cannot be sent, CodeNomad tries again and shows the notice.

Subagents, Mission conversations, turns you stopped and conversations that moved on are not restarted. After a failure, check the conversation before you send something again.

## Usage, token counts and expired logins {#usage}

**Usage** in the right panel shows the quota windows, reset times and balances reported by the provider of the open conversation. A missing reading does not mean zero use or remaining capacity, and token costs shown under messages are not your bill.

**Settings → Advanced → Provider credit balance** (off by default) adds credit balances.

Google's [Antigravity FAQ](https://antigravity.google/docs/faq/) states that using third-party software with an Antigravity login violates its terms and may lead to account suspension or termination.

### What some providers show {#usage-details}

| Provider | What to know |
| --- | --- |
| OpenCode Console | Requests over 24 hours, 7 days and 30 days, then by model. |
| Free OpenCode models | Your free requests over 24 hours against a reference of 800; the real limit may differ. |
| OpenAI | One ChatGPT sign-in method has no usage figures: choose **View ChatGPT usage**. |
| Claude | `anthropic` reads OpenCode's sign-in. `claude-agent` and `claude-code` read the Claude Code sign-in on the computer running CodeNomad, which may be another account. |
| OpenRouter | **Key Limit** appears only for a key with a spending limit. A custom base URL must be a public HTTPS address. |
| GitHub Copilot | Used and total allowance, or **Unlimited**. |
| Kimi | Five-hour, weekly and monthly caps. |

- For a 401 or 403 from OpenCode Console, check the sign-in, its organization ID and its **Usage > Read** permission.
- For an expired OpenCode Go key, create a new one in [OpenCode Console](https://opencode.ai/console/login) under **Account → Personal API keys**, then connect it again.
- For **Usage is temporarily unavailable.** or **Cannot reach OpenCode Console.**, check the network and refresh.

### Optional usage environment variables {#usage-environment}

Some usage readings need a variable set for the CodeNomad server before it starts. Restart the server after a change.

| Usage | Variable |
| --- | --- |
| Cursor | `CURSOR_ACCESS_TOKEN`, or `CURSOR_TOKEN` |
| Ollama Cloud | `OLLAMA_CLOUD_COOKIE` |
| OpenCode Go (extra usage) | `OPENCODE_GO_WORKSPACE_ID` and `OPENCODE_GO_AUTH_COOKIE` together |
| ZenMux | `ZENMUX_PLATFORM_API_KEY` (not the key used for models) |
| exe.dev | `EXE_DEV_USAGE_TOKEN` |
| Command Code | `COMMAND_CODE_API_KEY`, when no saved sign-in is available |

For Cursor team usage, your account needs permission to read the team dashboard. Keep tokens and cookies out of shell history, screenshots and reports.

## Web-search default and Project override {#web-search}

1. In **Settings → Providers**, open **Web search** and connect a search provider if it needs a key.
2. Choose **Default search** for all projects.
3. Use **For the current project** to override it for one project.

Changes save by themselves. **Disabled** turns search off, **Automatic provider** lets OpenCode pick, and **Default / inherited** keeps what is configured elsewhere. Saving a key does not select it, and keys are shared by all projects. **Disconnect** removes a saved key.

## Voice providers {#voice}

Under **Voice** in **Settings → Providers**, add OpenAI, Gemini or a service compatible with the OpenAI speech API. These are CodeNomad server settings and need no open project. [Voice](voice.md#configure) chooses among them.

## Image generation and storage {#images}

Open **Images** in **Settings → Providers**. Both settings apply to every project.

- **Image generation** is **On, automatic model**. Choose a model, or **Off**. Agents get the image tool only while a connected provider offers an image model.
- **Store images once** keeps one copy of each new attached or generated image instead of one in every message.

Both are experimental OpenCode features, shown only if your OpenCode version has them. If another configuration file takes over, or saving would hide other settings, **Images** tells you which file to change.

To create and refine images in a conversation, see [the Design extension](extensions.md#design).
