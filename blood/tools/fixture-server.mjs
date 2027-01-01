// The Blood server in the place of the Rust one in `scripts/codenomad-rs-native.mjs`, named by CODENOMAD_FIXTURE_SERVER:
// its own command line, and the private OpenCode found as it finds any, through the `opencode` command.
import { mkdirSync, writeFileSync } from "node:fs"
import path from "node:path"
import { launchFixture } from "../../packages/rune-app/fixtures/fixture-host.mjs"
import { prepareRustFixtureLaunch } from "../../scripts/native-fixture-environment.mjs"

let launches = 0

/** `env` is what the Rust server would get; its relay and password are in it. */
export function launch(binary, root, identity, { env, cwd, noGit, redact }) {
  const prepared = prepareRustFixtureLaunch([root, identity, "0", "fixture-opencode"], env, { noGit })
  const data = identity.slice(0, -5) + ".data"
  mkdirSync(data, { recursive: true })
  const windows = process.platform === "win32"
  const cli = path.join(root, `fixture-opencode-${launches++}${windows ? ".cmd" : ""}`)
  const says = { "--version": "2.6.7", "service status": env.CNRS_FIXTURE_URL, "service get password": env.CNRS_FIXTURE_PASSWORD,
    "debug paths config": env.OPENCODE_CONFIG_DIR, "debug paths state": path.join(root, "state") }
  // `%*` holds the arguments; a command it does not know fails, so no OpenCode is ever started or stopped.
  writeFileSync(cli, windows
    ? ["@echo off", ...Object.entries(says).map(([asked, said]) => `if "%*"=="${asked}" (echo ${said}& exit /b 0)`), "exit /b 3", ""].join("\r\n")
    : ["#!/bin/sh", 'case "$*" in', ...Object.entries(says).map(([asked, said]) => `"${asked}") echo '${said}';;`), "*) exit 3;;", "esac", ""].join("\n"),
    { mode: 0o755 })
  const args = ["serve", "--config", path.join(data, "config.yaml"), "--https=false", "--http=true", "--http-port", "0", "--workspace-root", root, "--opencode", cli]
  return launchFixture(binary, args, { cwd, redact, shutdown: "codenomad:shutdown\n", env: {
    ...Object.fromEntries(Object.entries(prepared.env).filter(([name]) => !name.startsWith("CNRS_"))),
    ...Object.fromEntries(["OPENCODE_DB", "OPENCODE_CONFIG_DIR"].filter(name => env[name]).map(name => [name, env[name]])),
    CODENOMAD_SERVER_PASSWORD: env.CNRS_SERVER_PASSWORD, CODENOMAD_REMOTE_CONTROL: "disabled",
    ...(env.CNRS_FIXTURE_MISSIONS_RUN || env.CODENOMAD_MISSIONS_ENGINE ? { CODENOMAD_MISSIONS_ENGINE: "server" } : {}),
  } })
}

export const origin = stdout => stdout.match(/^Local Connection URL : (http:\/\/127\.0\.0\.1:\d+)\r?$/m)?.[1]
