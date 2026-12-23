# Missions

A Mission keeps an objective, a coordinator conversation, tasks and their results together. Open **Missions** in the right panel.

The **Missions** tab appears when the current workspace supports it. If the list fails to load, choose **Retry**.

## Show or hide Missions {#activation}

In **Customize right panel**, check **Missions** to show the tab or uncheck it and confirm to hide it. This also turns Missions off on the connected CodeNomad server: agents lose the Mission tools, and no turn or scheduled run starts until you check it again. Runs missed meanwhile then happen once. Nothing is deleted or paused. If the change fails, the tab keeps your visibility choice. **Reset** only resets the layout.

## Create a Mission {#create}

Paired clients use the same form and controls.

Choose **Create mission** to open the form. It replaces the tree until you choose **Create** or **Cancel**. A confirmed creation selects the Mission; a refused creation leaves the form editable.

Ask an agent in any project conversation, including a subagent or scheduled run, to prepare a separate one-time or scheduled Mission. Its conversation stays unchanged; a new coordinator is the default. Keep the owning CodeNomad backend available. Explicitly requesting **Start automatically** authorizes that new Mission's first start; recovery reads the original result. Agents can also list, save, pause, resume and delete the scheduled Missions of this project, including those you created in the editor. An unconfirmed action keeps its original request for read-only status recovery.

### Configuration {#saved-briefs}

Agents can read every Mission in the project, including yours, from any owned conversation. Read-only project views cover tasks, results, cleanup, scheduled passages and source choices; browsing never starts or retries work.

Agents can also diagnose scheduling, prepare its settings while preserving explicit OFF, and resume a confirmed partial edit with its original request.

For one-time Missions, agents can start, resume, pause gracefully, interrupt immediately, stop, edit, delete, resume coordination after failure or request a missing report. This includes Missions you created, with the same admission and revision checks as the panel. Deletion follows your managed-session deletion preference unless explicitly overridden. Unconfirmed controls and cleanup keep their original identity; agents read the saved status before explicitly continuing a confirmed partial action.

**Configuration** optionally loads a saved objective, notes, playbook and agents/models choices. Its name supplies the editable title. Check the filled fields before creating.

Agents can read, save, replace or rename, remove and repair saved configurations, including saving an existing Mission's instructions. They can also change global or playbook-specific profile defaults, restore inheritance, reset invalid preferences, and change the task-conversation deletion preference. The library and these preferences apply across the CodeNomad profile's projects. Project subagent depth supports 1–10 or **Inherit**, including repair of an empty configuration block. Each change checks the last-read value and preserves intervening human edits.

**Save configuration**, in the footer beside **Cancel** and **Create**, names and saves a reusable configuration. It includes **Start automatically**; scheduling is chosen separately. Use the Missions gear to open **Settings**, then choose **Missions** for the saved-configuration library. Removing a configuration keeps existing missions and conversations.

To replace a saved configuration, use its name and choose **Replace**. If several share that name, load the one you want to replace first. A new name saves a separate copy while the library has room.

### Objective, Title and Notes {#mission-instructions}

- **Objective**: the result you want and how to check it.
- **Title**: the name in the tree. For a blank Mission it follows the objective's first sentence, up to 60 characters; you can edit it.
- **Notes**: optional context, constraints or additional instructions for the agents. Keep information needed to do the work here, rather than UI settings.

### Options and playbook {#playbooks}

**Playbook** selects the coordinator's working method: Flexible mission, Debugging, Exploration, Product delivery or Compare two models. [Playbooks](playbooks.md) describes their roles and steps.

The playbook guides the agents within their native permissions. Commits, pushes, pull requests and issue-tracker changes require an explicit request for that action in the objective or Notes.

### Subagent depth {#profiles}

**Subagent depth** is a project setting for all its OpenCode conversations. Choose **Inherit** or a depth from 1 to 10; this choice is saved immediately. The picker shows **Inherit ({depth})** when the effective inherited depth is known. Its **ⓘ** shows the observed effective depth, nesting permissions and configuration paths.

The subagent-depth information identifies its effective source under **OpenCode configuration file:**.

Saving a project depth also enables subagents to delegate within that depth, overriding General restrictions from other configuration files where supported. **Inherit** removes the added rule. Saving does not reload OpenCode or change running conversations.

### Agents and models {#agents-models}

Expand **Agents and models** to edit one **Agent** / **Model** / **Thinking** row per role. The summary keeps the requested choices visible when folded. Creation starts from the defaults in **Settings → Missions**; changes in the form apply to this Mission.

Set defaults for **All missions** or a particular playbook. Each change saves immediately. Model lists follow the conversation selector’s visibility and favorites settings; a saved model outside the list stays selected.

**Compare two models** requires different models for A and B; changing Thinking alone does not make a different model. The blind judge uses the coordinator's model unless you choose another one. Using A or B as judge can bias the comparison.

[Scheduling a Mission](missions.md#native-scheduling) requires an explicit agent and model for the coordinator and every playbook role.

### Start automatically {#automatic-start}

**Start automatically** is outside Scheduling and off by default. Leave it off to create a paused Mission, then use ▶ **Start** in the header. Turn it on to request Start after creation is confirmed, with the ordinary checks and automatic scheduling preparation.

If a one-time Mission’s automatic start is unconfirmed, use **Check status** on the created Mission before retrying.

### Coordinator autonomy {#coordinator-goal}

Missions continue while tasks advance, without a round limit. The coordinator waits for reporting sub-Missions and pauses after five turns without progress. Use the Mission controls to resume. A Mission left with only scheduled sub-Missions stays active without new turns.

## Scheduling {#daily-schedules}

A Mission with a repeating schedule or an event stays one row in the list: each launch replaces the previous one in the same coordinator conversation, and waits while the previous launch is still active. Its detail shows **Launch when**, **Desired state**, the next wake or check, and **Launched passages**. **Past runs** shows the date and outcome of up to 20 past launches, with the failure reason under unsuccessful runs when recorded. With **Start automatically** off, it is created paused. **Edit selected mission** opens an inline editor; the next launch uses the saved changes. **Delete selected mission…** removes its scheduling first. Use the [toolbar controls](#controls-recovery) to pause, resume or stop the Mission.

### Criteria {#native-scheduling}

In the creation form, choose **Schedule** under **Launch when**. The first criterion is **Schedule**, starting on **Every day** at `09:00` (`0 9 * * *` in **Cron expression**).

Choose a recurrence shortcut (**Every day**, **Every N hours**, **Every N minutes**, **Selected weekdays** or **Day of each month**) to fill **Cron expression**, or edit **Cron expression** directly (**Advanced (cron)**). **Day of each month** skips months that do not have the chosen day. **Once, at a date** launches the mission a single time, at the **Date** and time you enter, in the schedule's time zone; it cannot be combined with an event condition. **Saved time zone (IANA)** is always shown for a schedule and starts with the detected local time zone, or `UTC` if detection fails.

**Add a criterion** adds another schedule row. Use a row’s type selector to choose between **Schedule** and event criteria; switching types resets that row’s fields. Use ↑ and ↓ to reorder rows and the trash button to remove a row. Keep at least one criterion.

Scheduling runs while the CodeNomad server is running and OpenCode is available.

### Events and combinations {#scheduling-conditions}

For **Repository activity**, press the provider button to cycle through GitHub, GitLab and Gitea, and the event button to cycle through opened or merged pull/merge requests and new issues. Enter the forge hostname in **Git** and `owner/repository` in **Repository**. **Author (optional)** accepts names such as `dependabot[bot]`.

Forge checks use `gh`, `glab` or `tea` on the computer that runs the CodeNomad server, including with every window closed; public repositories can use anonymous access. Self-hosted forges require a CLI signed in to that host. Separate GitHub criteria cover new pull requests, issues, notifications and Dependabot alerts. Notification and alert checks use signed-in `gh`, with [notification access](https://docs.github.com/en/rest/activity/notifications) or [alert read access](https://docs.github.com/en/rest/dependabot/alerts). Notifications preserve read status; alerts include fixed or dismissed items. Leave **GitHub repository (optional)** empty to follow account-wide notifications.

For **New commits on a local branch**, type the local repository directory in **Repository** and the branch name in **Branch**. For **New commits on a remote branch**, cycle the provider, then fill in **Git**, **Repository** (`owner/repository`) and **Branch**. For **Explicit files change**, enter one project-relative path in **Relative file paths (one per line)**. This is a single-line field: pasted line breaks are stripped. Add a separate criterion for each file.

- **or** combines adjacent schedules, or adjacent events.
- **if**: events after schedules are their conditions. At each scheduled time, one of those events must have changed since that schedule's saved checkpoint.

Events at the beginning can launch a passage on each new occurrence; event-only schedules created in the form poll every 15 minutes (stored schedules may use another cadence). The first scheduled check establishes the baseline, so changes before that check become part of the baseline without launching. The checkpoint advances when a launch is triggered, so a failed launch does not re-fire for the same event. Passages do not overlap.

### Counts and history {#scheduling-limits}

**Coordinator session** defaults to **New session**. A programmed Mission reuses its coordinator conversation across launches. Choose **Existing session** to pick an eligible root conversation from the opened checkout; the Mission uses that conversation's Location. Launches use the configured agent, model and Thinking; the conversation keeps its transcript and permissions. Mission controls also affect work already in the selected conversation. Several Missions can use the same conversation: they work there one at a time. When a launch comes due while the previous one is still at work or paused, it waits for its end.

You can ask an agent to prepare the schedule using its current root conversation. Passages wait for the conversation to be idle.

A saved policy that the editor cannot represent stays under **Stored scheduling policy** until you explicitly replace it. A saved Mission that had an end date, a launch limit or a token budget comes back paused, and its notes say which limits no longer apply.

In **Followed conversations**, use **Add conversation** and choose a conversation, for an immediate Mission. Before choosing **Start**, change a selection or use its × button to remove it.

A remote branch check reads the repository you entered directly, without a local fetch. Several commits between checks produce one passage.

## Follow the tree and read results {#tracking}

The chevron expands or collapses a Mission's tasks. Clicking a row selects the Mission or task; actions for that selection stay in the header. A Mission without tasks has no chevron. **Filter missions** filters Missions as they load, newest first.

The eye toggles **Summary** in the central reader and follows your selection while pressed. Select the mission and choose **Open conversation** for its coordinator, or select a task and choose **Open the task's conversation** when available. Conversation mode also follows your selection. Each mode turns the other off. Click the active button again to stop following. **More actions** (⋯) contains the applicable interruption, save-configuration and edit commands.

At the top of the reader, **Node view** shows the Mission as a graph: one node per task, with an arrow from each task to those that depend on it. Tasks linked to no other come last. Nodes appear and change state as the Mission runs. Click a node to read its task, or a sub-Mission node to see its own graph. From a task, **Node view** brings you back to the graph. The view changes nothing in the Mission.

Selection, expanded sections and the reader belong to each project tab and restore with it. Duplicate tabs can read different reports or keep a report in one and the conversation, a file or a web preview in another. Opening or closing a reader changes only that tab; Mission work and completion acknowledgements remain shared within the window.

Missions and the selected Mission’s tasks load automatically. If a refresh fails, the last list stays visible. Choose **Retry** to refresh it.

### Colours and states {#status-colours}

The flag shows the Mission's state; its chevron carries its tasks' attention state. A recurring entry uses a repeat icon.

| Colour and shape | Meaning |
| --- | --- |
| Red | An open question or permission needs your answer. Select the asking Mission or task to open the interruption dock. |
| Yellow | Native work was observed running. |
| Orange pause symbol | Paused until you resume the Mission. |
| Orange warning triangle | Interrupted, with an action to continue. |
| Green | A Mission, task or successful scheduled run awaits review in this window. |
| Accent hourglass | **Waiting for scheduled run**: the next wake is confirmed. The accent follows your palette. |
| Accent icon alone | Prepared Mission or a task that has not started. |
| Neutral | Reviewed completion or stopped schedule; read the status text. |

Select a green Mission or task, click or sweep green task icons, or use **Mark as read** on the chevron's context menu. For **Successful run to review**, explicitly select the recurring row in the active window or use **Mark as read**. Its icon returns to waiting while scheduling remains active, otherwise neutral. New results arriving on an already selected row stay unread.

Retiring a task keeps its history.

### Questions and decisions {#questions}

The coordinator is instructed to settle questions itself and record its choices. It may ask you once before the first task of a one-time mission, then only if your objective or **Notes** request it. Answer through the interruption dock. Select a decision task to read its report outcome and **Summary**, plus **Recommended next moves** and **Evidence** when provided. A completed task without a current report shows **Done** and, if available, a **Coordinator note**. [Playbooks](playbooks.md) explains those workflows.

### Progress and summary {#briefings}

Open **Summary** in the central reader to follow recorded achievements, reported obstacles and the coordinator's final summary, or choose **Open conversation** to message the coordinator directly.

## Context and results {#context-flow}

A new Mission or scheduled passage has its own plan. Put useful previous results into its Objective or Notes, or ask the coordinator to find them.

### Search earlier conversations {#context-search}

While CodeNomad is running, agents can search saved conversations in this project. Ask explicitly when earlier conclusions matter; a separate Mission does not automatically inherit another conversation's full context.

## Closing CodeNomad and restarting services {#lifetime}

Closing a project or every window does not stop Missions: the CodeNomad server goes on with their rounds and schedules. When the server itself stops, an agent already at work finishes its round, then Missions go on once the server is back; scheduled runs missed meanwhile happen once. What you paused or stopped stays that way.

If you go back to a version of CodeNomad from before Missions ran in its server, they return as they were at the update, normally paused: check them, then resume those that should go on.

A running one-time Mission keeps assigning its tasks and delivering their reports while no CodeNomad window has the project open. Environment variables and permission settings changed in CodeNomad apply to those conversations again once the project is open.

## Pause, Stop and unconfirmed actions {#controls-recovery}

⏸ **Pause** lets active conversations finish their current steps. New work and scheduled launches wait until you choose ▶ **Resume**. **Interrupt now** requests immediate interruption. Tool effects may continue after an interruption; inspect partial results.

■ **Stop mission permanently** ends the current run and marks the Mission as **Stopped** after confirmation. During a scheduled passage, it also removes active schedules, cancelling future launches.

Between passages, ■ **Stop scheduling permanently** asks for confirmation, then removes the schedule and keeps the Mission in the list.

Keep an unconfirmed action's original request: while a native schedule or editor view is open, CodeNomad rereads it automatically until it settles and automatically retries only an exact recorded partial preparation. Use **Check status** for one-time Mission controls, and **Refresh mission map** for ordinary one-time creation when offered; do not create a replacement to bypass uncertainty.

An interrupted or failed one-time Mission can offer **Recover interrupted mission**. Eligible tasks offer missing-report recovery.

## Edit, delete and conversation cleanup {#cleanup}

Task-conversation cleanup is a one-time Mission option. Native schedule deletion retains conversations.

Choose **More actions → Edit selected mission**. The creation form opens with the saved title, objective, notes, parent, playbook, agents, models and thinking levels. You can add, change or remove scheduling. **Start automatically** controls future launches between runs. The coordinator keeps its conversation. Choose **Save** to update the same Mission.

Stop work before deleting it. **Delete selected mission…** asks for confirmation, then removes a one-time Mission; **Don't ask again** skips the question until you turn **Confirm before deleting a mission** back on in **Settings → General**. Schedule deletion closes future launches first.

To also remove eligible task conversations, enable **Deleting a mission also deletes its task conversations** in **Settings → Missions**. Coordinators, reused or shared conversations and conversations whose ownership cannot be established are kept. **Conversation cleanup** shows remaining cleanup and explicit retries. Removing a saved configuration keeps the Mission.
