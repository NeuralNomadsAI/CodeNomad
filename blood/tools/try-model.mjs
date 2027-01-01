// The model of try.ps1: an OpenAI-compatible server on this machine that streams a fixed answer. Nothing leaves the PC.
// "tool" in a prompt makes it call the shell first, then answer in a line; "long" makes the answer about 400 lines; "slow" streams it slowly.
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
const pause = (ms) => new Promise((done) => setTimeout(done, ms))
const server = http.createServer(async (req, res) => {
  let body = ""
  for await (const part of req) body += part
  if (req.method !== "POST") return res.writeHead(404).end()
  const ask = JSON.parse(body)
  const last = ask.messages?.at(-1)
  const users = (ask.messages ?? []).filter((m) => m.role === "user").map((m) => JSON.stringify(m.content))
  const prompt = users.at(-1) ?? ""
  const shell = (ask.tools ?? []).map((t) => t.function).find((f) => /^(shell|bash)$/.test(f?.name))
  const text = !ask.tools?.length ? "Trial conversation" : last?.role === "tool" ? "The history has one commit." : /\blong\b/.test(prompt) ? answer.repeat(16) : answer
  const chunk = (delta, finish_reason = null) => ({ id: "trial", object: "chat.completion.chunk", model: "trial",
    choices: [{ index: 0, delta, finish_reason }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })
  if (!ask.stream) {
    res.writeHead(200, { "content-type": "application/json" })
    return res.end(JSON.stringify({ ...chunk({}), object: "chat.completion", choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }] }))
  }
  res.writeHead(200, { "content-type": "text/event-stream" })
  const send = (value) => res.write(`data: ${JSON.stringify(value)}\n\n`)
  if (shell && /\btool\b/.test(prompt) && last?.role !== "tool") {
    send(chunk({ role: "assistant", content: "I look at the history first." }))
    send(chunk({ tool_calls: [{ index: 0, id: `call_${Date.now()}`, type: "function",
      function: { name: shell.name, arguments: JSON.stringify({ command: "git log --stat", description: "Read the history" }) } }] }))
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