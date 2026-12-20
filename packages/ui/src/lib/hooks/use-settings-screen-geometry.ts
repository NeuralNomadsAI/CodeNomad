import { createEffect, createSignal, onCleanup, type Accessor, type JSX } from "solid-js"

import { useGlobalPointerDrag } from "../../components/instance/shell/useGlobalPointerDrag"

const MIN_WIDTH = 480
const MIN_HEIGHT = 360
const VIEWPORT_EDGE_INSET_PX = 0
const VIEWPORT_VERTICAL_INSET_RATIO = 0.05

export type SettingsScreenResizeEdge = "e" | "s" | "se" | "w" | "n" | "nw" | "ne" | "sw"

type Geometry = {
  x: number
  y: number
  width: number
  height: number
}

type PointerSession = {
  mode: "move" | SettingsScreenResizeEdge
  startX: number
  startY: number
  startGeometry: Geometry
}

function readViewportInsets() {
  if (typeof window === "undefined") {
    return { horizontal: VIEWPORT_EDGE_INSET_PX, vertical: 24 }
  }
  const vertical = Math.round(window.innerHeight * VIEWPORT_VERTICAL_INSET_RATIO)
  return { horizontal: VIEWPORT_EDGE_INSET_PX, vertical }
}

function defaultFullWidthGeometry(): Geometry {
  if (typeof window === "undefined") {
    return { x: 0, y: 24, width: 1280, height: 720 }
  }
  const { horizontal, vertical } = readViewportInsets()
  const width = Math.max(MIN_WIDTH, window.innerWidth - horizontal * 2)
  const height = Math.max(MIN_HEIGHT, window.innerHeight - vertical * 2)
  return {
    x: horizontal,
    y: vertical,
    width,
    height,
  }
}

function clampGeometry(input: Geometry): Geometry {
  if (typeof window === "undefined") {
    return input
  }
  const { horizontal, vertical } = readViewportInsets()
  const maxWidth = window.innerWidth - horizontal * 2
  const maxHeight = window.innerHeight - vertical * 2
  const width = Math.min(Math.max(input.width, MIN_WIDTH), maxWidth)
  const height = Math.min(Math.max(input.height, MIN_HEIGHT), maxHeight)
  const maxX = horizontal + maxWidth - width
  const maxY = vertical + maxHeight - height
  const x = Math.min(Math.max(input.x, horizontal), Math.max(horizontal, maxX))
  const y = Math.min(Math.max(input.y, vertical), Math.max(vertical, maxY))
  return { x, y, width, height }
}

function applyResize(start: Geometry, edge: SettingsScreenResizeEdge, deltaX: number, deltaY: number): Geometry {
  let { x, y, width, height } = start

  if (edge.includes("e")) {
    width = start.width + deltaX
  }
  if (edge.includes("w")) {
    width = start.width - deltaX
    x = start.x + deltaX
  }
  if (edge.includes("s")) {
    height = start.height + deltaY
  }
  if (edge.includes("n")) {
    height = start.height - deltaY
    y = start.y + deltaY
  }

  return clampGeometry({ x, y, width, height })
}

function isCompactSettingsLayout() {
  if (typeof window === "undefined") {
    return false
  }
  return window.matchMedia("(max-width: 640px)").matches
}

export function useSettingsScreenGeometry(isOpen: Accessor<boolean>) {
  const [geometry, setGeometry] = createSignal<Geometry>(defaultFullWidthGeometry())
  const [positioned, setPositioned] = createSignal(false)
  const [isInteracting, setIsInteracting] = createSignal(false)

  let session: PointerSession | undefined

  const resetToFullWidth = () => {
    setGeometry(defaultFullWidthGeometry())
    setPositioned(!isCompactSettingsLayout())
  }

  const stopSession = () => {
    session = undefined
    setIsInteracting(false)
    pointerDrag.stop()
  }

  const applyPointerAt = (clientX: number, clientY: number) => {
    if (!session) return
    const deltaX = clientX - session.startX
    const deltaY = clientY - session.startY
    if (session.mode === "move") {
      setGeometry(
        clampGeometry({
          ...session.startGeometry,
          x: session.startGeometry.x + deltaX,
          y: session.startGeometry.y + deltaY,
        }),
      )
      return
    }
    setGeometry(applyResize(session.startGeometry, session.mode, deltaX, deltaY))
  }

  const pointerDrag = useGlobalPointerDrag({
    onMouseMove: (event) => {
      event.preventDefault()
      applyPointerAt(event.clientX, event.clientY)
    },
    onMouseUp: () => stopSession(),
    onTouchMove: (event) => {
      const touch = event.touches[0]
      if (!touch) return
      event.preventDefault()
      applyPointerAt(touch.clientX, touch.clientY)
    },
    onTouchEnd: () => stopSession(),
  })

  const beginSession = (clientX: number, clientY: number, mode: PointerSession["mode"]) => {
    if (!positioned()) return
    session = {
      mode,
      startX: clientX,
      startY: clientY,
      startGeometry: geometry(),
    }
    setIsInteracting(true)
    pointerDrag.start()
  }

  createEffect(() => {
    if (!isOpen()) {
      stopSession()
      return
    }
    resetToFullWidth()
  })

  createEffect(() => {
    if (!isOpen() || typeof window === "undefined") return
    const mq = window.matchMedia("(max-width: 640px)")
    const sync = () => {
      if (mq.matches) {
        setPositioned(false)
        stopSession()
      } else if (isOpen()) {
        setPositioned(true)
        setGeometry((current) => clampGeometry(current))
      }
    }
    sync()
    mq.addEventListener("change", sync)
    onCleanup(() => mq.removeEventListener("change", sync))
  })

  onCleanup(() => stopSession())

  const shellStyle = (): JSX.CSSProperties | undefined => {
    if (!positioned()) return undefined
    const g = geometry()
    return {
      position: "fixed",
      left: `${g.x}px`,
      top: `${g.y}px`,
      width: `${g.width}px`,
      height: `${g.height}px`,
    }
  }

  const startMove: JSX.EventHandlerUnion<HTMLElement, PointerEvent> = (event) => {
    if (event.button !== 0) return
    const target = event.target
    if (target instanceof Element && target.closest("button, a, input, textarea, select, [role='combobox'], [data-no-drag]")) {
      return
    }
    event.preventDefault()
    beginSession(event.clientX, event.clientY, "move")
  }

  const startResize =
    (edge: SettingsScreenResizeEdge): JSX.EventHandlerUnion<HTMLElement, PointerEvent> =>
    (event) => {
      if (event.button !== 0) return
      event.preventDefault()
      event.stopPropagation()
      beginSession(event.clientX, event.clientY, edge)
    }

  return {
    shellStyle,
    positioned,
    isInteracting,
    startMove,
    startResize,
  }
}