// The model of try.ps1: an OpenAI-compatible server on this machine that streams a fixed answer. Nothing leaves the PC.
// "tool" in a prompt makes it call the shell first, then answer in a line; "long" makes the answer about 400 lines; "slow" streams it slowly.
// For what waits for the user: "permission" calls the shell and writes a file in one turn, both to be asked about;
// "command" calls the shell alone; "question" asks three things; "delegate" has a subagent do "permission".
// Each call is numbered, so that the repository tells what ran: a commit "trial-N", a file "trial-N.txt".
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
/** The tool calls a prompt's word asks for, by the names OpenCode offers. */
function calls(prompt, tools) {
  const offered = (names) => tools.find((f) => names.test(f?.name))?.name
  const call = (name, args) => (name ? [{ name, args }] : [])
  const shell = offered(/^(shell|bash)$/), write = offered(/^write$/)
  if (/\bdelegate\b/.test(prompt)) return call(offered(/^(subagent|task)$/), { agent: "general", description: "Ask", prompt: "permission" })
  if (/\bpermission\b/.test(prompt)) return [...call(shell, shellCall()), ...call(write, writeCall())]
  if (/\bcommand\b/.test(prompt)) return call(shell, shellCall())
  if (/\bquestion\b/.test(prompt)) return call(offered(/^question$/), questions)
  if (/\btool\b/.test(prompt)) return call(shell, { command: "git log --stat", description: "Read the history" })
  return []
}
const pause = (ms) => new Promise((done) => setTimeout(done, ms))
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
  const wanted = last?.role === "tool" ? [] : calls(prompt, tools)
  const text = !ask.tools?.length ? "Trial conversation" : last?.role === "tool" ? "The history has one commit." : /\blong\b/.test(prompt) ? answer.repeat(16) : answer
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