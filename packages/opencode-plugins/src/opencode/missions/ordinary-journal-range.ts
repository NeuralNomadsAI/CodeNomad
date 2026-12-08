import { Effect, Option } from "effect"
import { acquireNativeJournalRange, type NativeJournalRange } from "./native-journal-range"
import type { NativeMissionDocumentRunner } from "./native-mission-document-storage"
import type { nativeInvocation } from "./native-invocation"

/** Fall back only when acquisition is unavailable, never after a range read fails. */
export function optionalOrdinaryJournalRange(ctx: Parameters<typeof acquireNativeJournalRange>[0], run: NativeMissionDocumentRunner) {
  return acquireNativeJournalRange(ctx, run).pipe(Effect.option, Effect.map(Option.getOrUndefined))
}

export function invokedJournalRange(ctx: Parameters<typeof acquireNativeJournalRange>[0],
  invocation: Pick<ReturnType<typeof nativeInvocation>, "check">): NativeJournalRange {
  const readRange = <A>(use: (range: NativeJournalRange) => Promise<A>, signal?: AbortSignal): Promise<A> =>
    invocation.check(async run => {
      const range = await run(optionalOrdinaryJournalRange(ctx, run))
      if (!range) throw new Error("Native Mission journal database unavailable")
      return use(range)
    }, signal)
  return {
    listRanges: signal => readRange(range => range.listRanges(), signal),
    readOrdered: (missionID, visit, prepare, digest, advance, signal) =>
      readRange(range => range.readOrdered(missionID, visit, prepare, digest, advance), signal),
    readEvent: (...args) => readRange(range => range.readEvent(...args)),
    readDisplay: (...args) => readRange(range => range.readDisplay!(...args)),
    saveDisplay: (...args) => readRange(range => range.saveDisplay!(...args)),
  }
}
