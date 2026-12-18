import { randomBytes } from "node:crypto"
import childProcess from "node:child_process"
import fs, { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"

export const AUTOMATION_BRIDGE_PATH = "/api/opencode-plugin/automation"
export const MAX_REGISTRATIONS = 64
const MAX_LOCAL_REGISTRY_FILES = 4096
export const MAX_REGISTRATION_BYTES = 4 * 1024
const REGISTRATION_NAME = /^(\d+)-(\d+)-[A-Za-z0-9_-]+\.json$/
export const WINDOWS_INTEROP = Symbol("windowsInterop")

type WindowsDiscovery = string | false | null
let cachedWslWindowsLocalAppData: { key: string; value: WindowsDiscovery; expiresAt: number } | undefined
let pendingWslWindowsLocalAppData: { key: string; promise: Promise<WindowsDiscovery> } | undefined

export interface AutomationBridgeRegistration {
  version: 1
  url: string
  token: string
  pid: number
  startedAt: number
}

export type DiscoveredBridgeRegistration = AutomationBridgeRegistration & { [WINDOWS_INTEROP]?: true }

export type BridgeDirectoryOptions = {
  platform?: NodeJS.Platform
  env?: NodeJS.ProcessEnv
  home?: string
  windowsLocalAppData?: WindowsDiscovery
  strict?: boolean
}

export function automationBridgeDirectory(options: BridgeDirectoryOptions = {}): string {
  const platform = options.platform ?? process.platform
  const env = options.env ?? process.env
  const paths = platform === "win32" ? path.win32 : path.posix
  const home = options.home ?? os.homedir()
  return platform === "win32" && env.LOCALAPPDATA
    ? paths.join(env.LOCALAPPDATA, "CodeNomad", "automation-bridges")
    : env.XDG_RUNTIME_DIR
      ? paths.join(env.XDG_RUNTIME_DIR, "codenomad", "automation-bridges")
      : paths.join(home, ".config", "codenomad", "automation-bridges")
}

export async function automationBridgeDirectories(options: BridgeDirectoryOptions = {}): Promise<string[]> {
  const platform = options.platform ?? process.platform
  const env = options.env ?? process.env
  const primary = automationBridgeDirectory(options)
  if (platform !== "linux" || !env.WSL_DISTRO_NAME) return [primary]
  const windowsLocalAppData = options.windowsLocalAppData !== undefined ? options.windowsLocalAppData : await resolveWslWindowsLocalAppData(env)
  if (options.strict && !windowsLocalAppData) {
    throw new Error("Windows backend discovery is unavailable")
  }
  return windowsLocalAppData
    ? [...new Set([primary, path.posix.join(windowsLocalAppData, "CodeNomad", "automation-bridges")])]
    : [primary]
}

export async function discoverAutomationBridgeDirectories(signal?: AbortSignal, options: BridgeDirectoryOptions = {}): Promise<string[]> {
  signal?.throwIfAborted()
  const env = options.env ?? process.env
  if ((options.platform ?? process.platform) !== "linux" || !env.WSL_DISTRO_NAME) return automationBridgeDirectories(options)
  const windowsLocalAppData = options.windowsLocalAppData !== undefined ? options.windowsLocalAppData
    : await resolveWslWindowsLocalAppData(env, { signal, cacheFailures: false })
  signal?.throwIfAborted()
  return automationBridgeDirectories({ ...options, windowsLocalAppData })
}

function windowsDiscoveryOutput(file: string, args: string[], encoding: "utf8" | "utf16le",
  env: NodeJS.ProcessEnv, signal?: AbortSignal): Promise<string> {
  return new Promise((resolve, reject) => childProcess.execFile(file, args, { env, signal, encoding, timeout: 2_000, maxBuffer: MAX_REGISTRATION_BYTES, windowsHide: true },
    (error, stdout) => error ? reject(error) : resolve(stdout)))
}

function resolveWslWindowsLocalAppData(env: NodeJS.ProcessEnv, { signal, cacheFailures: rememberFailures = true }: {
  signal?: AbortSignal; cacheFailures?: boolean
} = {}): Promise<WindowsDiscovery> {
  const key = `${env.WSL_DISTRO_NAME}\0${env.PATH}`
  if (cachedWslWindowsLocalAppData?.key === key && (typeof cachedWslWindowsLocalAppData.value === "string"
    || rememberFailures && cachedWslWindowsLocalAppData.expiresAt > Date.now())) return Promise.resolve(cachedWslWindowsLocalAppData.value)
  if (rememberFailures && !signal && pendingWslWindowsLocalAppData?.key === key) return pendingWslWindowsLocalAppData.promise
  const promise = (async (): Promise<WindowsDiscovery> => {
    try {
      const variables = await windowsDiscoveryOutput("cmd.exe", ["/d", "/s", "/u", "/c", "set LOCALAPPDATA"], "utf16le", env, signal)
      signal?.throwIfAborted()
      const windowsPath = /^LOCALAPPDATA=([^\r\n]+)\r?$/im.exec(variables)?.[1]
      if (!windowsPath) return null
      const translated = (await windowsDiscoveryOutput("wslpath", ["-u", windowsPath], "utf8", env, signal)).replace(/\r?\n$/, "")
      signal?.throwIfAborted()
      return path.posix.isAbsolute(translated) ? translated : null
    } catch (error) {
      signal?.throwIfAborted()
      return ["ENOENT", "ENOEXEC"].includes((error as NodeJS.ErrnoException).code ?? "") ? false : null
    }
  })().then(value => {
    if (rememberFailures || typeof value === "string") cachedWslWindowsLocalAppData = { key, value, expiresAt: typeof value === "string" ? Infinity : Date.now() + 2_000 }
    return value
  }).finally(() => { if (pendingWslWindowsLocalAppData?.promise === promise) pendingWslWindowsLocalAppData = undefined })
  if (rememberFailures && !signal) pendingWslWindowsLocalAppData = { key, promise }
  return promise
}

export function createAutomationBridgeRegistration(url: string): AutomationBridgeRegistration {
  return {
    version: 1,
    url: new URL(AUTOMATION_BRIDGE_PATH, url).href,
    token: randomBytes(32).toString("base64url"),
    pid: process.pid,
    startedAt: Date.now(),
  }
}

export async function publishAutomationBridge(registration: AutomationBridgeRegistration): Promise<() => Promise<void>> {
  const directory = automationBridgeDirectory()
  await mkdir(directory, { recursive: true })
  await pruneDeadLocalRegistrations(directory)
  const published = { ...registration, startedAt: Date.now() }
  const target = path.join(directory, `${published.startedAt}-${published.pid}-${published.token.slice(0, 12)}.json`)
  await writeAtomic(target, `${JSON.stringify(published)}\n`)
  return () => rm(target, { force: true })
}

export async function removeLegacyAutomationPlugin(
  configRoot = process.env.XDG_CONFIG_HOME || path.join(os.homedir(), ".config"),
): Promise<boolean> {
  const pluginPath = path.join(configRoot, "opencode", "plugins", "codenomad-automation.ts")
  let source: string
  try {
    source = await readFile(pluginPath, "utf8")
  } catch {
    return false
  }
  if (!isLegacyAutomationPlugin(source)) return false
  await rm(pluginPath, { force: true })
  return true
}

export function isLegacyAutomationPlugin(source: string): boolean {
  const match = /^export \{ default \} from ("(?:[^"\\]|\\.)*")\s*$/.exec(source)
  if (!match) return false
  let target: URL
  try {
    target = new URL(JSON.parse(match[1]) as string)
  } catch {
    return false
  }
  if (target.protocol !== "file:" || !/(?:\/server\/dist|\/packages\/server\/src)\/opencode\/automation-plugin\.(?:js|ts)$/.test(target.pathname)) {
    return false
  }
  return true
}

async function writeAtomic(target: string, content: string): Promise<void> {
  const temporary = `${target}.${process.pid}.${randomBytes(6).toString("hex")}.tmp`
  await writeFile(temporary, content, { encoding: "utf8", mode: 0o600 })
  await rename(temporary, target)
}

function isProcessAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0 || pid > 0x7fffffff) return false
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return (error as NodeJS.ErrnoException).code !== "ESRCH"
  }
}

function registrationFile(name: string, local: boolean) {
  const match = REGISTRATION_NAME.exec(name)
  if (!match) return undefined
  const pid = Number(match[2])
  return { name, startedAt: Number(match[1]), deadPublisher: local && !isProcessAlive(pid) }
}

type RegistrationFile = NonNullable<ReturnType<typeof registrationFile>>

async function readRegistration(target: string, { throwReadErrors = false, checkCurrent }: {
  throwReadErrors?: boolean; checkCurrent?: () => void
} = {}): Promise<AutomationBridgeRegistration | null | undefined> {
  const buffer = Buffer.alloc(MAX_REGISTRATION_BYTES + 1)
  let bytesRead = 0
  try {
    const file = await fs.open(target, "r")
    try {
      checkCurrent?.()
      bytesRead = (await file.read(buffer, 0, buffer.length, 0)).bytesRead
    } finally {
      await file.close()
    }
  } catch (error) {
    checkCurrent?.()
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null
    if (throwReadErrors) throw error
    return undefined
  }
  try {
    if (bytesRead > MAX_REGISTRATION_BYTES) return undefined
    const value = JSON.parse(buffer.subarray(0, bytesRead).toString("utf8")) as Partial<AutomationBridgeRegistration>
    if (value.version !== 1 || typeof value.url !== "string" || typeof value.token !== "string"
      || !Number.isSafeInteger(value.pid) || value.pid! <= 0
      || !Number.isSafeInteger(value.startedAt) || value.startedAt! <= 0) return undefined
    const url = new URL(value.url)
    if (url.protocol !== "http:" || url.hostname !== "127.0.0.1" || url.pathname !== AUTOMATION_BRIDGE_PATH) return undefined
    return value as AutomationBridgeRegistration
  } catch {
    return undefined
  }
}

async function pruneDeadLocalRegistrations(directory: string): Promise<void> {
  try {
    const stream = await fs.opendir(directory)
    const entries: RegistrationFile[] = []
    for await (const entry of stream) {
      if (!entry.isFile()) continue
      const file = registrationFile(entry.name, true)
      if (!file) continue
      entries.push(file)
      if (entries.length > MAX_LOCAL_REGISTRY_FILES * 2) {
        entries.sort((left, right) => right.startedAt - left.startedAt)
        entries.length = MAX_LOCAL_REGISTRY_FILES
      }
    }
    entries.sort((left, right) => right.startedAt - left.startedAt)
    entries.length = Math.min(entries.length, MAX_LOCAL_REGISTRY_FILES)
    for (const entry of entries) {
      const target = path.join(directory, entry.name)
      const registration = await readRegistration(target)
      if (entry.deadPublisher || registration && !isProcessAlive(registration.pid)) await rm(target, { force: true })
    }
  } catch {
    // Registry cleanup is best effort; publication and discovery still proceed.
  }
}

export async function registrations({ pruneStale = true, strict = false }: { pruneStale?: boolean; strict?: boolean } = {},
  signal?: AbortSignal, checkCurrent = () => signal?.throwIfAborted()): Promise<DiscoveredBridgeRegistration[]> {
  const found: DiscoveredBridgeRegistration[] = []
  const options: BridgeDirectoryOptions = { strict }
  const directories = signal ? await discoverAutomationBridgeDirectories(signal, options) : await automationBridgeDirectories(options)
  for (const [directoryIndex, directory] of directories.entries()) {
    checkCurrent()
    const entries: RegistrationFile[] = []
    const entryLimit = directoryIndex === 0 ? MAX_LOCAL_REGISTRY_FILES : MAX_REGISTRATIONS
    let opened = false
    try {
      const stream = await fs.opendir(directory)
      opened = true
      try { checkCurrent() }
      catch (error) { await stream.close().catch(() => undefined); throw error }
      for await (const entry of stream) {
        checkCurrent()
        const file = registrationFile(entry.name, directoryIndex === 0)
        if (!file) continue
        if (!entry.isFile()) {
          if (strict && !file.deadPublisher) throw new Error("Backend registration is unreadable")
          continue
        }
        entries.push(file)
        if (strict && entries.length > entryLimit) throw new Error("Backend discovery exceeded its bound")
        if (entries.length > entryLimit * 2) {
          entries.sort((left, right) => right.startedAt - left.startedAt)
          entries.length = entryLimit
        }
      }
    } catch (error) {
      checkCurrent()
      if (strict && (opened || (error as NodeJS.ErrnoException).code !== "ENOENT")) throw error
      continue
    }
    entries.sort((left, right) => right.startedAt - left.startedAt)
    entries.length = Math.min(entries.length, entryLimit)
    for (const entry of entries) {
      checkCurrent()
      const target = path.join(directory, entry.name)
      if (entry.deadPublisher) {
        if (pruneStale) await rm(target, { force: true }).catch(() => undefined)
        continue
      }
      const registration = await readRegistration(target, { throwReadErrors: strict, checkCurrent }) as DiscoveredBridgeRegistration | null | undefined
      checkCurrent()
      if (registration === null) continue
      if (!registration) {
        if (strict) throw new Error("Backend registration is unreadable")
        continue
      }
      if (directoryIndex === 0 && !isProcessAlive(registration.pid)) {
        if (pruneStale) await rm(target, { force: true }).catch(() => undefined)
        continue
      }
      if (process.platform === "linux" && process.env.WSL_DISTRO_NAME && directoryIndex > 0) registration[WINDOWS_INTEROP] = true
      found.push(registration)
      if (strict && found.length > MAX_REGISTRATIONS) throw new Error("Backend discovery exceeded its bound")
    }
  }
  checkCurrent()
  return found.sort((left, right) => right.startedAt - left.startedAt).slice(0, MAX_REGISTRATIONS)
}
