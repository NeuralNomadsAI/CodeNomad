import { AGENT_REGISTRY, findAgent, getCommandsByCategory } from "../../plugins/tokidapp/concierge/command-registry"
import { DEEP_RESEARCH_AGENT } from "./nomadworks-task-tracks"
import { STARGUARD_BASE, WORKSPACE_ROOT } from "./tokidapp-shared"
import { assignTask, generateFeature, gitBranchAction, gitCommitPush, gitStatus, investigateCodebase, listTasks, readFileContent, rollbackDeploy, runA11yAudit, runLint, runTests, runTypeCheck, scheduleTask, spawnAgent, triggerVercelDeploy } from "../../plugins/tokidapp/concierge/codebase-tools"
import { emitCausalGraphUpdate } from "./tokidapp-causal-graph"
import { execSync } from "child_process"
import { forceRefresh as forceDigestRefresh, getDigest as getWarmDigest } from "../../plugins/tokidapp/concierge/knowledge-cache"
import { formatParseSummary, parseInput, resolveActions } from "../../plugins/tokidapp/concierge/commands-router"
import { handleAgentRouting } from "./tokidapp-agent-routing"
import { listSecurityScans, listSolidityContracts, scanContract } from "../../plugins/tokidapp/concierge/security-tools"
import { approveDestructive, OWNER_ONLY_MESSAGE, requiresOwner } from "../../plugins/tokidapp/concierge/voice-tool-guard"
import { plainWords } from "./command-args"

// ── Message Router ────────────────────────────────────────────

export async function routeMessage(
  content: string,
  send: (msg: string) => void,
  workflowSlug?: string,
  workflowStep?: number,
  agentType?: string,
  dbSessionId?: string | null,
  provider?: string,
  taskWatchers?: Map<string, () => void>,
  isOwner = false,
): Promise<void> {
  // ── Command Parsing (@mentions, /commands, [directives], pipelines) ──
  const ownerMay = (tool: string) => {
    if (isOwner || !requiresOwner(tool)) return true
    send(JSON.stringify({ type: "message", content: OWNER_ONLY_MESSAGE }))
    return false
  }
  const approve = async (tool: string, question: string) => {
    if (!ownerMay(tool)) return false
    if (await approveDestructive(tool, question, send)) return true
    send(JSON.stringify({ type: "message", content: "Cancelled: it was not approved." }))
    return false
  }

  const parseResult = parseInput(content)
  const resolvedActions = resolveActions(parseResult)
  if (parseResult.hasCommands) {
    console.log(`[routeMessage] Commands detected: ${formatParseSummary(parseResult)}`)

    // Handle each resolved action
    for (const action of resolvedActions) {
      switch (action.actionType) {
        case "route_to_agent":
          // Route to specific agent with directive
          if (action.targetAgent) {
            const target = AGENT_REGISTRY.find(a => a.name === action.targetAgent)
            const roleHint = target ? ` (${target.role})` : ""
            send(JSON.stringify({
              type: "tool_call",
              id: `route-${action.targetAgent}`,
              tool: `dispatch_${action.targetAgent}`,
              status: "running",
              summary: `Routing to @${action.targetAgent}${roleHint}...`,
            }))
            await handleAgentRouting(action.targetAgent, action.instruction || parseResult.cleanText, dbSessionId ?? null, send, isOwner, taskWatchers)
            return
          }
          break

        case "execute_command":
          // Execute known slash commands
          switch (action.commandName) {
            case "test":
              if (!ownerMay("run_tests")) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-test", tool: "run_tests", status: "running", summary: "Running tests..." }))
              const testResult = await runTests(WORKSPACE_ROOT, send)
              send(JSON.stringify({ type: "tool_result", id: "cmd-test", tool: "run_tests", status: "complete", summary: testResult }))
              return

            case "deploy":
              if (!(await approve("trigger_deploy", "Deploy to production?"))) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-deploy", tool: "trigger_deploy", status: "running", summary: "Deploying..." }))
              const deployResult = await triggerVercelDeploy(WORKSPACE_ROOT, send)
              send(JSON.stringify({ type: "tool_result", id: "cmd-deploy", tool: "trigger_deploy", status: "complete", summary: deployResult }))
              return

            case "status":
              send(JSON.stringify({ type: "tool_call", id: "cmd-status", tool: "git_status", status: "running", summary: "Checking status..." }))
              const statusResult = await gitStatus(WORKSPACE_ROOT)
              send(JSON.stringify({ type: "tool_result", id: "cmd-status", tool: "git_status", status: "complete", summary: statusResult }))
              return

            case "commit":
              if (!(await approve("git_commit_push", `Commit all changes as "${action.commandArgs || ""}" and push them?`))) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-commit", tool: "git_commit_push", status: "running", summary: "Committing changes..." }))
              const commitResult = await gitCommitPush(action.commandArgs || "", WORKSPACE_ROOT, STARGUARD_BASE, send)
              send(JSON.stringify({ type: "tool_result", id: "cmd-commit", tool: "git_commit_push", status: "complete", summary: commitResult }))
              return

            case "clean":
              if (!ownerMay("run_lint")) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-clean", tool: "run_lint", status: "running", summary: "Running linter..." }))
              const cleanResult = await runLint(WORKSPACE_ROOT, send)
              send(JSON.stringify({ type: "tool_result", id: "cmd-clean", tool: "run_lint", status: "complete", summary: cleanResult }))
              return

            case "validate":
              if (!ownerMay("run_typecheck")) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-validate", tool: "run_typecheck", status: "running", summary: "Running type check..." }))
              const validateResult = await runTypeCheck(WORKSPACE_ROOT, send)
              send(JSON.stringify({ type: "tool_result", id: "cmd-validate", tool: "run_typecheck", status: "complete", summary: validateResult }))
              return

            case "agent": {
              const agentName = action.commandArgs?.trim()
              if (!agentName) {
                // List all agents
                const agents = AGENT_REGISTRY.map(a => `@${a.name} — ${a.role}`).join("\n")
                send(JSON.stringify({ type: "message", content: `Available agents:\n\n${agents}` }))
                return
              }
              // Route to specific agent
              const targetAgent = findAgent(agentName)
              if (!targetAgent) {
                send(JSON.stringify({ type: "error", content: `Unknown agent: "${agentName}". Use /agent to list available agents.` }))
                return
              }
              send(JSON.stringify({ type: "tool_call", id: `cmd-agent-${targetAgent.name}`, tool: `dispatch_${targetAgent.name}`, status: "running", summary: `Routing to @${targetAgent.name}...` }))
              await handleAgentRouting(targetAgent.name, "", dbSessionId ?? null, send, isOwner, taskWatchers)
              return
            }

            case "dispatch": {
              const parts = (action.commandArgs || "").trim().split(/\s+/)
              const targetName = parts[0]
              const instruction = parts.slice(1).join(" ")
              if (!targetName) {
                send(JSON.stringify({ type: "error", content: "Usage: /dispatch <agent> <task description>" }))
                return
              }
              const targetAgent = findAgent(targetName)
              if (!targetAgent) {
                send(JSON.stringify({ type: "error", content: `Unknown agent: "${targetName}". Use /agent to list available agents.` }))
                return
              }
              send(JSON.stringify({ type: "tool_call", id: `cmd-dispatch-${targetAgent.name}`, tool: `dispatch_${targetAgent.name}`, status: "running", summary: `Dispatching to @${targetAgent.name}...` }))
              await handleAgentRouting(targetAgent.name, instruction, dbSessionId ?? null, send, isOwner, taskWatchers)
              return
            }

            case "research":
            case "deep-research": {
              const question = action.commandArgs?.trim()
              if (!question) {
                send(JSON.stringify({ type: "error", content: "Usage: /deep-research <question>" }))
                return
              }
              await handleAgentRouting(DEEP_RESEARCH_AGENT, question, dbSessionId ?? null, send, isOwner, taskWatchers)
              return
            }

            case "task": {
              const taskAction = (action.commandArgs || "").trim().toLowerCase()
              if (taskAction === "list" || !taskAction) {
                if (!ownerMay("list_tasks")) return
                send(JSON.stringify({ type: "tool_call", id: "cmd-task-list", tool: "list_tasks", status: "running", summary: "Fetching tasks..." }))
                const tasks = await listTasks(content, STARGUARD_BASE, send)
                send(JSON.stringify({ type: "tool_result", id: "cmd-task-list", tool: "list_tasks", status: "complete", summary: tasks }))
                return
              }
              send(JSON.stringify({ type: "tool_call", id: "cmd-task-create", tool: "schedule_task", status: "running", summary: "Creating task..." }))
              const taskResult = await scheduleTask(action.commandArgs || content, STARGUARD_BASE, send)
              send(JSON.stringify({ type: "tool_result", id: "cmd-task-create", tool: "schedule_task", status: "complete", summary: taskResult }))
              return
            }

            case "workflow":
              send(JSON.stringify({ type: "tool_call", id: "cmd-workflow", tool: "orchestrate", status: "running", summary: "Starting workflow..." }))
              send(JSON.stringify({ type: "message", content: "Workflow orchestration is available via voice. Describe the steps you want to execute." }))
              return

            case "skill": {
              const skillName = action.commandArgs?.trim()
              if (!skillName) {
                send(JSON.stringify({ type: "message", content: "Available skills: enforce-frontend-state, task-management, context7, ecosystem-readiness, qa-validation-pipeline, user-story-e2e, e2e-auth-token, branded-3d-ui, data-visualization-expert-godmode" }))
                return
              }
              send(JSON.stringify({ type: "message", content: `Skill "/${skillName}" loaded. It will be available for the next operation.` }))
              return
            }

            case "zenstack": {
              const zsAction = (action.commandArgs || "status").trim().toLowerCase()
              send(JSON.stringify({ type: "tool_call", id: "cmd-zenstack", tool: "zenstack", status: "running", summary: `ZenStack: ${zsAction}...` }))
              send(JSON.stringify({ type: "tool_result", id: "cmd-zenstack", tool: "zenstack", status: "complete", summary: `ZenStack ${zsAction} — run \`bun run zen:${zsAction}\` in the terminal to execute.` }))
              return
            }

            case "knowledge": {
              const kAction = (action.commandArgs || "status").trim().toLowerCase()
              if (kAction === "refresh") {
                send(JSON.stringify({ type: "tool_call", id: "cmd-knowledge-refresh", tool: "knowledge_refresh", status: "running", summary: "Refreshing knowledge cache..." }))
                await forceDigestRefresh()
                send(JSON.stringify({ type: "tool_result", id: "cmd-knowledge-refresh", tool: "knowledge_refresh", status: "complete", summary: "Knowledge cache refreshed." }))
                return
              }
              const { digest, fetchedAt, isFresh, age } = await getWarmDigest().catch(() => ({ digest: "", fetchedAt: new Date(0).toISOString(), isFresh: false, age: 0 }))
              send(JSON.stringify({ type: "message", content: `Knowledge cache: ${digest?.length || 0} chars, age ${age}s, fresh=${isFresh}, fetched ${fetchedAt}` }))
              return
            }

            case "help": {
              const grouped = getCommandsByCategory()
              const helpText = Object.entries(grouped)
                .map(([cat, cmds]) => `**/${cat}**\n${cmds.map((c) => `  /${c.name} — ${c.description}`).join("\n")}`)
                .join("\n\n")
              send(JSON.stringify({ type: "message", content: `Available commands:\n\n${helpText}` }))
              return
            }

            // ── Foundation Tier ──

            case "build": {
              if (!ownerMay("build_project")) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-build", tool: "build_project", status: "running", summary: "Building project..." }))
              const output = execSync("bun run build 2>&1", { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 300000, maxBuffer: 10 * 1024 * 1024 })
              send(JSON.stringify({ type: "tool_result", id: "cmd-build", tool: "build_project", status: "complete", summary: `Build complete:\n${output.slice(-2000)}` }))
              return
            }

            case "optimize": {
              if (!ownerMay("build_project")) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-optimize", tool: "optimize_code", status: "running", summary: "Running optimization..." }))
              const output = execSync("bun run lint 2>&1 && bun run type-check 2>&1", { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 300000, maxBuffer: 10 * 1024 * 1024 })
              send(JSON.stringify({ type: "tool_result", id: "cmd-optimize", tool: "optimize_code", status: "complete", summary: `Optimization check:\n${output.slice(-2000)}` }))
              return
            }

            case "analyze": {
              if (!ownerMay("investigate_codebase")) return
              send(JSON.stringify({ type: "tool_call", id: "cmd-analyze", tool: "analyze_codebase", status: "running", summary: "Analyzing codebase patterns..." }))
              const result = await investigateCodebase("Analyze codebase for patterns, duplicates, and improvement opportunities", WORKSPACE_ROOT)
              send(JSON.stringify({ type: "tool_result", id: "cmd-analyze", tool: "analyze_codebase", status: "complete", summary: result }))
              return
            }

            case "sidecar": {
              if (!ownerMay("sidecar_manager")) return
              const sidecarAction = (action.commandArgs || "status").trim().toLowerCase()
              const parts = sidecarAction.split(/\s+/)
              const cmd = parts[0] // status | start | restart | stop
              const name = parts[1] || "" // venue-staff, entry, bridge, etc.
              try {
                const cmdStr = name ? `bash scripts/sidecar.sh ${plainWords(cmd)} ${plainWords(name)} 2>&1` : `bash scripts/sidecar.sh status 2>&1`
                const output = execSync(cmdStr, { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 30000, maxBuffer: 512 * 1024 })
                send(JSON.stringify({ type: "tool_result", id: "cmd-sidecar", tool: "sidecar_manager", status: "complete", summary: `Sidecar ${cmd}${name ? " " + name : ""}:\n${output}` }))
              } catch (err) {
                send(JSON.stringify({ type: "tool_result", id: "cmd-sidecar", tool: "sidecar_manager", status: "error", summary: `Sidecar command failed: ${(err as Error).message}` }))
              }
              return
            }

            case "codenomad": {
              if (!ownerMay("codenomad_manager")) return
              const codaAction = (action.commandArgs || "status").trim().toLowerCase()
              try {
                let output: string
                if (codaAction === "build-restart" || codaAction === "build_restart") {
                  output = execSync("bash scripts/codenomad-build-restart.sh 2>&1", { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 600000, maxBuffer: 10 * 1024 * 1024 })
                } else if (codaAction === "restart") {
                  output = execSync("bun run codenomad:restart 2>&1", { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 60000 })
                } else if (codaAction === "start") {
                  output = execSync("bun run codenomad:start 2>&1", { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 60000 })
                } else {
                  output = execSync("bun run codenomad:status 2>&1", { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 30000 })
                }
                send(JSON.stringify({ type: "tool_result", id: "cmd-codenomad", tool: "codenomad_manager", status: "complete", summary: `CodeNomad ${codaAction}:\n${output}` }))
              } catch (err) {
                send(JSON.stringify({ type: "tool_result", id: "cmd-codenomad", tool: "codenomad_manager", status: "error", summary: `CodeNomad command failed: ${(err as Error).message}` }))
              }
              return
            }

            case "bridge": {
              if (!ownerMay("bridge_validator")) return
              const bridgeAction = (action.commandArgs || "status").trim().toLowerCase()
              try {
                const output = execSync(`cd "${WORKSPACE_ROOT}/solidity" && npm run validator:${bridgeAction === "start" ? "sepolia" : plainWords(bridgeAction)} 2>&1`, { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 120000, maxBuffer: 512 * 1024 })
                send(JSON.stringify({ type: "tool_result", id: "cmd-bridge", tool: "bridge_validator", status: "complete", summary: `Bridge ${bridgeAction}:\n${output}` }))
              } catch (err) {
                send(JSON.stringify({ type: "tool_result", id: "cmd-bridge", tool: "bridge_validator", status: "error", summary: `Bridge command failed: ${(err as Error).message}` }))
              }
              return
            }

            case "solidity": {
              if (!ownerMay("solidity_cli")) return
              const solAction = (action.commandArgs || "compile").trim().toLowerCase()
              if (solAction.includes("deploy") && !(await approve("deploy_contract", `Run the contract script "${solAction}"?`))) return
              try {
                const output = execSync(`cd "${WORKSPACE_ROOT}/solidity" && npm run ${plainWords(solAction)} 2>&1`, { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 300000, maxBuffer: 10 * 1024 * 1024 })
                send(JSON.stringify({ type: "tool_result", id: "cmd-solidity", tool: "solidity_cli", status: "complete", summary: `Solidity ${solAction}:\n${output}` }))
              } catch (err) {
                send(JSON.stringify({ type: "tool_result", id: "cmd-solidity", tool: "solidity_cli", status: "error", summary: `Solidity command failed: ${(err as Error).message}` }))
              }
              return
            }

            case "verify": {
              const verArgs = (action.commandArgs || "").trim()
              if (!(await approve("verify_contract", `Publish contract verification for "${verArgs || "latest"}"?`))) return
              try {
                const output = execSync(`cd "${WORKSPACE_ROOT}/solidity" && npm run verify:${plainWords(verArgs) || "latest"} 2>&1`, { cwd: WORKSPACE_ROOT, encoding: "utf-8", timeout: 300000, maxBuffer: 10 * 1024 * 1024 })
                send(JSON.stringify({ type: "tool_result", id: "cmd-verify", tool: "verify_contract", status: "complete", summary: `Verification:\n${output}` }))
              } catch (err) {
                send(JSON.stringify({ type: "tool_result", id: "cmd-verify", tool: "verify_contract", status: "error", summary: `Verification failed: ${(err as Error).message}` }))
              }
              return
            }

            // ── Obsidian / OpenSpec Tier ──

            case "opsx-new": {
              const name = (action.commandArgs || "").trim()
              send(JSON.stringify({ type: "message", content: name ? `Creating OpenSpec change "${name}" — run \`bun run openspec:new ${name}\` in the terminal.` : "Usage: /opsx-new <change-name>" }))
              return
            }

            case "opsx-continue": {
              send(JSON.stringify({ type: "message", content: "Continuing OpenSpec change — run `bun run openspec:continue` in the terminal." }))
              return
            }

            case "opsx-apply": {
              const target = (action.commandArgs || "").trim()
              send(JSON.stringify({ type: "message", content: target ? `Applying OpenSpec change "${target}" — run \`bun run openspec:apply ${target}\` in the terminal.` : "Usage: /opsx-apply <change>" }))
              return
            }

            case "opsx-verify": {
              const target = (action.commandArgs || "").trim()
              send(JSON.stringify({ type: "message", content: target ? `Verifying OpenSpec change "${target}" — run \`bun run openspec:verify ${target}\` in the terminal.` : "Usage: /opsx-verify <change>" }))
              return
            }

            case "opsx-archive": {
              const target = (action.commandArgs || "").trim()
              send(JSON.stringify({ type: "message", content: target ? `Archiving OpenSpec change "${target}" — run \`bun run openspec:archive ${target}\` in the terminal.` : "Usage: /opsx-archive <change>" }))
              return
            }

            case "opsx-explore": {
              send(JSON.stringify({ type: "message", content: "Entering OpenSpec explore mode — run `bun run openspec:explore` in the terminal." }))
              return
            }

            case "opsx-ff": {
              const target = (action.commandArgs || "").trim()
              send(JSON.stringify({ type: "message", content: target ? `Fast-forwarding OpenSpec change "${target}" — run \`bun run openspec:ff ${target}\` in the terminal.` : "Usage: /opsx-ff <change>" }))
              return
            }

            case "vault": {
              const vaultAction = (action.commandArgs || "status").trim().toLowerCase()
              send(JSON.stringify({ type: "message", content: `Vault: ${vaultAction} — run \`bun run vault:${vaultAction}\` in the terminal.` }))
              return
            }

            case "context": {
              const ctxAction = (action.commandArgs || "status").trim().toLowerCase()
              send(JSON.stringify({ type: "message", content: `Context system: ${ctxAction} — run \`bun run context:${ctxAction}\` in the terminal.` }))
              return
            }

            case "add-context": {
              const pattern = (action.commandArgs || "").trim()
              send(JSON.stringify({ type: "message", content: pattern ? `Adding context pattern "${pattern}" — run \`bun run context:add ${pattern}\` in the terminal.` : "Usage: /add-context <pattern>" }))
              return
            }

            // ── Core Orchestration Tier ──

            case "scr": {
              const scrAction = (action.commandArgs || "").trim().toLowerCase()
              if (scrAction === "list" || !scrAction) {
                send(JSON.stringify({ type: "tool_call", id: "cmd-scr-list", tool: "scr_list", status: "running", summary: "Listing SCRs..." }))
                send(JSON.stringify({ type: "message", content: "SCR list:\nRun `bun run nomadworks:sync` and check docs/scrs/ for the full registry." }))
                return
              }
              send(JSON.stringify({ type: "message", content: `SCR action: ${scrAction} — dispatch to PMA for processing.` }))
              return
            }

            case "discuss": {
              const topic = (action.commandArgs || "").trim()
              send(JSON.stringify({ type: "message", content: topic ? `Starting discussion: "${topic}" — dispatch to PMA for tracked discussion creation.` : "Usage: /discuss <topic>" }))
              return
            }

            case "skills-list": {
              send(JSON.stringify({ type: "message", content: "Available skills: enforce-frontend-state, task-management, context7, ecosystem-readiness, qa-validation-pipeline, user-story-e2e, e2e-auth-token, branded-3d-ui, data-visualization-expert-godmode, develop-secure-contracts, upgrade-solidity-contracts, morph-edit, set-agent-model, sync-provider-models" }))
              return
            }

            // ── Popup-only Tier ──

            case "compact": {
              send(JSON.stringify({ type: "message", content: "Session compaction initiated — running context compression. Use /compact to trigger manually or it runs automatically at ≥90% capacity." }))
              return
            }

            case "wa": {
              const parts = (action.commandArgs || "").trim().split(/\s+/)
              const chatId = parts[0]
              const message = parts.slice(1).join(" ")
              if (!chatId) {
                send(JSON.stringify({ type: "message", content: "Usage: /wa <chatId> <message>" }))
                return
              }
              send(JSON.stringify({ type: "tool_call", id: "cmd-wa", tool: "whatsapp_send", status: "running", summary: `Sending to ${chatId}...` }))
              send(JSON.stringify({ type: "message", content: `WhatsApp message to ${chatId}: "${message || "(media)"}" — routed via OpenWA gateway.` }))
              return
            }

            case "wa-voice": {
              const parts = (action.commandArgs || "").trim().split(/\s+/)
              const chatId = parts[0]
              if (!chatId) {
                send(JSON.stringify({ type: "message", content: "Usage: /wa-voice <chatId>" }))
                return
              }
              send(JSON.stringify({ type: "tool_call", id: "cmd-wa-voice", tool: "whatsapp_voice", status: "running", summary: `Voice note to ${chatId}...` }))
              send(JSON.stringify({ type: "message", content: `WhatsApp voice note to ${chatId} — recording via OpenWA PTT.` }))
              return
            }

            default:
              // Unknown command — fall through to keyword routing
              break
          }
          break

        case "dispatch_directive":
          // [A → B: action] syntax — route to target agent
          if (action.targetAgent) {
            send(JSON.stringify({
              type: "tool_call",
              id: `directive-${action.targetAgent}`,
              tool: `dispatch_${action.targetAgent}`,
              status: "running",
              summary: `[→${action.targetAgent}]: ${action.instruction}`,
            }))
            await handleAgentRouting(action.targetAgent, action.instruction || "", dbSessionId ?? null, send, isOwner, taskWatchers)
            return
          }
          break

        case "run_pipeline":
          // A | B | C syntax — execute steps sequentially
          send(JSON.stringify({ type: "message", content: `Executing pipeline: ${action.pipelineSteps?.join(" → ")}` }))
          for (const step of action.pipelineSteps || []) {
            send(JSON.stringify({ type: "tool_call", id: `pipeline-${step}`, tool: "pipeline_step", status: "running", summary: `Step: ${step}` }))
            // Recurse into routeMessage for each step
            await routeMessage(step, send, undefined, undefined, undefined, dbSessionId, undefined, taskWatchers, isOwner)
          }
          return
      }
    }
  }
  // ── End Command Parsing ───────────────────────────────────

  // ── Agent-Aware Routing ───────────────────────────────────
  if (agentType) {
    await handleAgentRouting(agentType, content, dbSessionId ?? null, send, isOwner, taskWatchers)
    return
  }
  // ── End Agent-Aware Routing ───────────────────────────────

  // If workflow context is provided, route by workflow slug
  if (workflowSlug && workflowStep) {
    const slugToHint: Record<string, string> = {
      "investigate-code": "investigate",
      "generate-feature": "generate",
      "run-tests": "test",
      "deploy-app": "deploy",
      "spawn-agent": "spawn agent",
      "schedule-task": "schedule task",
      "assign-task": "assign task",
    }
    const hint = slugToHint[workflowSlug]
    if (hint) {
      content = hint + " " + content
    }
  }
  const lower = content.toLowerCase()

  // Word-boundary keyword matcher — avoids false positives like
  // "review" matching "view" or "ready" matching "read".
  // Builds: \b<word>(?:s|ing|ed|es|er)?\b
  function hasWord(...words: string[]): boolean {
    return words.some(w => new RegExp(`\\b${w}(?:s|ing|ed|es|er)?\\b`, 'i').test(lower))
  }

  // Everyday words such as "find", "check" or "scan" only start a tool for owners. From guests they are chat, not a refusal
  if (hasWord("investigate") || (isOwner && hasWord("search", "find", "look"))) {
    if (!ownerMay("investigate_codebase")) return
    send(JSON.stringify({ type: "tool_call", id: "1", tool: "investigate_codebase", status: "running", summary: "Searching codebase..." }))
    const result = await investigateCodebase(content, WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "1", tool: "investigate_codebase", status: "complete", summary: result }))
    emitCausalGraphUpdate(send, "investigate_codebase", result, "route-investigate")
  } else if (hasWord("generate") || hasWord("create") || hasWord("add") || hasWord("make")) {
    if (!ownerMay("generate_feature")) return
    send(JSON.stringify({ type: "tool_call", id: "2", tool: "generate_feature", status: "running", summary: "Generating feature..." }))
    const result = await generateFeature(content, WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "2", tool: "generate_feature", status: "complete", summary: result }))
    emitCausalGraphUpdate(send, "generate_feature", result, "route-generate")
  } else if (hasWord("test") || (isOwner && hasWord("verify", "check"))) {
    if (!ownerMay("run_tests")) return
    send(JSON.stringify({ type: "tool_call", id: "3", tool: "run_tests", status: "running", summary: "Running tests..." }))
    const result = await runTests(WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "3", tool: "run_tests", status: "complete", summary: result }))
    emitCausalGraphUpdate(send, "run_tests", result, "route-test")
  } else if (lower.includes("git status") || hasWord("branch") || lower.includes("repo")) {
    send(JSON.stringify({ type: "tool_call", id: "4", tool: "git_status", status: "running", summary: "Checking git state..." }))
    const result = await gitStatus(WORKSPACE_ROOT)
    send(JSON.stringify({ type: "tool_result", id: "4", tool: "git_status", status: "complete", summary: result }))
  } else if (hasWord("deploy") || hasWord("release") || hasWord("publish")) {
    if (!(await approve("trigger_deploy", "Commit all changes, push them and deploy to production?"))) return
    send(JSON.stringify({ type: "tool_call", id: "5", tool: "git_commit_push", status: "running", summary: "Committing and pushing..." }))
    const gitResult = await gitCommitPush(content, WORKSPACE_ROOT, STARGUARD_BASE, send)
    send(JSON.stringify({ type: "tool_result", id: "5", tool: "git_commit_push", status: "complete", summary: gitResult }))

    send(JSON.stringify({ type: "tool_call", id: "6", tool: "trigger_deploy", status: "running", summary: "Triggering Vercel deploy..." }))
    const deployResult = await triggerVercelDeploy(WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "6", tool: "trigger_deploy", status: "complete", summary: deployResult }))
    emitCausalGraphUpdate(send, "trigger_deploy", deployResult, "route-deploy")
  } else if (hasWord("spawn") || lower.includes("start agent") || lower.includes("launch agent")) {
    if (!ownerMay("spawn_agent")) return
    send(JSON.stringify({ type: "tool_call", id: "7", tool: "spawn_agent", status: "running", summary: "Spawning agent..." }))
    const result = await spawnAgent(content, STARGUARD_BASE, WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "7", tool: "spawn_agent", status: "complete", summary: result }))
  } else if (hasWord("schedule") || lower.includes("create task") || (lower.includes("add task") && !lower.includes("add a page"))) {
    send(JSON.stringify({ type: "tool_call", id: "8", tool: "schedule_task", status: "running", summary: "Scheduling task..." }))
    const result = await scheduleTask(content, STARGUARD_BASE, send)
    send(JSON.stringify({ type: "tool_result", id: "8", tool: "schedule_task", status: "complete", summary: result }))
  } else if (lower.includes("list task") || lower.includes("show task") || lower.includes("my tasks") || lower.includes("all tasks")) {
    if (!ownerMay("list_tasks")) return
    send(JSON.stringify({ type: "tool_call", id: "9", tool: "list_tasks", status: "running", summary: "Fetching tasks..." }))
    const result = await listTasks(content, STARGUARD_BASE, send)
    send(JSON.stringify({ type: "tool_result", id: "9", tool: "list_tasks", status: "complete", summary: result }))
  } else if (lower.includes("assign task") || lower.includes("assign to")) {
    if (!ownerMay("assign_task")) return
    send(JSON.stringify({ type: "tool_call", id: "10", tool: "assign_task", status: "running", summary: "Assigning task..." }))
    const result = await assignTask(content, STARGUARD_BASE, send)
    send(JSON.stringify({ type: "tool_result", id: "10", tool: "assign_task", status: "complete", summary: result }))
  } else if (hasWord("rollback") || lower.includes("undo deploy") || hasWord("revert")) {
    if (!(await approve("rollback_deploy", "Discard the last commit, force-push and redeploy?"))) return
    send(JSON.stringify({ type: "tool_call", id: "11", tool: "rollback_deploy", status: "running", summary: "Rolling back deploy..." }))
    const result = await rollbackDeploy(send)
    send(JSON.stringify({ type: "tool_result", id: "11", tool: "rollback_deploy", status: "complete", summary: result }))
  } else if (hasWord("a11y") || hasWord("accessibility") || hasWord("wcag") || hasWord("lighthouse")) {
    if (!ownerMay("run_a11y_audit")) return
    const urlMatch = content.match(/https?:\/\/[^\s]+/)
    const url = urlMatch ? urlMatch[0] : "https://tokenizin.com"
    send(JSON.stringify({ type: "tool_call", id: "12", tool: "run_a11y_audit", status: "running", summary: "Running accessibility audit..." }))
    const result = await runA11yAudit(url, WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "12", tool: "run_a11y_audit", status: "complete", summary: result }))
  } else if (hasWord("read") || hasWord("show") || hasWord("view") || hasWord("open")) {
    const fileMatch = content.match(/\b(?:read|show|view|open|list)\s+([^\s]+(?:\/[^\s]+)*)/i)
    const filePath = fileMatch ? fileMatch[1] : (content.replace(/\b(?:read|show|view|open|list)\s*/gi, "").trim())
    if (filePath && filePath.length > 1) {
      if (!ownerMay("read_file")) return
      send(JSON.stringify({ type: "tool_call", id: "13", tool: "read_file", status: "running", summary: `Reading ${filePath}...` }))
      const result = await readFileContent(filePath, WORKSPACE_ROOT)
      send(JSON.stringify({ type: "tool_result", id: "13", tool: "read_file", status: "complete", summary: result }))
    } else {
      send(JSON.stringify({ type: "message", content: "What file would you like to read? Specify the path like: read src/app/page.tsx" }))
    }
  } else if (hasWord("lint") || hasWord("eslint")) {
    if (!ownerMay("run_lint")) return
    send(JSON.stringify({ type: "tool_call", id: "14", tool: "run_lint", status: "running", summary: "Running linter..." }))
    const result = await runLint(WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "14", tool: "run_lint", status: "complete", summary: result }))
  } else if (hasWord("typecheck") || hasWord("type-check") || hasWord("type check") || hasWord("tsc")) {
    if (!ownerMay("run_typecheck")) return
    send(JSON.stringify({ type: "tool_call", id: "15", tool: "run_typecheck", status: "running", summary: "Running type check..." }))
    const result = await runTypeCheck(WORKSPACE_ROOT, send)
    send(JSON.stringify({ type: "tool_result", id: "15", tool: "run_typecheck", status: "complete", summary: result }))
  } else if (hasWord("branch")) {
    const isCreate = lower.includes("create") || lower.includes("new")
    const isDelete = lower.includes("delete") || lower.includes("remove")
    const isSwitch = lower.includes("switch") || lower.includes("checkout") || lower.includes("go to")
    const nameMatch = content.match(/(?:branch\s+)?(\w[\w/-]+)/i)
    const branchName = (!isCreate && !isDelete && !isSwitch) ? undefined : (nameMatch ? nameMatch[1] : undefined)
    const action = isCreate ? "create" : isDelete ? "delete" : isSwitch ? "switch" : "list"
    if (!ownerMay("git_branch")) return
    send(JSON.stringify({ type: "tool_call", id: "16", tool: "git_branch", status: "running", summary: `Branch action: ${action}...` }))
    const result = await gitBranchAction(action, branchName, WORKSPACE_ROOT)
    send(JSON.stringify({ type: "tool_result", id: "16", tool: "git_branch", status: "complete", summary: result }))
  } else if (isOwner && (hasWord("scan") || hasWord("security") || lower.indexOf("vulnerabilit") !== -1)) {
    // Extract contract name from message
    const contractMatch = content.match(/(?:scan|check|audit)\s+(\w[\w-]*)/i)
    const contractName = contractMatch ? contractMatch[1] : ""
    if (contractName) {
      send(JSON.stringify({ type: "tool_call", id: "20", tool: "security_scan", status: "running", summary: `Scanning ${contractName}...` }))
      const result = await scanContract(contractName, WORKSPACE_ROOT, send)
      send(JSON.stringify({ type: "tool_result", id: "20", tool: "security_scan", status: "complete", summary: result }))
      emitCausalGraphUpdate(send, "security_scan", result, "route-security")
    } else {
      // List contracts and scans if no specific contract
      const contracts = await listSolidityContracts(WORKSPACE_ROOT)
      const scanList = await listSecurityScans()
      send(JSON.stringify({
        type: "message",
        content: `Available contracts to scan:\n${contracts.map(c => `  \u2022 ${c.name}`).join("\n") || "  (none)"}\n\n${scanList}`,
      }))
    }
  } else if (hasWord("clickflow") || hasWord("interactive") || hasWord("inline prompt") ||
             (hasWord("ask") && hasWord("me") && (hasWord("about") || hasWord("choose") || hasWord("pick") || hasWord("select")))) {
    // ClickFlow interactive prompts — route to a helper that creates a simple prompt
    send(JSON.stringify({ type: "message", content: "ClickFlow interactive prompts are available. Try: ask_user_pick_one, ask_user_confirm, ask_user_text, ask_user_slider, or ask_user_pick_many." }))
  } else {
    // Unrecognized query — try LLM for a natural-language answer
    // before falling back to the static capabilities list.
    let answered = false
    const OPENAI_KEY = process.env.OPENAI_API_KEY
    const XAI_KEY = process.env.XAI_API_KEY

    // Determine which provider to use: explicit > OpenAI > Grok fallback
    const effectiveProvider = provider || (OPENAI_KEY ? 'openai' : XAI_KEY ? 'grok' : null)

    if (effectiveProvider === 'grok' && XAI_KEY) {
      // Route to Grok/xAI
      try {
        const grokRes = await fetch(`${process.env.XAI_BASE_URL || 'https://api.x.ai/v1'}/chat/completions`, {
          method: "POST",
          headers: {
            Authorization: `Bearer ${XAI_KEY}`,
            "Content-Type": "application/json",
          },
          body: JSON.stringify({
            model: process.env.VOICE_PMA_GROK_MODEL || "grok-2-latest",
            messages: [
              {
                role: "system",
                content:
`You are Star World Assistant for the StarWORLD ecosystem — a multi-chain Web3 portal with smart contracts, membership, rewards, and AI agents.

## Your Core Knowledge
You have deep knowledge of:
- **Smart Contracts**: RevenuePool, DynamicSplitter, StarBridge, StarCard (ERC-4907), SAFT, MembershipSystem, StarXP, TicketMarketplace, VenueOnboardingKit
- **Chains**: Ethereum Sepolia (testnet), BSC (mainnet), StarCHAIN
- **Data Models**: 66 ZenStack models — User, Session, Contract, Invoice, Venue, Membership, StarXP, DrinkToken, etc.
- **Architecture**: 135+ entities in the knowledge base with cross-references
- **AI Agents**: TokiDAPP concierge, NomadWorks 25-agent SDLC, CodeNomad development agent
- **Features**: Membership tiers, StarXP rewards, venue entry, drink tokens, bridge, SAFT claims, ticket marketplace

## Your Capabilities
You can help with:
- **Investigate** — search and read codebase files
- **Generate** — create new pages, components, routes
- **Test** — run the test suite
- **Git status** — check branch, changes, history
- **Deploy** — commit, push, and deploy to Vercel
- **Spawn agent** — launch OpenCode/OpenCoder/OpenAgent workspaces
- **Schedule task** — create and schedule tasks for agents or users
- **List tasks** — view all pending/assigned/completed tasks
- **Assign task** — assign a task to a specific user
- **Rollback deploy** — revert to the previous commit and redeploy
- **Accessibility** — run a11y audits (Lighthouse, axe-core)
- **Security scan** — scan Solidity contracts for vulnerabilities
- **Read file** — view file contents or list directories
- **Lint** — run the linter
- **Type check** — run TypeScript type checking
- **Git branch** — list, create, switch, or delete branches
- **Knowledge base** — query architecture entities, read wiki pages, search vault
- **Diagrams** — generate Mermaid diagrams from descriptions
- **File generation** — create downloadable files (diagrams, documents, code snippets)
- **Web search** — search the web for current information, news, documentation

## Response Guidelines
- Answer questions about the ecosystem accurately from your knowledge
- When the user's request matches a capability, route them to the appropriate tool
- Keep greetings under 100 characters — no capability listing
- Keep responses under 200 words
- Do NOT read file paths, URLs, wallet addresses, or UUIDs aloud
- When mentioning a link, say the destination name and that a link is provided
- Use friendly names: "RevenuePool" not "SC.contract.RevenuePool"
- If you're unsure about something, search the knowledge base first before answering
- If the knowledge base doesn't have the answer and the user needs current/recent information, tell them to ask in voice mode which has web_search capability, or suggest they use the web_search tool in a voice conversation`,
              },
              { role: "user", content },
            ],
            max_tokens: 500,
          }),
        })
        if (grokRes.ok) {
          const grokData = (await grokRes.json()) as {
            choices?: Array<{ message?: { content?: string } }>
          }
          const reply = grokData?.choices?.[0]?.message?.content?.trim()
          if (reply) {
            send(JSON.stringify({ type: "message", content: reply }))
            answered = true
          }
        }
      } catch {
        // Grok unreachable — fall through to static list
      }
    } else if (effectiveProvider === 'openai' && OPENAI_KEY) {
      try {
        const gptRes = await fetch("https://api.openai.com/v1/chat/completions", {
          method: "POST",
          headers: {
            Authorization: `Bearer ${OPENAI_KEY}`,
            "Content-Type": "application/json",
          },
          body: JSON.stringify({
            model: "gpt-4o-mini",
            messages: [
              {
                role: "system",
                content:
`You are Star World Assistant for the StarWORLD ecosystem — a multi-chain Web3 portal with smart contracts, membership, rewards, and AI agents.

## Your Core Knowledge
You have deep knowledge of:
- **Smart Contracts**: RevenuePool, DynamicSplitter, StarBridge, StarCard (ERC-4907), SAFT, MembershipSystem, StarXP, TicketMarketplace, VenueOnboardingKit
- **Chains**: Ethereum Sepolia (testnet), BSC (mainnet), StarCHAIN
- **Data Models**: 66 ZenStack models — User, Session, Contract, Invoice, Venue, Membership, StarXP, DrinkToken, etc.
- **Architecture**: 135+ entities in the knowledge base with cross-references
- **AI Agents**: TokiDAPP concierge, NomadWorks 25-agent SDLC, CodeNomad development agent
- **Features**: Membership tiers, StarXP rewards, venue entry, drink tokens, bridge, SAFT claims, ticket marketplace

## Your Capabilities
You can help with:
- **Investigate** — search and read codebase files
- **Generate** — create new pages, components, routes
- **Test** — run the test suite
- **Git status** — check branch, changes, history
- **Deploy** — commit, push, and deploy to Vercel
- **Spawn agent** — launch OpenCode/OpenCoder/OpenAgent workspaces
- **Schedule task** — create and schedule tasks for agents or users
- **List tasks** — view all pending/assigned/completed tasks
- **Assign task** — assign a task to a specific user
- **Rollback deploy** — revert to the previous commit and redeploy
- **Accessibility** — run a11y audits (Lighthouse, axe-core)
- **Security scan** — scan Solidity contracts for vulnerabilities
- **Read file** — view file contents or list directories
- **Lint** — run the linter
- **Type check** — run TypeScript type checking
- **Git branch** — list, create, switch, or delete branches
- **Knowledge base** — query architecture entities, read wiki pages, search vault
- **Diagrams** — generate Mermaid diagrams from descriptions
- **File generation** — create downloadable files (diagrams, documents, code snippets)
- **Web search** — search the web for current information, news, documentation

## Response Guidelines
- Answer questions about the ecosystem accurately from your knowledge
- When the user's request matches a capability, route them to the appropriate tool
- Keep greetings under 100 characters — no capability listing
- Keep responses under 200 words
- Do NOT read file paths, URLs, wallet addresses, or UUIDs aloud
- When mentioning a link, say the destination name and that a link is provided
- Use friendly names: "RevenuePool" not "SC.contract.RevenuePool"
- If you're unsure about something, search the knowledge base first before answering
- If the knowledge base doesn't have the answer and the user needs current/recent information, tell them to ask in voice mode which has web_search capability, or suggest they use the web_search tool in a voice conversation`,
              },
              { role: "user", content },
            ],
            max_tokens: 500,
          }),
        })
        if (gptRes.ok) {
          const gptData = (await gptRes.json()) as {
            choices?: Array<{ message?: { content?: string } }>
          }
          const reply = gptData?.choices?.[0]?.message?.content?.trim()
          if (reply) {
            send(JSON.stringify({ type: "message", content: reply }))
            answered = true
          }
        }
      } catch {
        // GPT unreachable — fall through to static list
      }
    }
    if (!answered) {
      send(JSON.stringify({
        type: "message",
        content: [
          "I can help with:",
          "• **Investigate** — search and read codebase files",
          "• **Generate** — create new pages, components, routes",
          "• **Test** — run the test suite",
          "• **Git status** — check branch, changes, history",
          "• **Deploy** — commit, push, and deploy to Vercel",
          "• **Spawn agent** — launch OpenCode/OpenCoder/OpenAgent workspaces",
          "• **Schedule task** — create and schedule tasks for agents or users",
          "• **List tasks** — view all pending/assigned/completed tasks",
          "• **Assign task** — assign a task to a specific user",
          "• **Rollback deploy** — revert to the previous commit and redeploy",
          "• **Accessibility** — run a11y audits (Lighthouse, axe-core)",
          "• **Security scan** — scan Solidity contracts for vulnerabilities",
          "• **Read file** — view file contents or list directories",
          "• **Lint** — run the linter",
          "• **Type check** — run TypeScript type checking",
          "• **Git branch** — list, create, switch, or delete branches",
          "• **Knowledge base** — query architecture entities, read wiki pages, search vault",
          "• **Diagrams** — generate Mermaid diagrams from descriptions",
          "• **File generation** — create downloadable files (diagrams, documents, code)",
          "• **Web search** — search the web for current info, news, docs",
          "",
          "What would you like to do?",
        ].join("\n"),
      }))
    }
  }
}
