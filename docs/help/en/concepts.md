# What is CodeNomad

CodeNomad is an app for running coding agents: you see them all, from every project, on your computer or from your phone. [OpenCode](https://opencode.ai/v2/docs/) runs the agents and CodeNomad gives you the place to work with them.

## CodeNomad and OpenCode {#codenomad-and-opencode}

| | What it does |
| --- | --- |
| **OpenCode** | Runs the agents: talks to the model, reads and changes files, runs commands, stores conversations and provider sign-ins. |
| **CodeNomad server** | Connects the app to OpenCode. It also runs Missions, opens access from your phone and links your chat apps. The desktop app includes it. |
| **CodeNomad app** | What you see, on the desktop, in a browser or on a phone. |

Because OpenCode keeps the conversations, you find the same ones in CodeNomad and in your terminal. Your project files stay on the computer that runs the CodeNomad server. The model provider you choose receives what the agent sends it, as with OpenCode alone. A chat app or voice provider you connect receives what goes through it.

## Four words to know {#four-words}

{{concept-map}}

### Project {#project}

A folder you opened in a CodeNomad tab. You can keep several open, even from other computers. See [Projects](projects.md).

### Conversation {#conversation}

Where you ask an agent for something and follow its work. It has its own agent, model and draft, and it works in one folder. The app also calls it a session. When the agent hands part of the work to another agent, that one gets a subsession, shown under the conversation. See [Conversations](conversations.md).

### Worktree {#worktree}

A second copy of a Git repository's files, in its own folder and on its own branch. Give one to each conversation and two agents can change the same project without getting in each other's way. You then review and merge as usual. See [Give each conversation its own worktree](projects.md#select-create-worktree).

### Mission {#mission}

A goal that takes more than one agent. A coordinator splits it into tasks, hands them out and reports back. A Mission can start now, on a schedule or when something changes. See [Missions](missions.md).

## Which one do I need? {#choose}

| You want to | Use |
| --- | --- |
| Ask a question or change one thing | A conversation |
| Do two tasks at once in the same repository | Two conversations, each in its own worktree |
| Hand over a goal and come back to a result | A Mission |
| Be asked only when you are needed | [Direct](direct.md), or [your phone](remote-control.md) |

Ready? [Get your first answer](index.md#read-this-first).
