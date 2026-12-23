import { randomUUID } from "node:crypto"
import type { Plugin } from "@opencode/plugin"
import { CODENOMAD_TOOL_NAMESPACE_INFO } from "./codenomad-namespace"
import { PAGE_ACTION_PROPERTIES, PAGE_ACTIONS } from "../automation/page/parse"
import { formatDeveloperTarget, parseDeveloperTarget } from "../automation/developer-target-selector"
import {
  executeDeveloperTool,
  parseDeveloperAction,
  targetError,
  type DeveloperAction,
  type ProbedBridge,
} from "./automation/developer-bridge"

export {
  AUTOMATION_BRIDGE_PATH,
  automationBridgeDirectory,
  automationBridgeDirectories,
  discoverAutomationBridgeDirectories,
  createAutomationBridgeRegistration,
  publishAutomationBridge,
  removeLegacyAutomationPlugin,
  isLegacyAutomationPlugin,
  type AutomationBridgeRegistration,
} from "./automation/bridge-registry"
export {
  sendMemoryInput,
  requestMemoryContext,
  requestQuotaRetry,
  sendDirectPublish,
  sendDirectRead,
  type DirectPublishCommand,
  type DirectReadCommand,
  type QuotaRetryRequest,
  type QuotaRetryResponse,
} from "./automation/bridge-services"
export {
  parseDeveloperAction,
  formatInspection,
  type DeveloperAction,
} from "./automation/developer-bridge"

type ToolDraft = Parameters<Parameters<Plugin.Context["tool"]["transform"]>[0]>[0]
interface AutomationPluginContext {
  tool: { transform(callback: (draft: Pick<ToolDraft, "add"> & Partial<Pick<ToolDraft, "namespace">>) => void): Promise<unknown> }
}

export function createDeveloperToolTransform() {
  const inspectedTargets = new Map<string, ProbedBridge>()
  const selections = new Map<string, symbol>()
  const source = randomUUID()
  let sequence = 0
  const selectWindow = async (session: string, command: DeveloperAction, selector?: string) => {
    if (command.action === "restart" && !inspectedTargets.get(session)?.pin) {
      throw targetError("inspect-required", "Run codenomad.inspect before restarting CodeNomad")
    }
    const issued = Symbol()
    const order = `${source}/${++sequence}`
    selections.set(session, issued)
    try {
      return await executeDeveloperTool(inspectedTargets, session, command, { selector, order, isCurrent: () => selections.get(session) === issued, publish: chosen => {
        if (selections.get(session) !== issued) return false
        inspectedTargets.set(session, chosen)
        return true
      } })
    } finally {
      if (selections.get(session) === issued) selections.delete(session)
    }
  }
  return (draft: Pick<ToolDraft, "add"> & Partial<Pick<ToolDraft, "namespace">>) => {
    draft.namespace?.(CODENOMAD_TOOL_NAMESPACE_INFO)
    draft.add({
      name: "inspect",
      description: "Inspect the connected CodeNomad desktop build: an indented accessibility outline with element refs, runtime diagnostics and the visible conversation. Large parts are collapsed and say so; pass ref to expand one element's subtree, or query to keep only elements whose text or role matches, with their ancestors.",
      input: {
        type: "object",
        properties: {
          ref: { type: "string", description: "Expand only this element's subtree (a ref from the latest inspection)" },
          query: { type: "string", description: "Keep only elements whose name, value or description contains this text, or whose role is exactly this text" },
          targets: { type: "boolean", description: "List eligible windows and their target identifiers without switching windows; remote and computer mark one on another computer connected to this server" },
          target: { type: "string", description: "Inspect this exact window identifier from targets:true" },
        },
        additionalProperties: false,
      },
      options: { namespace: "codenomad", codemode: true },
      execute: async (input, tool) => {
        const value = input && typeof input === "object" ? input as Record<string, unknown> : {}
        const selector = value.target === undefined ? undefined : formatDeveloperTarget(parseDeveloperTarget(value.target))
        if (value.targets === true && (selector || value.ref !== undefined || value.query !== undefined) || selector && value.ref !== undefined) {
          throw new Error("List targets or inspect a window; use a ref only in the inspected window")
        }
        const command = parseDeveloperAction({ ...value, action: "inspect" })
        const session = tool.sessionID
        if (value.targets === true) return executeDeveloperTool(inspectedTargets, session, command, { inventory: true })
        if (command.action === "inspect" && command.ref) {
          const before = inspectedTargets.get(session)
          const inspection = await executeDeveloperTool(inspectedTargets, session, command)
          if (inspectedTargets.get(session) !== before) throw targetError("stale-inspection", "A newer inspection selected the window")
          return inspection
        }
        return selectWindow(session, command, selector)
      },
    })
    draft.add({
      name: "act",
      description: "Act on refs from the latest codenomad.inspect like a user: click (real pointer at the element's visible centre, refused when covered), type into a field (replacing its text unless clear is false), select native <select> options by label or value, hover, drag onto another ref, scroll (a ref or the page), press a key or chord (optionally after focusing a ref), or wait for text to appear or disappear. restart relaunches the inspected desktop scope and re-inspects only the original window if restored.",
      input: {
        type: "object",
        properties: {
          action: { type: "string", enum: [...PAGE_ACTIONS, "restart"] },
          ...PAGE_ACTION_PROPERTIES,
        },
        required: ["action"],
        additionalProperties: false,
      },
      options: { namespace: "codenomad", codemode: true },
      execute: (input, tool) => {
        const command = parseDeveloperAction(input)
        return command.action === "restart" ? selectWindow(tool.sessionID, command)
          : executeDeveloperTool(inspectedTargets, tool.sessionID, command)
      },
    })
    draft.add({
      name: "screenshot",
      description: "Capture the visible page of the connected CodeNomad desktop build.",
      input: { type: "object", properties: {}, additionalProperties: false },
      options: { namespace: "codenomad", codemode: true },
      execute: (_input, tool) => executeDeveloperTool(inspectedTargets, tool.sessionID, { action: "screenshot" }),
    })
  }
}

export async function setupAutomationPlugin(context: AutomationPluginContext): Promise<void> {
  await context.tool.transform(createDeveloperToolTransform())
}
