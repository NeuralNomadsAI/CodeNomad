import { createSignal } from "solid-js"

type Delivery = "queue" | "steer"

/**
 * Sends CodeNomad still holds before handing them to OpenCode: admission waits
 * behind earlier actions of the same session. Until dispatch the user can queue,
 * steer or cancel them; afterwards OpenCode's inbox owns them.
 */
interface HeldSend {
  controller: AbortController
  delivery: Delivery
  /** The user chose `delivery` on the row: it wins over the composer's admission choice. */
  chosen: boolean
}

export class HeldSendCancelled extends Error {
  constructor() {
    super("Send cancelled before dispatch")
    this.name = "HeldSendCancelled"
  }
}

const held = new Map<string, HeldSend>()
const [revision, setRevision] = createSignal(0)
const keyOf = (instanceId: string, messageId: string) => `${instanceId}\n${messageId}`
const changed = () => setRevision((value) => value + 1)

export function holdSend(instanceId: string, messageId: string, delivery: Delivery): Readonly<HeldSend> {
  const send = { controller: new AbortController(), delivery, chosen: false }
  held.set(keyOf(instanceId, messageId), send)
  changed()
  return send
}

export function releaseSend(instanceId: string, messageId: string): void {
  if (held.delete(keyOf(instanceId, messageId))) changed()
}

/** Untracked: whether the send has not been dispatched yet. */
export function isSendHeld(instanceId: string, messageId: string): boolean {
  return held.has(keyOf(instanceId, messageId))
}

/** Reactive: the held send's delivery, or undefined once dispatched or settled. */
export function heldSendDelivery(instanceId: string, messageId: string): Delivery | undefined {
  revision()
  return held.get(keyOf(instanceId, messageId))?.delivery
}

export function chooseHeldSendDelivery(instanceId: string, messageId: string, delivery: Delivery): void {
  const send = held.get(keyOf(instanceId, messageId))
  if (!send) return
  send.chosen = true
  if (send.delivery === delivery) return
  send.delivery = delivery
  changed()
}

export function cancelHeldSend(instanceId: string, messageId: string): void {
  const key = keyOf(instanceId, messageId)
  const send = held.get(key)
  if (!send) return
  held.delete(key)
  changed()
  send.controller.abort(new HeldSendCancelled())
}

/** Settles with `promise`, or rejects at once when the held send is cancelled. */
export function untilCancelled<T>(promise: Promise<T>, signal: AbortSignal): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const cancel = () => reject(signal.reason)
    if (signal.aborted) cancel()
    signal.addEventListener("abort", cancel, { once: true })
    promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", cancel))
  })
}
