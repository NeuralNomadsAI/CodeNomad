import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { writeFile } from "node:fs/promises"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { setTimeout as delay } from "node:timers/promises"
import { call, missionRpc, providerDelta, withMissions, writeProviderHook } from "./fixtures/missions-native.mjs"

const task = key => ({ taskKey: key, title: key, brief: `TRAJECTORY_${key.toUpperCase()}: Return bounded native evidence; recurse only within native permissions.`,
  role: "specialist", blockedBy: [], execution: { agent: "trajectory_child", model: { providerID: "fixture", id: "fixture" } } })
const definition = { id: "missions.trajectory.fixture", methods: { inspect: { input: { type: "object" }, output: { type: "object" } } }, events: {} }
const gate = label => console.log(`PASS ${label}`)

async function trajectory(mode) {
  const requests = [], holds = new Map(), deliveries = new Map()
  const compareAssignments = new Map(), runModels = new Set()
  const decision = mode === "wayfinder", compare = mode === "compare"
  let mission, coordinator, coordinatorStep = 0, rootAfterLaunch = false, capture
  let decisionStep = 0, assignment, storeAssignment, journalBefore, humanArtifact
  let compareStep = 0, compareCalls = [], comparison, directory, providerFailure
  const journal = () => {
    const db = new DatabaseSync(path.join(directory, "fixture.db"), { readOnly: true })
    try { return db.prepare("SELECT key,value FROM kv WHERE key LIKE '%codenomad-missions/v2/%' ORDER BY key").all() }
    finally { db.close() }
  }
  const release = key => { holds.get(key)?.(); holds.delete(key) }
  const respond = async (body, response) => {
    const sessionID = response.req.headers["x-fixture-session"], kind = response.req.headers["x-fixture-kind"]
    try {
      const text = JSON.stringify(body.messages ?? [])
      requests.push({ sessionID, kind, body })
      assert(requests.length < 100, "Provider request budget")
      let answer = "Private fixture title"
      if (kind === "primary") {
        const result = id => {
          const content = body.messages.findLast(message => message.role === "tool" && message.tool_call_id === id)?.content
          return typeof content === "string" ? content : content?.map(part => part.text ?? "").join("")
        }
        /** A subagent call's delivered result: the child's final report after the call's launch acknowledgement. */
        const delivered = id => {
          const child = result(id)?.match(/working in the background \(sessionID: (ses_[A-Za-z0-9]+)\)/)?.[1]
          if (!child) return undefined
          const reports = body.messages.map(message => typeof message.content === "string" ? message.content : (message.content ?? []).map(part => part.text ?? "").join(""))
            .flatMap(value => [...value.matchAll(/<(subagent|background-result) (?:kind="subagent" )?sessionID="(ses_[A-Za-z0-9]+)" state="(\w+)"[^>]*>\n([\s\S]*?)\n<\/\1>/g)].map(match => [match[0], ...match.slice(2)]))
            .filter(match => match[1] === child)
          // A report tagged running is intermediate: the child still owns background work.
          const final = reports.findLast(match => match[2] !== "running")
          if (final) deliveries.set(id, { child, intermediate: reports.filter(match => match[2] === "running").length, state: final[2] })
          return final?.[3]
        }
        if (compare) {
          if (sessionID !== coordinator) {
            const role = text.includes("Role: Model A (model-a)") ? "model-a" : text.includes("Role: Model B (model-b)") ? "model-b" : "comparator"
            assert.equal(body.model, role === "comparator" ? "fixture" : role)
            if (role !== "comparator") runModels.add(body.model)
            answer = role === "comparator" ? JSON.stringify(comparison) : "RUN_OUTPUT: 4"
          } else {
            const previous = compareCalls[compareStep - 1]
            const returned = previous && (previous.tool === "subagent" ? delivered(previous.id) : result(previous.id))
            // A background run acknowledges at once: end the round until its report wakes the coordinator.
            if (previous?.tool === "subagent" && returned === undefined) answer = "Awaiting the run's report."
            else {
              if (previous?.reject) {
                assert.match(returned, /byte-identical/)
                assert.deepEqual(journal(), journalBefore, "Unequal-brief refusal leaves the journal unchanged")
              } else if (previous?.tool === "mission_delegate") compareAssignments.set(previous.input.taskKey, JSON.parse(returned))
              else if (previous?.tool === "mission_report") assert.equal(JSON.parse(returned).disposition, previous.input.final ? "finished" : "reported")
              else if (previous?.tool === "subagent") {
                if (previous.id === "launch_judge") compareCalls[compareStep].input.artifact = JSON.parse(returned.match(/\{"version":1[^\n]+\}/)[0])
                else assert.match(returned, /RUN_OUTPUT: 4/)
              }
              answer = compareCalls[compareStep++] ?? "Done"
              assert(compareStep <= compareCalls.length + 1)
              if (answer.reject) journalBefore = journal()
              if (answer.tool === "subagent") {
                answer.input.prompt = compareAssignments.get(answer.taskKey).assignmentPrompt
                if (answer.taskKey === "judge") assert(!/fixture\/model-[ab]/.test(answer.input.prompt), "Judge prompt hides model identities")
              }
            }
          }
        } else if (decision) {
          if (sessionID !== coordinator) {
            // The decision worker returns a brief; only the coordinator asks the human.
            assert.match(text, /Never ask the human yourself/)
            answer = "DECISION_BRIEF: Module owns the boundary and is cheap to undo; Adapter adds a layer. Recommendation: Module."
          } else if (decisionStep === 3 && delivered("launch") === undefined) {
            // A background decision worker acknowledges at once; its brief arrives in a later report.
            answer = "Awaiting the decision worker's brief."
          } else {
            if (decisionStep === 1) { assignment = JSON.parse(result("declare")); journalBefore = journal(); assert(journalBefore.length) }
            if (decisionStep === 2) {
              assert.match(result("unanswered"), /Decision outcome required|Native human answer graph unavailable/)
              assert.deepEqual(journal(), journalBefore, "Refusal leaves every one-time journal row unchanged")
            }
            if (decisionStep === 3) {
              assert.match(delivered("launch"), /DECISION_BRIEF/)
              assert.match(assignment.questionTag, /^\[decision decision [0-9a-f]{8}\]$/)
            }
            if (decisionStep === 4) storeAssignment = JSON.parse(result("declare_store"))
            if (decisionStep === 5) assert.match(result("ask"), /Module/)
            if (decisionStep === 6) {
              const inspected = JSON.parse(result("inspect"))
              humanArtifact = inspected.humanAnswers.candidates.find(item => item.askedBy === "coordinator")?.artifact
              assert(humanArtifact, result("inspect")); journalBefore = journal()
            }
            if (decisionStep === 7) {
              assert.match(result("forged"), /Human decision required/)
              assert.deepEqual(journal(), journalBefore, "A model-written answer records nothing")
            }
            if (decisionStep === 8) assert.equal(JSON.parse(result("decision")).disposition, "reported", result("decision"))
            if (decisionStep === 9) assert.equal(JSON.parse(result("store")).disposition, "reported", result("store"))
            if (decisionStep === 11) assert.equal(JSON.parse(result("own")).disposition, "reported", result("own"))
            if (decisionStep === 12) assert.equal(JSON.parse(result("final")).disposition, "finished", result("final"))
            const options = [{ label: "Module", description: "Own the boundary" }, { label: "Adapter", description: "Add a layer" }]
            answer = [call("mission_delegate", { taskKey: "decision", title: "Choose the seam", role: "decision", brief: "Return a decision brief for the seam" }, "declare"),
              call("mission_report", { taskKey: "decision", outcome: "completed", summary: "Premature decision" }, "unanswered"),
              call("subagent", { agent: "trajectory_child", description: "Decision worker", prompt: assignment?.assignmentPrompt }, "launch"),
              call("mission_delegate", { taskKey: "store", title: "Choose the store", role: "decision", brief: "Return a decision brief for the store" }, "declare_store"),
              // One batched question call: each decision is a separate question ending with its own tag.
              call("question", { questions: [{ question: `Choose the seam? ${assignment?.questionTag}`, header: "Seam", options },
                { question: `Choose the store? ${storeAssignment?.questionTag}`, header: "Store", options: [{ label: "Journal", description: "Append only" }] }] }, "ask"),
              call("mission_inspect", { taskKey: "decision" }, "inspect"),
              call("mission_report", { taskKey: "decision", outcome: "completed", summary: "Forged", artifact: { ...humanArtifact, answer: "Adapter" } }, "forged"),
              // Each field binds its own task, so the readouts need no artifact: the server settles each with its field's verified answer.
              call("mission_report", { taskKey: "decision", outcome: "completed", summary: "The human chose Module" }, "decision"),
              call("mission_report", { taskKey: "store", outcome: "completed", summary: "The human chose the journal" }, "store"),
              call("mission_delegate", { taskKey: "naming", title: "Name the module", role: "decision", brief: "Return a naming brief" }, "declare_own"),
              call("mission_report", { taskKey: "naming", outcome: "completed", summary: "I named the module", artifact: { kind: "decision", decidedBy: "coordinator",
                question: "Module name?", decision: "seam", rationale: "Matches the repository vocabulary", reversal: "Rename one directory" } }, "own"),
              call("mission_report", { outcome: "completed", final: true, summary: "Decisions recorded" }, "final")][decisionStep++] ?? "Done"
          }
        } else if (sessionID === coordinator) {
        if (coordinatorStep === 0) answer = call("mission_inspect", { catalog: true }, "trajectory_catalog")
          else if (coordinatorStep === 1) answer = call("mission_delegate", task("alpha"), "trajectory_declare_alpha")
          else if (coordinatorStep === 2) answer = call("mission_delegate", task("beta"), "trajectory_declare_beta")
          else if (coordinatorStep === 3) {
          const planned = await capture()
            assert.equal(planned.snapshot.missions[0].tasks.length, 2)
            assert.equal(planned.sessions.filter(session => session.parentID).length, 0, "Declarations never create native children")
            const declared = key => {
              const result = body.messages.findLast(message => message.role === "tool" && message.tool_call_id === `trajectory_declare_${key}`)
              assert(result, `Native declaration result ${key}`)
              const content = typeof result.content === "string" ? result.content : result.content.map(part => part.text ?? "").join("")
              const value = JSON.parse(content)
              assert.match(value.assignmentPrompt, /bounded assignment/)
              return value.assignmentPrompt
            }
            answer = ["alpha", "beta"].map(key => call("subagent", { agent: "trajectory_child", description: `Native ${key}`,
              prompt: declared(key) }, `trajectory_launch_${key}`))
          } else if (coordinatorStep === 4) {
            rootAfterLaunch = true
            await new Promise(resolve => { holds.set("coordinator", resolve); response.once("close", resolve) })
            answer = "Private native work launched; await native returns."
          } else if (delivered("trajectory_launch_alpha")?.includes("ALPHA_NATIVE_RETURN") && delivered("trajectory_launch_beta")?.includes("BETA_NATIVE_RETURN")) {
            if (coordinatorStep === 5) answer = call("mission_report", { taskKey: "alpha", outcome: "completed",
              summary: "Alpha returned recursive evidence", evidence: ["ALPHA_NATIVE_RETURN", "LEAF_NATIVE_RETURN"] }, "trajectory_report_alpha")
            else if (coordinatorStep === 6) answer = call("mission_report", { taskKey: "beta", outcome: "completed",
              summary: "Beta returned independent evidence", evidence: ["BETA_NATIVE_RETURN"] }, "trajectory_report_beta")
            else if (coordinatorStep === 7) answer = call("mission_report", { outcome: "completed", summary: "Both ready workstreams completed", final: true }, "trajectory_final")
            else answer = "MISSION_TRAJECTORY_COMPLETE"
          } else { answer = "Awaiting both actual native returns."; coordinatorStep-- }
          coordinatorStep++
        } else {
          const first = requests.filter(item => item.kind === "primary" && item.sessionID === sessionID).length === 1
          const assignment = JSON.stringify(body.messages.find(message => message.role === "user")?.content)
          if (assignment.includes("TRAJECTORY_LEAF")) {
            if (first) await new Promise(resolve => { holds.set("leaf", resolve); response.once("close", resolve) })
            answer = "LEAF_NATIVE_RETURN: bounded recursive helper evidence"
          } else if (assignment.includes("TRAJECTORY_ALPHA")) {
            if (first) answer = call("subagent", { agent: "trajectory_child", description: "Bounded recursive leaf",
              prompt: "TRAJECTORY_LEAF: Return only bounded helper evidence." }, "trajectory_recurse")
            else if (text.includes("LEAF_NATIVE_RETURN")) answer = "ALPHA_NATIVE_RETURN: consumed LEAF_NATIVE_RETURN"
            else {
              // A background launch returns before the leaf: wait (held, so alpha stays observably active)
              // and end this round; the leaf's later `<subagent>` report wakes alpha for its actual return.
              assert(!holds.has("alpha"), "One awaiting round per launch")
              await new Promise(resolve => { holds.set("alpha", resolve); response.once("close", resolve) })
              answer = "ALPHA_AWAITING_LEAF: launched the bounded recursive leaf"
            }
          } else if (assignment.includes("TRAJECTORY_BETA")) {
            if (first) await new Promise(resolve => { holds.set("beta", resolve); response.once("close", resolve) })
            answer = "BETA_NATIVE_RETURN: independent ready work evidence"
          } else throw new Error("Unexpected private native child")
        }
      }
      if (!response.destroyed && typeof answer !== "string") for (const entry of [answer].flat()) {
        assert(body.tools.some(tool => tool.function.name === entry.tool), `Real native tool unavailable: ${entry.tool}`)
      }
      return providerDelta(answer)
    } catch (error) {
      providerFailure = error
      throw error
    }
  }
  await withMissions({
    respond,
    prepare: async ({ root }) => {
      directory = root
      await writeProviderHook(root, { id: definition.id, setup: `
        await ctx.rpc.register(${JSON.stringify(definition)}, { inspect: async () => {
          const tool = (await ctx.tool.list()).find(tool => tool.id === "subagent");
          return JSON.parse(JSON.stringify({ id: tool.id, input: tool.input, options: tool.options }));
        } });
      ` })
      return { update: "disable", snapshots: false, experimental: { subagent_depth: 3 },
        permissions: [{ action: "*", resource: "*", effect: "allow" }, { action: "execute", resource: "*", effect: "deny" }],
        agents: { trajectory_child: { mode: "all", description: "Private bounded recursive fixture", steps: 12,
          permissions: [{ action: "subagent", resource: "*", effect: "allow" }] } },
        providers: { fixture: { models: { "model-a": {}, "model-b": {} } } } }
    },
  }, async ({ client, root, location, signal, proxyPath, missionURL, http, until: waitFor }) => {
    const until = (check, label = mode) => waitFor(() => {
      if (providerFailure) throw providerFailure
      return check()
    }, label)
    const options = () => ({ location, signal })
    const rpc = client.rpc(missionRpc)
    const info = await client.server.info()
    const nativeToolBefore = await client.rpc(definition).inspect({}, options())
    capture = async () => {
      const snapshot = await rpc.snapshot({}, options())
      const active = await client.session.active({}, { signal })
      const sessions = (await client.session.list({ location, limit: 32 }, { signal })).data
      return { snapshot, active, sessions }
    }
    const observedFamily = async missionID => {
      const response = await http({ method: "POST", url: `${missionURL}/panel-page`,
        payload: { source: "activity", missionID } })
      assert.equal(response.statusCode, 200, response.body)
      const result = response.json()
      assert.equal(result.phase, "observed", response.body)
      assert.equal(result.page.next, undefined, "A four-member family fits in one page")
      return JSON.parse(result.page.pieces.map(piece => piece.text).join("")).activity.family
    }
    const quiesced = async label => {
      const idle = async () => !Object.keys(await client.session.active({}, { signal })).length
      await until(idle, `${label}: family quiescence`)
      const seen = requests.length
      await delay(1_500, undefined, { signal })
      assert(await idle(), `${label}: a conversation became active again`)
      assert.equal(requests.length, seen, `${label}: no late wake after the final delivery`)
    }
    try {
      if (mode === "custom") {
        const created = await http({ method: "POST", url: missionURL, payload: { requestId: "trajectory-create", objective: "Observe parallel native children and recursive evidence", template: "custom" } })
        assert.equal(created.statusCode, 200, created.body); mission = created.json().mission; coordinator = mission.coordinatorSessionId
        assert.equal(mission.runState, "prepared"); assert.equal(requests.filter(value => value.kind === "primary").length, 0)
        gate("prepared map creates no model execution")
        const started = await http({ method: "POST", url: `${missionURL}/${mission.id}/control`, payload: {
          requestId: "trajectory-start", expectedRevision: mission.revision, action: "start" } })
        assert.equal(started.statusCode, 200, started.body)
        await until(() => rootAfterLaunch && holds.has("beta") && holds.has("leaf"), "parallel children and leaf reach the provider")
        const during = await capture()
        mission = during.snapshot.missions[0]
        assert.equal(mission.runState, "running"); assert.deepEqual(mission.tasks.map(value => value.blockedBy), [[], []])
        assert(mission.tasks.every(value => value.executionMode.kind === "native" && !value.actorSessionId))
        assert.equal(mission.reports.length, 0)
        const alpha = during.sessions.find(value => value.parentID === coordinator && value.title.includes("alpha"))
        const beta = during.sessions.find(value => value.parentID === coordinator && value.title.includes("beta"))
        assert(alpha && beta, "Real native siblings")
        const leaf = during.sessions.find(value => value.parentID === alpha.id)
        assert(leaf, "Actual native grandchild")
        assert(during.active[alpha.id] && during.active[beta.id] && during.active[leaf.id], "Observe overlap, not just declarations")
        const family = await observedFamily(mission.id)
        assert.equal(family.state, "observed")
        assert.equal(family.members.length, 4)
        assert.equal(family.members.find(value => value.sessionId === leaf.id).parentSessionId, alpha.id)
        assert.equal(family.members.filter(value => value.kind === "ordinary").length, 3)
        assert(family.members.every(value => !value.taskKey), "Observed ancestry never invents task associations")
        gate("independent ready tasks have no artificial blockedBy or manufactured child bindings")
        gate("native declarations create a readable plan without starting child sessions")
        gate("real OpenCode parallel siblings and recursive grandchild active simultaneously")
        gate("owned display route observes four genuine conversations without guessed task associations")
        release("beta")
        // Alpha's recursion is acknowledged at once and alpha holds an awaiting round. Ending that round
        // while the leaf still runs yields an intermediate report.
        await until(() => holds.has("alpha"), "alpha's launch acknowledgement")
        release("alpha")
        await until(async () => !(await client.session.active({}, { signal: AbortSignal.timeout(20_000) }))[alpha.id], "alpha's awaiting round ends")
        assert(holds.has("leaf"), "The leaf still runs when alpha's awaiting round ends")
        release("leaf")
        // Alpha answers only after it actually received the leaf's evidence.
        await until(() => requests.some(value => value.sessionID === alpha.id && JSON.stringify(value.body.messages).includes("LEAF_NATIVE_RETURN")))
        await Promise.all([alpha.id, beta.id, leaf.id].map(sessionID => client.session.wait({ sessionID }, { signal: AbortSignal.timeout(20_000) })))
        const returned = await capture()
        assert.equal(returned.snapshot.missions[0].reports.length, 0)
        assert.equal(returned.snapshot.missions[0].status, "active")
        assert(returned.snapshot.missions[0].tasks.every(value => value.status === "ready"))
        gate("native successful return alone never completes business tasks")
        release("coordinator")
        await until(async () => (await rpc.snapshot({}, options())).missions[0]?.status === "completed")
        await client.session.wait({ sessionID: coordinator }, { signal: AbortSignal.timeout(20_000) })
        await quiesced("custom")
        const after = await capture()
        mission = after.snapshot.missions[0]
        assert(mission.tasks.every(value => value.status === "completed" && value.report.delivery === "coordinator-readout"))
        assert.equal(mission.reports.length, 2, "Task reports exclude the terminal mission readout")
        const messages = await client.message.list({ sessionID: coordinator, limit: { order: "asc", limit: 100 } })
        const toolParts = messages.data.flatMap(message => message.content ?? []).filter(part => part.type === "tool")
        for (const id of ["trajectory_catalog", "trajectory_declare_alpha", "trajectory_declare_beta", "trajectory_launch_alpha", "trajectory_launch_beta", "trajectory_report_alpha", "trajectory_report_beta", "trajectory_final"]) {
          assert.equal(toolParts.find(part => part.id === id)?.state.status, "completed", `Actual native tool completed: ${id}`)
        }
        const consumed = requests.find(value => value.sessionID === coordinator && value.kind === "primary" && JSON.stringify(value.body.messages).includes("ALPHA_NATIVE_RETURN") && JSON.stringify(value.body.messages).includes("BETA_NATIVE_RETURN"))
        assert(consumed, "Provider actually saw both native returns before reports")
        // Each launch is only acknowledged. Alpha's first idle round left its leaf running, so its report is
        // tagged running (intermediate) before the final report carries the return.
        const alphaDelivery = deliveries.get("trajectory_launch_alpha"), betaDelivery = deliveries.get("trajectory_launch_beta")
        assert(alphaDelivery && betaDelivery, JSON.stringify([...deliveries]))
        assert.equal(alphaDelivery.child, alpha.id); assert.equal(betaDelivery.child, beta.id)
        assert.equal(alphaDelivery.state, "completed"); assert.equal(betaDelivery.state, "completed")
        assert(alphaDelivery.intermediate >= 1, "Alpha's leaf-awaiting round is reported as still running")
        assert.equal(betaDelivery.intermediate, 0)
        // The job finished its period, so the metadata says completed while the model-facing tag says running.
        const reports = messages.data.filter(message => message.type === "synthetic" && message.metadata?.source === "subagent" && message.metadata.childID === alpha.id)
        const intermediate = reports.find(message => message.text.includes('state="running"'))
        assert(intermediate?.text.includes("Background work still running:") && intermediate.text.includes(leaf.id), JSON.stringify(reports))
        assert.equal(intermediate.metadata.state, "completed")
        // Listing order need not follow delivery order: the final report is identified by its tag and content.
        const final = reports.find(message => message.text.includes('state="completed"') && message.text.includes("ALPHA_NATIVE_RETURN"))
        assert(final, JSON.stringify(reports.map(({ id, text, metadata }) => ({ id, text: text.slice(0, 120), metadata }))))
        gate("coordinator consumes native returns then reports two tasks and terminal completion")
        assert.deepEqual(await client.rpc(definition).inspect({}, options()), nativeToolBefore)
        assert.equal((await client.server.info()).pid, info.pid)
      } else if (decision) {
        const wayfinder = await rpc.create({ requestID: "wayfinder-create", objective: "Choose the seam with a native human answer", template: "wayfinder", prepared: true }, options())
        coordinator = wayfinder.mission.coordinatorSessionId
        const play = await http({ method: "POST", url: `${missionURL}/${wayfinder.mission.id}/control`,
          payload: { requestId: "wayfinder-start", expectedRevision: wayfinder.mission.revision, action: "start" } })
        assert.equal(play.statusCode, 200, play.body)
        let forms
        await until(async () => (forms = (await client.form.list({ location })).data).length === 1)
        const form = forms[0]
        assert.equal(form.sessionID, coordinator, "the coordinator asks from its own conversation, never the decision worker")
        assert.equal(form.metadata?.kind, "question")
        const reply = await http({ method: "POST", url: `${proxyPath}/api/session/${form.sessionID}/form/${form.id}/reply`,
          headers: { "content-type": "application/json", "x-codenomad-human-answer": "1" }, payload: { answer: { q0: "Module", q1: "Journal" } } })
        assert.equal(reply.statusCode, 204, reply.body)
        await until(() => decisionStep === 13)
        await client.session.wait({ sessionID: coordinator }, { signal: AbortSignal.timeout(20_000) })
        await quiesced("wayfinder")
        assert.equal(deliveries.get("launch")?.state, "completed")
        const completed = (await rpc.snapshot({}, options())).missions.find(value => value.id === wayfinder.mission.id)
        assert.equal(completed.status, "completed"); assert(completed.tasks.every(task => task.status === "completed"))
        const report = completed.tasks.find(task => task.key === "decision").report
        assert.equal(report.delivery, "coordinator-readout"); assert.equal(report.artifact.decidedBy, "human")
        assert.deepEqual(report.artifact, humanArtifact, "the artifact-free readout recorded the answer inspect listed")
        assert.equal(report.artifact.question, `Choose the seam? ${assignment.questionTag}`); assert.equal(report.artifact.answer, "Module")
        assert.equal(report.artifact.provenance.kind, "coordinator-form-answer")
        assert.equal(report.artifact.provenance.sessionID, coordinator); assert.equal(report.artifact.provenance.formID, form.id)
        assert.equal(report.artifact.provenance.fieldKey, "q0")
        // The same batched Form settled the store decision from its own field and answer.
        const store = completed.tasks.find(task => task.key === "store").report
        assert.equal(store.artifact.question, `Choose the store? ${storeAssignment.questionTag}`); assert.equal(store.artifact.answer, "Journal")
        assert.equal(store.artifact.provenance.formID, form.id); assert.equal(store.artifact.provenance.fieldKey, "q1")
        const own = completed.tasks.find(task => task.key === "naming").report
        assert.equal(own.artifact.decidedBy, "coordinator"); assert.equal("provenance" in own.artifact || "answer" in own.artifact, false)
        gate("Wayfinder verifies batched human answers and the coordinator's own decision")
      } else {
        const selection = id => ({ agent: "trajectory_child", model: { providerID: "fixture", id } })
        const profiles = { coordinator: selection("fixture"), roles: { "model-a": selection("model-a"), "model-b": selection("model-b") } }
        const beforeRefusal = journal()
        await assert.rejects(rpc.create({ requestID: "compare-identical", objective: "Compare", template: "compare", prepared: true,
          profiles: { ...profiles, roles: { ...profiles.roles, "model-b": profiles.roles["model-a"] } } }, options()),
          error => error?.message?.includes("compare-models-identical"))
        assert.deepEqual(journal(), beforeRefusal)
        const made = await rpc.create({ requestID: "compare-create", objective: "Compare fixture/model-a with fixture/model-b", template: "compare", profiles, prepared: true }, options())
        coordinator = made.mission.coordinatorSessionId
        const content = "4\n", evidence = [{ kind: "file", path: "output.txt", sha256: createHash("sha256").update(content).digest("hex") }]
        await writeFile(path.join(root, "output.txt"), content)
        comparison = { version: 1, kind: "comparison", runRefs: ["run-x", "run-y"], verdict: "equivalent",
          results: [{ criterion: "correctness", a: 10, b: 10, observation: "Both returned 4", evidence }] }
        const brief = "Task: answer 2 + 2. Input: 2 + 2. Criterion correctness: exact answer 4."
        const declareRun = (taskKey, role, text = brief) => call("mission_delegate", { taskKey, role, title: "Run", brief: text }, `declare_${taskKey}`)
        const launch = (taskKey, model, id) => ({ ...call("subagent", { agent: "trajectory_child", model: `fixture/${model}`, description: "Private model run" }, id), taskKey })
        const reportRun = taskKey => call("mission_report", { taskKey, outcome: "completed", summary: "Actual native return: 4" }, `report_${taskKey}`)
        compareCalls = [declareRun("run-x", "model-a"), { ...declareRun("run-y", "model-b", brief + "\n"), id: "reject_unequal", reject: true }, declareRun("run-y", "model-b"),
          launch("run-x", "model-a", "launch_x"), reportRun("run-x"), launch("run-y", "model-b", "launch_y"), reportRun("run-y"),
          call("mission_delegate", { taskKey: "judge", role: "comparator", title: "Judge", brief: `${brief}\nX: 4\nY: 4`, blockedBy: ["run-x", "run-y"] }, "declare_judge"),
          launch("judge", "fixture", "launch_judge"), call("mission_report", { taskKey: "judge", outcome: "completed", summary: "Blind verdict" }, "report_judge"),
          call("mission_report", { outcome: "completed", final: true, summary: "Equivalent models on this task" }, "compare_final")]
        const comparePlay = await http({ method: "POST", url: `${missionURL}/${made.mission.id}/control`,
          payload: { requestId: "compare-start", expectedRevision: made.mission.revision, action: "start" } })
        assert.equal(comparePlay.statusCode, 200, comparePlay.body)
        await until(() => compareStep === compareCalls.length + 1)
        await client.session.wait({ sessionID: coordinator }, { signal: AbortSignal.timeout(20_000) })
        await quiesced("compare")
        for (const id of ["launch_x", "launch_y", "launch_judge"]) assert(deliveries.has(id), `Delivered run result: ${id}`)
        const compared = (await rpc.snapshot({}, options())).missions.find(value => value.id === made.mission.id)
        assert.equal(compared.status, "completed"); assert.equal(runModels.size, 2)
        assert.deepEqual(compared.tasks.find(task => task.role === "comparator").report.artifact, comparison)
        gate("two native models run identical briefs and return evidence for a blind verdict")
      }
    } finally {
      for (const key of holds.keys()) release(key)
    }
  })
}

for (const mode of ["custom", "wayfinder", "compare"]) {
  try { await trajectory(mode) }
  catch (error) {
    console.error(`FAIL Missions trajectory (${mode})`, error)
    process.exitCode = 1
  }
}
