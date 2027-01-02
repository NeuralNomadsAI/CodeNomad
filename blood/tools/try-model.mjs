// The model of try.ps1: an OpenAI-compatible server on this machine that streams a fixed answer. Nothing leaves the PC.
// "tool" in a prompt makes it call the shell first, then answer in a line; "long" makes the answer about 400 lines; "slow" streams it slowly; "picture" makes it read picture.png first.
// For what waits for the user: "permission" calls the shell and writes a file in one turn, both to be asked about;
// "command" calls the shell alone; "background" leaves a ticking shell running; "question" asks three things; "delegate" has a subagent do "permission",
// "explore" has one answer slowly.
// "agent tools" calls each tool this computer's CodeNomad gives, and returns what each answered.
// Each call is numbered, so that the repository tells what ran: a commit "trial-N", a file "trial-N.txt".
// A Mission whose objective holds the word "mission" gets three steps, the third waiting for the two others, each run by a
// subagent that answers in a line ("slow" in the objective: after 40 s), then is finished. Without the word, or for the
// Compare playbook without it, the coordinator only answers. "loop" in the objective adds a review of two rounds.
import http from "node:http"
import fs from "node:fs"

const answer = `Here is what I see in **trial-repository**.

## Files

- \`README.md\`: the title of the project
- \`.git\`: one commit

\`\`\`rust
fn main() {
    let name = "CodeNomad"; // a comment
    println!("Hello, {name}! {}", 42);
}
\`\`\`

| Step | State |
| --- | --- |
| Read | done |
| Write | waiting |

> A quote, then a [link](https://example.com) and a file: README.md

1. First
2. Second
`
let made = 0
const shellCall = () => ({ command: `git -c user.name=Trial -c user.email=trial@example.invalid commit -q --allow-empty -m trial-${++made}`, description: "Commit" })
const writeCall = () => ({ path: `trial-${++made}.txt`, content: "written\n" })
const choices = (...labels) => labels.map((label) => ({ label, description: `${label} one` }))
const questions = { questions: [
  { header: "Speed", question: "Which speed?", options: choices("Fast", "Safe") },
  { header: "Parts", question: "Which parts?", multiple: true, options: choices("Code", "Tests", "Docs") },
  { header: "Name", question: "What name?", options: [] },
] }
const agentTools = `const out = {}
for (const [name, input] of [["help", { topic: "browser" }], ["memory", { action: "list", scope: "global" }], ["memory", { action: "save", scope: "project", title: "Saved by a trial", type: "fact", text: "Kept." }],
  ["direct", { action: "publish", text: "Hello from a trial" }], ["session_search", { query: "answer" }], ["preview", { action: "targets" }]])
  try { const said = await tools.codenomad[name](input); out[name + (input.action ? " " + input.action : "")] = (typeof said === "string" ? said : JSON.stringify(said)).slice(0, 4000) }
  catch (e) { out[name + (input.action ? " " + input.action : "")] = "FAILED " + e.message }
return "ANSWERS " + JSON.stringify(out)`
/** The tool calls a prompt's word asks for, by the names OpenCode offers. */
function calls(prompt, tools) {
  const offered = (names) => tools.find((f) => names.test(f?.name))?.name
  const call = (name, args) => (name ? [{ name, args }] : [])
  const shell = offered(/^(shell|bash)$/), write = offered(/^write$/)
  if (/\bagent tools\b/.test(prompt)) return call(offered(/^execute$/), { code: agentTools })
  if (/\bdelegate\b/.test(prompt)) return call(offered(/^(subagent|task)$/), { agent: "general", description: "Ask", prompt: "permission" })
  if (/\bexplore\b/.test(prompt)) return call(offered(/^(subagent|task)$/), { agent: "general", description: "Read the files", prompt: "A slow look" })
  if (/\bpermission\b/.test(prompt)) return [...call(shell, shellCall()), ...call(write, writeCall())]
  if (/\bcommand\b/.test(prompt)) return call(shell, shellCall())
  if (/\bbackground\b/.test(prompt)) return call(shell, { command: "node -e \"let n=0;setInterval(()=>console.log('tick '+(++n)),1000)\"", description: "Tick", background: true })
  if (/\bquestion\b/.test(prompt)) return call(offered(/^question$/), questions)
  if (/\btool\b/.test(prompt)) return call(shell, { command: "git log --stat", description: "Read the history" })
  if (/\bpicture\b/.test(prompt)) return call(offered(/^read$/), { path: "picture.png" })
  return []
}
const pause = (ms) => new Promise((done) => setTimeout(done, ms))
const textOf = (m) => typeof m?.content === "string" ? m.content : (m?.content ?? []).map((part) => part.text ?? "").join("\n")
const objectiveHas = (all, word) => new RegExp(`<mission-objective>(?:(?!</mission-objective>)[\\s\\S])*?\\b${word}\\b`, "i").test(all)

// The coordinator decides from the Mission alone: report the workers that ended, then start what is ready.
const advance = (ended, roles, loop) => `const ended = ${JSON.stringify(ended)}
let m = await tools.missions.read({})
if (!m.steps.length) {
  await tools.missions.plan({ set: [
    { key: "survey", title: "Survey the repository", role: ${JSON.stringify(roles[0])}, brief: "List what the repository holds." },
    { key: "history", title: "Read the history", role: ${JSON.stringify(roles[1])}, brief: "Say what the commits changed." },
    { key: "note", title: "Write the note", role: ${JSON.stringify(roles[2])}, brief: "Write a short note from both.", blocked_by: ["survey", "history"] },
  ] })${loop ? `
  await tools.missions.plan({ set: [1, 2].map((round) => ({ key: "review-" + round, title: "Review round " + round, role: ${JSON.stringify(roles[2])},
    brief: "Read the note again.", stage: "review", round, blocked_by: [round === 1 ? "note" : "review-1"] })) })` : ""}
  m = await tools.missions.read({})
}
for (const step of m.steps) {
  const done = step.state === "running" && ended.find((e) => e.step === step.key || (e.session && e.session === step.attempt?.session))
  if (!done) continue
  const artifact = step.role !== "comparator" ? { kind: "note", changedFiles: ["README.md"], note: done.summary } : {
    version: 1, kind: "comparison", runRefs: ["survey", "history"], verdict: "a",
    results: [{ criterion: "Complete", a: 8, b: 6, observation: "X names every file." },
      { criterion: "Short", a: 7, b: 9, observation: "Y says less." }]
      .map((row) => ({ ...row, evidence: [{ kind: "file", path: "README.md", sha256: "0".repeat(64) }] })) }
  await tools.missions.report({ step: step.key, state: "succeeded", verdict: "pass", summary: done.summary, evidence: ["git log --stat"], artifact })
}
m = await tools.missions.read({})
const launch = []
for (const step of m.steps) if (step.state === "ready") {
  const started = await tools.missions.start({ step: step.key })
  launch.push({ step: step.key, title: step.title, assignment: started.assignment, model: started.profile?.model, agent: started.profile?.agent })
}
if (!launch.length && m.steps.every((step) => step.state === "succeeded")) {
  await tools.missions.finish({ outcome: "completed", summary: "The three steps are done: the repository holds a README and one commit." })
  return "OK finished"
}
return "LAUNCH " + JSON.stringify(launch)`

/** The tool calls of a coordinator's next answer, or `null` to answer in words. */
function coordinate(ask, all) {
  const tools = (ask.tools ?? []).map((t) => t.function)
  const execute = tools.find((f) => f?.name === "execute")
  const worker = tools.find((f) => /^(subagent|task)$/.test(f?.name))
  if (!execute || !worker) return null
  // OpenCode says between two calls that tools came or went: that is no prompt.
  const messages = ask.messages.filter((m) => m.role !== "user" || !textOf(m).trimStart().startsWith("<system-update>"))
  const called = new Map(messages.flatMap((m) => (m.tool_calls ?? []).map((c) => [c.id, c.function])))
  const results = []
  for (let i = messages.length - 1; i >= 0 && messages[i].role === "tool"; i--) results.unshift(messages[i])
  const run = (code) => [{ name: "execute", args: { code } }]
  const roles = /- model-a \(/.test(all) ? ["model-a", "model-b", "comparator"] : Array(3).fill(/Roles:\n- ([\w-]+) \(/.exec(all)?.[1] ?? "specialist")
  const of = (result) => JSON.parse(called.get(result.tool_call_id)?.arguments ?? "{}")
  if (results.length && called.get(results[0].tool_call_id)?.name === worker.name) {
    const started = results.map((result) => ({ step: /\[step ([\w-]+)\]/.exec(of(result).description)?.[1], session: /ses_\w+/.exec(textOf(result))?.[0] }))
    // Subagents run in the background: the call only says where. Link each one, and wait for its notice.
    return run(`for (const e of ${JSON.stringify(started)}) await tools.missions.start(e)\nreturn "OK linked"`)
  }
  if (results.length) {
    const said = textOf(results.at(-1))
    const at = said.indexOf("LAUNCH ")
    if (at < 0) return null
    const launch = JSON.parse(said.slice(at + 7, said.lastIndexOf("]") + 1).replace(/^\s+/, ""))
    const known = worker.parameters?.properties ?? {}
    return launch.length ? launch.map((step) => ({ name: worker.name, args: {
      ...(known.subagent_type ? { subagent_type: step.agent ?? "general" } : { agent: step.agent ?? "general" }),
      description: `${step.title} [step ${step.step}]`, prompt: step.assignment,
      ...(known.model && step.model && { model: `${step.model.providerID}/${step.model.id}` }),
    } })) : null
  }
  // Every notice of the conversation: several workers may end at once, or while no server gave the tools to report them.
  const notices = messages.filter((m) => m.role === "user").map(textOf).join("\n")
  return run(advance((notices.match(/ses_\w+/g) ?? []).map((session) => ({ session, summary: "The step is done." })), roles, objectiveHas(all, "loop")))
}

const server = http.createServer(async (req, res) => {
  let body = ""
  for await (const part of req) body += part
  if (req.method !== "POST") return res.writeHead(404).end()
  const ask = JSON.parse(body)
  const last = ask.messages?.at(-1)
  // An escaped line break would glue an "n" to the word after it.
  const users = (ask.messages ?? []).filter((m) => m.role === "user").map((m) => JSON.stringify(m.content).replaceAll("\\n", " "))
  const prompt = users.at(-1) ?? ""
  const tools = (ask.tools ?? []).map((t) => t.function)
  // What OpenCode offers, for whoever extends this model.
  if (tools.length) fs.writeFileSync(`${process.argv[2]}.tools`, JSON.stringify(tools, null, 1))
  const all = (ask.messages ?? []).map(textOf).join("\n")
  // A coordinator also holds the assignments it was given, in its tool results: only a prompt makes a worker.
  const isWorker = ask.tools?.length && users.some((text) => text.includes("You do one step of a CodeNomad Mission"))
  const isCoordinator = ask.tools?.length && !isWorker && /coordinate the CodeNomad Mission|you coordinate it/.test(all) && objectiveHas(all, "mission")
  // A picture that was read comes back in a user message: it is asked for once.
  const read = (ask.messages ?? []).some((m) => m.tool_calls?.some((c) => c.function?.name === "read"))
  const wanted = isCoordinator ? coordinate(ask, all) ?? [] : isWorker || last?.role === "tool" ? []
    : calls(prompt, tools).filter((c) => c.name !== "read" || !read)
  // The tools each Mission turn is offered and what it was told, for whoever debugs a trial.
  if (isWorker || isCoordinator) console.log(new Date().toISOString(), isWorker ? "worker" : "coordinator", ask.model,
    wanted.length ? wanted.map((c) => c.name).join(",") : "answers", JSON.stringify(last).slice(0, 300),
    JSON.stringify(tools.map((f) => f?.name)),
    JSON.stringify(Object.keys(tools.find((f) => /^(subagent|task)$/.test(f?.name))?.parameters?.properties ?? {})))
  if (isWorker && objectiveHas(all, "slow")) await pause(40_000)
  if (ask.tools?.length && /\brefused on quota\b/.test(prompt)) {
    res.writeHead(429, { "content-type": "application/json" })
    return res.end(JSON.stringify({ error: { message: "You exceeded your current quota", type: "insufficient_quota", code: "insufficient_quota" } }))
  }
  const text = !ask.tools?.length ? "Trial conversation" : isWorker ? "Done: a README and one commit." : isCoordinator ? "The Mission goes on."
    : last?.role === "tool" ? "The history has one commit." : /\blong\b/.test(prompt) ? answer.repeat(16) : answer
  const chunk = (delta, finish_reason = null) => ({ id: "trial", object: "chat.completion.chunk", model: "trial",
    choices: [{ index: 0, delta, finish_reason }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })
  if (!ask.stream) {
    res.writeHead(200, { "content-type": "application/json" })
    return res.end(JSON.stringify({ ...chunk({}), object: "chat.completion", choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }] }))
  }
  res.writeHead(200, { "content-type": "text/event-stream" })
  const send = (value) => res.write(`data: ${JSON.stringify(value)}\n\n`)
  if (wanted.length) {
    send(chunk({ role: "assistant", content: "I look at it." }))
    send(chunk({ tool_calls: wanted.map((c, index) => ({ index, id: `call_${Date.now()}_${index}`, type: "function",
      function: { name: c.name, arguments: JSON.stringify(c.args) } })) }))
    send(chunk({}, "tool_calls"))
  } else {
    send(chunk({ role: "assistant", content: "" }))
    for (const piece of text.match(/[\s\S]{1,12}/g)) {
      if (res.destroyed) return
      send(chunk({ content: piece }))
      await pause(/\bslow\b/.test(prompt) ? 120 : 20)
    }
    send(chunk({}, "stop"))
  }
  res.end("data: [DONE]\n\n")
})
server.listen(0, "127.0.0.1", () => fs.writeFileSync(process.argv[2], String(server.address().port)))