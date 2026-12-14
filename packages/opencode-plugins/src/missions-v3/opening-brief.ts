import { SessionMessage } from "@opencode/schema/session-message"
import { Scheduler } from "effect"
import type { MissionDocV3 } from "./schema"
import type { MissionStoreV3 } from "./store"

const normal = new Scheduler.MixedScheduler()

/** A pause may itself await the launch. Let the caller return while
 * the original prompt stays registered and cancellable. Park its next Effect
 * continuation until the tree either aborts the send or rolls back. */
export class OpeningBrief extends AbortController {
  constructor(readonly messageID?: SessionMessage.ID) { super() }

  static restorable(store: MissionStoreV3, mission: MissionDocV3, text: string, emit: (doc: MissionDocV3) => void) {
    const messageID = SessionMessage.ID.create()
    const brief = new OpeningBrief(messageID)
    const instruction = {
      sessionID: mission.sessionID!, runID: mission.runs.at(-1)!.id, goalID: mission.goal?.goalID, messageID, text,
    }
    // Queue the receipt under the project lock at revocation, before Resume
    // can read the tree, even when the interrupt already detached the tick.
    brief.signal.addEventListener("abort", () => {
      if (brief.signal.reason !== "pause") return
      void store.update(mission.id, undefined, cur => ({ ...cur, pendingInstruction: instruction }), "retry")
        .then(emit).catch(() => undefined)
    }, { once: true })
    return brief
  }

  private until?: Promise<void>
  private detach!: () => void
  readonly held = new Promise<void>(resolve => { this.detach = resolve })

  hold(until: Promise<void>) {
    this.until = until
    this.detach()
    void until.then(() => { this.until = undefined })
  }

  readonly scheduler: Scheduler.Scheduler = {
    executionMode: normal.executionMode,
    shouldYield: fiber => (!!this.until && !this.signal.aborted) || normal.shouldYield(fiber),
    makeDispatcher: () => {
      const dispatcher = normal.makeDispatcher()
      return {
        scheduleTask: (task, priority) => {
          if (this.until && !this.signal.aborted) void this.until.then(task)
          else dispatcher.scheduleTask(task, priority)
        },
        flush: () => dispatcher.flush(),
      }
    },
  }
}
