# Missions

A Mission is for work too big for one conversation. You give a goal, a coordinator agent splits it into tasks for other agents, and it reports when the work is done.

For example, a Mission "Add offline mode" ran ten tasks, four of them in parallel. It asked for one permission, to run `npm run preview`, and added a fix task when the review found a bug.

## Create a Mission {#create}

1. In the right panel, open **Missions** and choose **Create mission**.
2. In **Objective**, write the result you want and how to check it.
3. Turn on **Start automatically**, then choose **Create**.

Everything else has a default. You can also [set options](#mission-instructions) or [run it on a schedule](#daily-schedules).

You can also ask an agent in any conversation of the project to create a Mission. It starts at once, unless it has a schedule: ask the agent not to start it if you want to check it first. It gets its own conversation, or uses the current one if you ask. Agents can also list, change, pause, resume, stop and delete the project's Missions.

## Start it {#automatic-start}

With **Start automatically** off, which is the default, the Mission waits as **Prepared**. Check it, select it and choose **Start**.

If CodeNomad cannot confirm a creation, choose **Check status** before trying again.

## Follow it {#tracking}

The list shows the newest Missions first; use **Filter missions** to find one. Click a Mission to see its tasks. With it selected:

- **Summary** shows what was achieved, the obstacles and the coordinator's final report.
- **Node view**, at the top of the summary, shows the Mission, tasks, loops and sub-Missions in a pan-and-zoom graph (drag to pan, **Zoom to area** with Shift+drag, **Fit graph**). Use **Copy Mermaid** or **Export SVG** in the header to share the current view. Multi-round loops switch between **Collapsed** and **Expanded**; sub-Missions expand in place or open with breadcrumbs. Click a node to inspect status, verdict, profile and exact assignment message in the side or bottom drawer, edit upcoming steps (title, brief and role), answer pending requests (**Answer**), unblock and resume with a message, request a rerun of completed or failed steps, or queue a short instruction for the coordinator; press Enter or double-click a task to open its full page.
- **Open conversation** shows the coordinator. You can write to it there.
- For a task, choose **Open the task's conversation**.

In Node view, a task being worked on shows "Assigned". "Up next" can start, "Waiting" depends on another task and "Retired" was removed from the plan.

If the list does not load, choose **Retry**.

## Answer it {#questions}

A Mission does not ask you questions along the way unless its **Objective** or **Notes** say so. The coordinator decides, then tells you the important choices at the end.

Its agents can still need a [permission](permissions.md). Select the Mission or the task that waits to open the request, then answer it.

With **Unattended mode** on (in the Mission or schedule editor), a live permission or form request pauses the Mission as waiting for input without interrupting its agents and resumes automatically once answered (unless you pause it manually). When only blocked work remains, it waits for your answer in the drawer with **Unblock & resume**.

A decision task says whether you or the coordinator decided. Select it to read the outcome and the evidence.

## Pause or end it {#controls-recovery}

Use the buttons above the list:

- **Pause** lets the work under way finish and starts nothing new. Choose **Resume** to continue.
- **Interrupt now**, under **More actions**, stops the running conversations at once. Check what they left half done.
- **Stop mission permanently** ends the Mission after you confirm. A scheduled Mission stopped during a run does not launch again.
- **Stop scheduling permanently**, between two runs, ends the schedule. The Mission stays in the list.

Pausing or stopping a Mission also pauses or stops the sub-Missions it launched.

If an action is not confirmed, choose **Check status** instead of creating a replacement. A failed Mission can offer **Recover interrupted mission**.

## Set the options {#mission-instructions}

- **Title**: optional, up to 60 characters. Without one, the list shows the first sentence of the objective.
- **Notes**: context for the coordinator. Put a limit that every task must respect in the **Objective**.
- **Parent mission**: makes this one a [sub-Mission](playbooks.md#sub-missions).

To change a Mission later, choose **More actions → Edit selected mission**, then **Save**.

### Choose a playbook {#playbooks}

**Playbook** is the coordinator's way of working: **Flexible mission** by default, **Debugging**, **Exploration**, **Product delivery** or **Compare two models**. See [Playbooks](playbooks.md).

Tasks are told not to commit, push, open pull requests or change issues unless the **Objective** asks for it. This is an instruction, not a lock: [permissions](permissions.md) decide what agents can do.

### Choose agents and models {#agents-models}

Open **Agents and models** to set the **Agent**, **Model** and **Thinking** level of each role. Its header shows the active selection and, when editing, `current → next` whenever saving would update it.

- Set your defaults in **Settings → Missions**, for **Global** or for one playbook. Fields set to **Inherit** follow the playbook, then **Global**; choose **Freeze choices** to copy the resolved values into this Mission.
- Saving an edited Mission updates future tasks and, when the coordinator uses its own dedicated conversation, updates that conversation when idle. A shared conversation keeps its own selection.
- **Compare two models** needs two different models, and **Model A** and **Model B** do not inherit the global model. The blind judge uses the coordinator's model unless you choose another.

### Save a configuration {#saved-briefs}

**Save configuration** keeps the objective, notes, playbook, agents and **Start automatically**, not the schedule. **Choose a configuration** fills the form with one.

To update one, save under the same name and choose **Replace**. Remove them in **Settings → Missions**.

### Limit subagent depth {#profiles}

In **Settings → Missions**, **Subagent depth** sets how many levels of subagents agents can launch. It applies to all OpenCode conversations of the project, not only to Missions.

Choose **Inherit** or a number up to 10. The choice is saved at once and running conversations do not change. A number also lets General subagents launch their own up to that depth, even where another configuration file forbids it. The information button shows the depth in effect and the files involved.

## Run it on a schedule {#daily-schedules}

A Mission can run again and again, or when something changes in a project.

1. In the form, choose **Schedule** under **Launch when**. The schedule starts as every day at 09:00.
2. Change the schedule, turn on **Start automatically**, then choose **Create**.

With **Start automatically** on, the Mission waits for its first date. With it off, it is created paused.

It stays one line in the list and keeps one coordinator conversation. Select it to see the next launch, **Past runs** (the last 20, with why one failed), **Pause**, **Resume** and **Edit selected mission**.

The computer and the CodeNomad server must be running. See [what keeps running](#lifetime).

### Choose when it launches {#native-scheduling}

The choices are **Every day**, **Every N hours**, **Every N minutes**, **Selected weekdays**, **Day of each month**, **Once, at a date** and **Advanced (cron)**.

- Check **Saved time zone (IANA)**: it starts with your local one.
- **Day of each month** skips months without that day.
- **Once, at a date** cannot be combined with an event.
- **Add a criterion** adds another schedule or event.

### Launch on an event {#scheduling-conditions}

In the type of a criterion, choose an event:

- **Explicit files change**: files of the project, one path per line, up to 128.
- **New commits on a local branch** or **New commits on a remote branch**.
- **Repository activity**: a new or merged pull request (merge request), or a new issue, on GitHub, GitLab or Gitea.
- **New GitHub pull request**, **New GitHub issue**, **New GitHub notification** or **New Dependabot alert**.

Events alone are checked every 15 minutes. An event placed after a schedule is its condition ("if"): at each date, the Mission launches only if something changed. Criteria of the same kind are joined by "or".

The first check only records where things stand, so earlier changes do not launch anything.

To read a forge, CodeNomad uses `gh`, `glab` or `tea` on the computer running the server. Public repositories on github.com, gitlab.com, codeberg.org and gitea.com can be read without them. GitHub notifications and Dependabot alerts need a signed-in `gh` with access to them.

### Runs, waiting and limits {#scheduling-limits}

Under **Coordinator session**, **New session** gives the Mission its own conversation. **Existing session** uses one of the project's, which keeps its history, model and permissions. Missions that share a conversation take turns.

- Runs never overlap. A launch due while the Mission is working or paused waits for that run to end.
- Launches missed while the server was stopped happen once. Dates passed while you paused it are skipped, except a single launch.
- Each launch plans the work again and keeps the tasks left unfinished.

A schedule the form cannot show appears as **Stored scheduling policy** and stays unchanged until you replace it.

## Understand the marks {#status-colours}

The line of a Mission says where it stands: "In progress", "Paused", "Prepared", "Waiting for scheduled run", "Interrupted", "Completed", "Failed" or "Stopped". A scheduled Mission has a repeat icon.

To clear the mark of a finished task, select it or choose **Mark as read**.

## Read the reports {#briefings}

**Summary** lists the recorded achievements, the reported obstacles and the final report. A scheduled Mission adds **Past runs**.

## When a Mission pauses itself {#coordinator-goal}

There is no limit on the number of rounds. CodeNomad pauses a Mission when you interrupt its coordinator, or after five turns without progress. After a failed turn it tries again 1, 4, 16 and 64 minutes later, then pauses. Choose **Resume** to continue.

## Give it earlier context {#context-flow}

A new Mission does not know your other conversations. Put what matters in **Objective** or **Notes**.

### Ask agents to search past conversations {#context-search}

While CodeNomad is running, agents can search the saved conversations of the project. Ask for it when earlier conclusions matter.

## What keeps running {#lifetime}

Missions go on when you close a project or every window, as long as the computer stays on. **Settings → General → Keep the computer awake while CodeNomad is running** also keeps it from sleeping between scheduled runs.

When the CodeNomad server stops, an agent already at work finishes its turn. The Mission goes on when the server is back, and what you paused or stopped stays so. For going back to an earlier version, see [Updates](updates.md).

## Delete a Mission {#cleanup}

Select it and choose **Delete selected mission…**, then confirm. This stops its work and also removes its sub-Missions. **Don't ask again** skips the question until you turn **Confirm before deleting a mission** back on in **Settings → General**.

Its conversations are kept. To delete those CodeNomad created for it, subsessions included, turn on **Deleting a mission also deletes its task conversations** in **Settings → Missions**. A conversation you chose yourself, or that another unfinished Mission uses, is kept.

## Show or hide Missions {#activation}

In **Customize right panel**, turn **Missions** off and confirm. This turns Missions off on the server: nothing is launched and agents lose the Mission tools. Nothing is deleted. Turn it on again to continue where you were.
