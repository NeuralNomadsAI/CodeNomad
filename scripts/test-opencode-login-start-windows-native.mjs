import assert from "node:assert/strict"
import { lstat, readFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { parseWindowsCommandLine, resolveLocalExecutable } from "./native-fixture-http.mjs"
import { disposableAccount, loginCommand, removeFixtureServiceFiles, reservePort, serviceFixtureCleanup, serviceInfo, verifyLocalProfilePath, verifyLocalServiceProfile, verifyLoginEnvironment, verifyPristineServiceProfile, verifyRunningWslFixture, verifyWslServiceProfile, withLoginStartRoutes } from "./fixtures/opencode-login-start.mjs"

assert.equal(process.platform, "win32")
const account = await disposableAccount()
const args = process.argv.slice(2)
let distro = args[0] === "--wsl" ? args[1] : undefined
assert.equal(args.length, distro ? 3 : 1, "<absolute OpenCode CLI> or --wsl CodeNomad-Native-Fixture <Linux CLI>")
const system = path.join(account.env.SystemRoot, "System32")
const ps = script => account.run(path.join(system, "WindowsPowerShell/v1.0/powershell.exe"), [
  "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(
    `$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; ${script}`, "utf16le").toString("base64"),
])
const verifyTaskEnvironment = async ({ fresh = false } = {}) => {
  // An InteractiveToken task uses the user's profile block, not the scrubbed
  // environment of the CLI running the fixture. Refuse an engine that may cache an older block.
  const entries = JSON.parse(await ps(`
    $sessionId=(Get-Process -Id $PID).SessionId
    if ($sessionId -eq 0) { throw 'Use the disposable interactive login session' }
    if (${fresh ? "$true" : "$false"} -and @(Get-Process taskeng -ErrorAction SilentlyContinue |
        Where-Object { $_.SessionId -eq $sessionId }).Count -ne 0) {
      throw 'An existing task engine may have cached another environment'
    }
    Add-Type -TypeDefinition 'using System;using System.Collections.Generic;using System.ComponentModel;using System.Runtime.InteropServices;
    public static class TaskProfile {
      [DllImport("userenv.dll", SetLastError=true)] static extern bool CreateEnvironmentBlock(out IntPtr block, IntPtr token, bool inherit);
      [DllImport("userenv.dll")] static extern bool DestroyEnvironmentBlock(IntPtr block);
      public static string[] Read(IntPtr token) {
        IntPtr block;
        if (!CreateEnvironmentBlock(out block, token, false)) throw new Win32Exception(Marshal.GetLastWin32Error());
        var result=new List<string>();
        try {
          for (int offset=0;;) {
            string entry=Marshal.PtrToStringUni(IntPtr.Add(block,offset));
            if (entry.Length==0) break;
            result.Add(entry);
            offset+=(entry.Length+1)*2;
          }
          return result.ToArray();
        } finally { DestroyEnvironmentBlock(block); }
      }
    }'
    $identity=[Security.Principal.WindowsIdentity]::GetCurrent()
    try {
      $entries=@([TaskProfile]::Read($identity.Token) | Where-Object {
        $_ -match '^(?:(?:XDG_|OPENCODE_)[^=]*|HOME|USERPROFILE|APPDATA|LOCALAPPDATA|PROGRAMDATA|WSLENV)='
      })
      ConvertTo-Json -Compress -InputObject $entries
    } finally { $identity.Dispose() }
  `))
  verifyLoginEnvironment(entries, "Task Scheduler user environment", { home: account.home, windows: true })
  for (const [name, expected] of [["APPDATA", account.env.APPDATA], ["LOCALAPPDATA", account.env.LOCALAPPDATA],
    ["PROGRAMDATA", account.env.ProgramData]]) {
    const value = entries.find(entry => entry.toUpperCase().startsWith(`${name}=`))?.slice(name.length + 1)
    assert.ok(value && path.win32.normalize(value).toLowerCase() === path.win32.normalize(expected).toLowerCase(),
      `The scheduled task must use the fixture ${name} path`)
  }
}
const task = "-TaskPath '\\' -TaskName 'CodeNomad-OpenCode-Login'"
const readTask = async () => JSON.parse(await ps(`
  try { $t=Get-ScheduledTask ${task} } catch {
    if ($_.CategoryInfo.Category -ne 'ObjectNotFound') { throw }; 'null'; exit 0
  }
  $x=[xml](Export-ScheduledTask ${task})
  $trigger=[string]$x.Task.Triggers.LogonTrigger.UserId
  if ($trigger -notmatch '^S-1-') {
    $trigger=[Security.Principal.NTAccount]::new($trigger).Translate([Security.Principal.SecurityIdentifier]).Value
  }
  $i=Get-ScheduledTaskInfo ${task}
  @{
    sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value; trigger=$trigger
    triggers=@($x.Task.Triggers.ChildNodes | ForEach-Object {$_.LocalName})
    logon=[string]$x.Task.Principals.Principal.LogonType; level=[string]$t.Principal.RunLevel
    execute=$t.Actions[0].Execute; arguments=$t.Actions[0].Arguments
    state=[string]$t.State; result=[int64]$i.LastTaskResult
  } | ConvertTo-Json -Compress
`))
const visibleWindows = async () => JSON.parse(await ps(`
  Add-Type -TypeDefinition 'using System;using System.Collections.Generic;using System.Runtime.InteropServices;
  public static class Windows {
    public delegate bool Visit(IntPtr handle,IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Visit visit,IntPtr data);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr handle);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr handle,out uint pid);
    public static List<string> Visible() {
      var result=new List<string>();
      EnumWindows((handle,data)=>{if(IsWindowVisible(handle)){uint pid; GetWindowThreadProcessId(handle,out pid); result.Add(handle.ToInt64()+":"+pid);} return true;},IntPtr.Zero);
      return result;
    }
  }'
  ConvertTo-Json -Compress -InputObject @([Windows]::Visible())
`))
// The registered task name is machine-wide. Even a fresh account needs a fresh VM.
assert.equal(await readTask(), null, "Refusing to touch an existing login task")
await verifyTaskEnvironment({ fresh: true })
const wsl = path.join(system, "wsl.exe")
const runWsl = passed => loginCommand(wsl, passed, account.home, { ...account.env, WSL_UTF8: "1" })
const linux = passed => runWsl(["--distribution", distro, "--exec", ...passed])
const windowsProfile = await verifyLocalServiceProfile(account.home)
const launcher = path.join(account.env.LOCALAPPDATA, "CodeNomadOpenCodeLogin", "opencode-login-launcher.exe")
const verifyNewLauncher = async () => {
  await verifyLocalProfilePath(path.dirname(launcher))
  await assert.rejects(lstat(launcher), { code: "ENOENT" }, "The disposable launcher destination must be absent")
}
await verifyNewLauncher()

let cli, selected, runCli, readRegistration, listenerProof, stopWslLaunch, checkPristine, removeServiceFiles
try {
  if (distro) {
    cli = args[2]
    const fixture = await verifyRunningWslFixture(distro, cli, runWsl)
    const { home, user } = fixture
    distro = fixture.distro
    assert.equal(await linux(["/usr/bin/id", "-un"]), user, "The marker belongs to the default WSL user")
    stopWslLaunch = async () => {
      // A detached launch may not have registered yet. Only signal the exact
      // CLI and argv under the proven disposable user, never the distro.
      const command = `${cli.replaceAll(".", "\\.")} serve --service`
      try { await linux(["/usr/bin/pkill", "-TERM", "-u", user, "-x", "-f", command]) }
      catch (error) { if (error.code !== 1) throw error }
      await until(async () => {
        try { await linux(["/usr/bin/pgrep", "-u", user, "-x", "-f", command]); return false }
        catch (error) { if (error.code === 1) return true; throw error }
      }, "the fixture WSL launch stops", 10_000)
    }
    selected = `\\\\wsl.localhost\\${distro}${cli.replaceAll("/", "\\")}`
    runCli = passed => linux([cli, ...passed])
    const profile = await verifyWslServiceProfile(home, linux, runCli)
    checkPristine = () => verifyWslServiceProfile(home, linux)
    removeServiceFiles = async () => {
      await verifyWslServiceProfile(home, linux, undefined, { pristine: false })
      await linux(["/bin/rm", "-f", "--", `${profile.state}/service.json`, `${profile.config}/service.json`])
    }
    readRegistration = async state => {
      assert.ok(state.startsWith(`${home}/`) && !state.split("/").includes(".."))
      assert.equal(await linux(["/usr/bin/realpath", "-e", "--", state]), profile.state)
      return linux(["/bin/cat", `${profile.state}/service.json`])
    }
    listenerProof = async pid => {
      assert.equal(await linux(["/usr/bin/readlink", `/proc/${pid}/exe`]), cli)
      const argv = await linux(["/bin/cat", `/proc/${pid}/cmdline`])
      assert.deepEqual(argv.split("\0").filter(Boolean), [cli, "serve", "--service"])
      const listeners = await linux(["/usr/bin/ss", "-Hltnp", `sport = :${port}`])
      assert.match(listeners, new RegExp(`pid=${pid}\\b`))
    }
  } else {
    cli = resolveLocalExecutable(args[0], "disposable Windows OpenCode executable")
    selected = cli
    runCli = passed => account.run(cli, passed)
    const profile = await verifyLocalServiceProfile(account.home, runCli)
    checkPristine = () => verifyLocalServiceProfile(account.home)
    removeServiceFiles = () => removeFixtureServiceFiles(profile)
    readRegistration = state => {
      assert.equal(path.normalize(state), profile.state)
      return readFile(path.join(profile.state, "service.json"), "utf8")
    }
  }
  const service = (...passed) => runCli(["service", ...passed])
  assert.equal(await service("status"), "stopped")
  const reservation = await reservePort()
  await reservation.close()
  const port = reservation.port
  const proof = () => serviceInfo(runCli, readRegistration, port, { listenerProof, anonymous: !!distro })

  await withLoginStartRoutes(account, selected, async route => {
    assert.equal(await route(), "off")
    let armedAt, portEdited = false
    const cleanup = serviceFixtureCleanup(async () => {
      if (!portEdited) return
      await verifyTaskEnvironment()
      if (armedAt) await verifyLocalProfilePath(launcher, true)
      try {
        if (!armedAt) return
        // Quiesce the task first so it cannot launch after the final process check.
        await ps(`
          try { $row=Get-ScheduledTask ${task} } catch {
            if ($_.CategoryInfo.Category -ne 'ObjectNotFound') { throw }; exit 0
          }
          if ($row.Description -cne 'CodeNomad: start OpenCode at login') { throw 'Foreign login task' }
          Disable-ScheduledTask ${task} | Out-Null
          if ($row.State -eq 'Running') { Stop-ScheduledTask ${task} }
        `)
      } finally {
        try { if (armedAt) assert.equal(await route(false), "off") } finally {
          if (armedAt && distro) await stopWslLaunch()
          if (armedAt && !distro) {
            const selectedImage = `'${cli.replaceAll("'", "''")}'`
            // Catch a detached startup before it has published a listener.
            await ps(`
                $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
                $after=[DateTime]::Parse('${armedAt.toISOString()}').ToUniversalTime()
                foreach ($row in Get-CimInstance Win32_Process) {
                  if ($row.ExecutablePath -ine ${selectedImage} -or $row.CommandLine -notmatch ' serve --service$' -or
                      $row.CreationDate.ToUniversalTime() -lt $after) { continue }
                  if ((Invoke-CimMethod -InputObject $row -MethodName GetOwnerSid).Sid -ne $sid) { continue }
                  $p=Get-Process -Id $row.ProcessId -ErrorAction SilentlyContinue
                  if (!$p) { continue }
                  try {
                    $null=$p.Handle
                    if ($p.Path -ieq ${selectedImage} -and
                        [Math]::Abs(($p.StartTime.ToUniversalTime()-$row.CreationDate.ToUniversalTime()).TotalMilliseconds) -lt 2) {
                      $p.Kill()
                      if (!$p.WaitForExit(3000)) { throw 'Fixture process did not exit' }
                    }
                  } finally { $p.Dispose() }
                }
            `)
          }
          await removeServiceFiles()
        }
      }
    })
    try {
      await cleanup.mutate(async () => {
        await verifyTaskEnvironment({ fresh: true })
        await checkPristine()
        await verifyNewLauncher()
        portEdited = true
        await service("set", "port", String(port))
      })
      assert.equal(await cleanup.mutate(async () => {
        await verifyNewLauncher()
        armedAt = new Date()
        return route(true)
      }), "on")
      assert.equal(await cleanup.mutate(async () => {
        await verifyLocalProfilePath(launcher, true)
        return route(true)
      }), "on")
      const registered = await readTask()
      assert.deepEqual(registered.triggers, ["LogonTrigger"])
      assert.equal(registered.trigger, registered.sid)
      assert.equal(registered.logon, "InteractiveToken")
      assert.equal(registered.level, "Limited")
      assert.equal(registered.execute, launcher)
      const quote = value => value.includes(" ") ? `"${value}"` : value
      assert.equal(registered.arguments, (distro
        ? ["--", wsl, "--distribution", distro, "--exec", cli, "serve", "--service"]
        : ["--", cli, "serve", "--service"]).map(quote).join(" "))
      const bytes = await readFile(launcher)
      const pe = bytes.readUInt32LE(0x3c)
      assert.equal(bytes.readUInt16LE(pe + 0x5c), 2, "the copied launcher is a GUI-subsystem image")
      assert.equal(await service("status"), "stopped", "enable waits for a logon trigger")

      const visibleBefore = new Set(await visibleWindows())
      await cleanup.mutate(async () => {
        await verifyTaskEnvironment()
        await ps(`Start-ScheduledTask ${task}`)
      })
      const info = await proof()
      assert.equal(info.version, (await runCli(["--version"])).split(/\s+/).at(-1).replace(/^v/, ""))
      await until(async () => {
        const row = await readTask()
        return row?.state === "Ready" && row.result === 0
      }, "hidden launcher exits with success while the service stays live", 30_000)

      const processes = JSON.parse(await ps(`
        @(
          Get-CimInstance Win32_Process | Where-Object {
            $_.ProcessId -eq ${distro ? 0 : info.pid} -or $_.Name -eq 'wsl.exe' -or
            $_.Name -in @('opencode-login-launcher.exe','conhost.exe','OpenConsole.exe','WindowsTerminal.exe','wslhost.exe')
          } | ForEach-Object {
            $p=Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
            @{ name=$_.Name; id=$_.ProcessId; line=$_.CommandLine; image=$_.ExecutablePath; window=[int64]$p.MainWindowHandle }
          }
        ) | ConvertTo-Json -Compress
      `) || "[]")
      const rows = Array.isArray(processes) ? processes : [processes]
      assert.ok(!rows.some(process => process.image === launcher), "Task Scheduler no longer owns a launcher process")
      const running = distro ? rows.filter(process => {
        if (process.name.toLowerCase() !== "wsl.exe" || !process.line) return false
        const [, option, name, exec, executable, verb, flag, ...rest] = parseWindowsCommandLine(process.line)
        return option === "--distribution" && name?.toLowerCase() === distro.toLowerCase() &&
          exec === "--exec" && executable === cli && verb === "serve" && flag === "--service" && !rest.length
      }) : rows.filter(process => process.image === cli)
      // The System32 client can forward the same argv to the packaged WSL client.
      if (distro) assert.ok(running.length >= 1 && running.length <= 2, "expected the WSL launcher or forwarding pair")
      else {
        assert.equal(running.length, 1)
        assert.match(running[0].line, /serve --service$/)
      }
      for (const process of running) assert.equal(process.window, 0)
      const testedWindows = new Set(rows.filter(process => !["wsl.exe", "opencode-login-launcher.exe"].includes(process.name))
        .concat(running).map(process => String(process.id)))
      assert.deepEqual((await visibleWindows()).filter(window =>
        !visibleBefore.has(window) && testedWindows.has(window.split(":")[1])), [],
      "the launch creates no visible daemon, WSL or console window")

      const disable = async () => {
        await verifyLocalProfilePath(launcher, true)
        return route(false)
      }
      assert.equal(await cleanup.mutate(disable), "off")
      assert.equal(await cleanup.mutate(disable), "off")
      assert.equal(await readTask(), null)
      assert.deepEqual(await proof(), info, "disabling login start does not stop or replace the daemon")
    } finally { await cleanup.cleanup() }
  })
  assert.equal(await service("status"), "stopped")
} finally {
  await verifyPristineServiceProfile(windowsProfile)
}

console.log(`PASS ${distro ? "Windows-to-WSL" : "Windows"} login-start task and hidden detached service`)
