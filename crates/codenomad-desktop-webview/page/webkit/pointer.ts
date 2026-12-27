// Pointer and wheel input for Android and iOS, dispatched in the page: no native injection there.
// The events are untrusted (isTrusted=false) and never apply CSS :hover or :active.
import type { PointerInput, WheelInput } from "../protocol"
import { frame, hitTest, parent } from "./geometry"

type Roots = WeakMap<Element,WeakRef<ShadowRoot>>
/** What the pointer is over (the element, then its ancestors) and where it was pressed. */
export type Pointing = { over: WeakRef<Element>[]; pressed?: WeakRef<Element> }

const FOCUSABLE = "a[href],area[href],button,input,select,textarea,summary,iframe,[tabindex],[contenteditable]:not([contenteditable='false'])"
const ACTIVATABLE = "a[href],area[href],button,label,summary,[role=button]"

// Through slots, shadow hosts and same-origin frames.
function path(item: Element | undefined): Element[] {
  const items: Element[] = []
  for (; item; item = parent(item) ?? frame(item.ownerDocument)) items.push(item)
  return items
}
const keys = (modifiers = 0) => ({ altKey: !!(modifiers & 1), ctrlKey: !!(modifiers & 2), metaKey: !!(modifiers & 4), shiftKey: !!(modifiers & 8) })

export function pointer(state: Pointing, input: PointerInput, roots: Roots): void {
  const hit = hitTest(input.x, input.y, roots)
  if (!hit) { if (input.type === "mouseReleased") state.pressed = undefined; return }
  const { target } = hit
  const send = (item: Element, type: string, extra: MouseEventInit = {}) => {
    const view = item.ownerDocument.defaultView!, boundary = /enter$|leave$/.test(type), pointing = type.startsWith("pointer")
    const Type = pointing ? view.PointerEvent : view.MouseEvent
    return item.dispatchEvent(new Type(type, {
      bubbles: !boundary, cancelable: !boundary, composed: !boundary, view, clientX: hit.x, clientY: hit.y,
      button: pointing && !/down$|up$/.test(type) ? -1 : 0, buttons: input.buttons ?? 0, ...keys(input.modifiers),
      ...(pointing ? { pointerId: 1, pointerType: "mouse", isPrimary: true } : {}), ...extra,
    }))
  }
  const both = (item: Element, name: string, extra?: MouseEventInit) =>
    [send(item, `pointer${name}`, extra), send(item, `mouse${name}`, extra)].every(Boolean)

  if (input.type === "mouseMoved") {
    const next = path(target)
    const last = state.over.flatMap(reference => {
      const item = reference.deref()
      return item?.isConnected && item.ownerDocument.defaultView ? [item] : []
    })
    const old = last[0]
    if (old !== target) {
      if (old) both(old, "out", { relatedTarget: target })
      for (const item of last) if (!next.includes(item)) both(item, "leave", { relatedTarget: target })
      both(target, "over", { relatedTarget: old })
      for (const item of [...next].reverse()) if (!last.includes(item)) both(item, "enter", { relatedTarget: old })
      state.over = next.map(item => new WeakRef(item))
    }
    both(target, "move")
    return
  }

  const disabled = path(target).some(item => item.matches("button,input,select,textarea,option") && item.matches(":disabled"))
  if (input.type === "mousePressed") {
    state.pressed = disabled ? undefined : new WeakRef(target)
    if (disabled || !both(target, "down", { detail: 1 })) return
    const focusable = path(target).find(item => item.ownerDocument === target.ownerDocument && item.matches(FOCUSABLE))
    if (focusable) (focusable as HTMLElement).focus({ preventScroll: true })
    else (target.ownerDocument.activeElement as HTMLElement | null)?.blur?.()
    return
  }
  const pressed = state.pressed?.deref()
  state.pressed = undefined
  if (disabled) return
  both(target, "up", { detail: 1 })
  const held = path(pressed)
  const shared = path(target).find(item => held.includes(item))
  // The click goes to what both ends share, within one control: a drag between two elements clicks nothing.
  if (shared?.isConnected && shared.ownerDocument === target.ownerDocument
    && (shared === target || shared === pressed || shared.closest(ACTIVATABLE)))
    // A dispatched click runs the default action (check, follow, submit, label) and keeps its coordinates.
    send(shared, "click", { detail: 1 })
}

export function wheel(input: WheelInput, roots: Roots): void {
  const hit = hitTest(input.x, input.y, roots)
  const target = hit?.target ?? document.scrollingElement ?? document.documentElement
  const view = target.ownerDocument.defaultView!
  // In quirks mode the body scrolls the viewport, not the root element.
  const chain = path(target).map(item => item === item.ownerDocument.documentElement ? item.ownerDocument.scrollingElement ?? item : item)
  const before = chain.map(item => [item.scrollLeft, item.scrollTop])
  if (!target.dispatchEvent(new view.WheelEvent("wheel", {
    bubbles: true, cancelable: true, composed: true, view, clientX: hit?.x ?? input.x, clientY: hit?.y ?? input.y,
    deltaX: input.deltaX, deltaY: input.deltaY, deltaMode: 0, ...keys(input.modifiers),
  }))) return
  // WebKit may already scroll for a dispatched wheel event (Chromium does not): never scroll that axis twice.
  let left = chain.some((item, index) => item.scrollLeft !== before[index][0]) ? 0 : input.deltaX
  let top = chain.some((item, index) => item.scrollTop !== before[index][1]) ? 0 : input.deltaY
  for (const item of chain) {
    if (!left && !top) return
    const doc = item.ownerDocument, root = item === (doc.scrollingElement ?? doc.documentElement)
    const style = (element: Element) => doc.defaultView!.getComputedStyle(element)
    let own = style(root ? doc.documentElement : item)
    // The viewport takes the body's overflow when the root element leaves it visible.
    if (root && doc.body && own.overflowX === "visible" && own.overflowY === "visible") own = style(doc.body)
    const allows = (overflow: string) => root ? overflow !== "hidden" && overflow !== "clip" : /auto|scroll|overlay/.test(overflow)
    const x = allows(own.overflowX) ? left : 0, y = allows(own.overflowY) ? top : 0
    if (!x && !y) continue
    // What moved took that axis; the rest chains to the ancestors.
    const { scrollLeft, scrollTop } = item
    item.scrollBy({ left: x, top: y, behavior: "instant" })
    if (item.scrollLeft !== scrollLeft) left = 0
    if (item.scrollTop !== scrollTop) top = 0
  }
}
