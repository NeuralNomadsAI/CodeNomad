import assert from "node:assert/strict"
import test from "node:test"
import type { BrowserWindow, IpcMainInvokeEvent } from "electron"
import { validateMainFrame } from "./ipc-security"
import { resolveConfiguredRendererOrigins } from "./renderer-origin"

test("packaged renderer origins exclude development server environment URLs", () => {
  assert.deepEqual(
    resolveConfiguredRendererOrigins(
      "https://127.0.0.1:43123/workspace",
      true,
      ["http://localhost:3000/app", "http://127.0.0.1:5173/loading.html"],
    ),
    ["https://127.0.0.1:43123"],
  )
})

test("development renderer origins include configured development servers", () => {
  assert.deepEqual(
    resolveConfiguredRendererOrigins(
      "http://127.0.0.1:43123/workspace",
      false,
      ["http://localhost:3000/app", "http://localhost:3000/loading.html"],
    ),
    ["http://127.0.0.1:43123", "http://localhost:3000"],
  )
})

test("the startup status exception authorizes only the bundled loading document in the registered main frame", () => {
  const loadingUrl = "file:///opt/CodeNomad%20Desktop/resources/app.asar/dist/renderer/loading.html"
  const mainFrame = { url: loadingUrl }
  let currentUrl = loadingUrl
  const webContents = { mainFrame, getURL: () => currentUrl }
  const window = { webContents, isDestroyed: () => false } as unknown as BrowserWindow
  const event = { sender: webContents, senderFrame: mainFrame } as unknown as IpcMainInvokeEvent

  assert.doesNotThrow(() => validateMainFrame(event, window, [], loadingUrl))
  assert.throws(() => validateMainFrame(event, window, []), /allowed renderer origin/)
  assert.throws(() => validateMainFrame({ ...event, senderFrame: { ...mainFrame } } as IpcMainInvokeEvent, window, [], loadingUrl),
    /registered main frame/)

  currentUrl = "file:///tmp/loading.html"
  assert.throws(() => validateMainFrame(event, window, [], loadingUrl), /allowed renderer origin/)
  mainFrame.url = currentUrl
  assert.throws(() => validateMainFrame(event, window, [], loadingUrl), /allowed renderer origin/)
})
