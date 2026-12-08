import assert from "node:assert/strict"
import { lstat, readFile, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { parseWindowsCommandLine, resolveLocalExecutable } from "./native-fixture-http.mjs"
import { disposableAccount, loginCommand, removeFixtureServiceFiles, reservePort, serviceFixtureCleanup, serviceInfo, verifyLocalProfilePath, verifyLocalServiceProfile, verifyLoginEnvironment, verifyRunningWslFixture, verifyWslServiceProfile, withLoginAccountLock, withLoginStartRoutes, writeLoginReceipt } from "./fixtures/opencode-login-start.mjs"

assert.equal(process.platform, "win32")
const account = await disposableAccount()
const recovering = process.argv[2] === "--cleanup"
const args = process.argv.slice(recovering ? 3 : 2)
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
  function Sid([string]$id) {
    if ($id -match '^S-1-') { return $id }
    return [Security.Principal.NTAccount]::new($id).Translate([Security.Principal.SecurityIdentifier]).Value
  }
  $i=Get-ScheduledTaskInfo ${task}
  @{
    sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    trigger=(Sid $x.Task.Triggers.LogonTrigger.UserId)
    principal=(Sid $t.Principal.UserId); description=$t.Description
    triggers=@($x.Task.Triggers.ChildNodes | ForEach-Object {$_.LocalName})
    logon=[string]$x.Task.Principals.Principal.LogonType; level=[string]$t.Principal.RunLevel
    actionCount=@($t.Actions).Count; execute=$t.Actions[0].Execute; arguments=$t.Actions[0].Arguments
    directory=$t.Actions[0].WorkingDirectory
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
const wsl = path.join(system, "wsl.exe")
const runWsl = passed => loginCommand(wsl, passed, account.home, { ...account.env, WSL_UTF8: "1" })
const linux = passed => runWsl(["--distribution", distro, "--exec", ...passed])
const launcher = path.join(account.env.LOCALAPPDATA, "CodeNomadOpenCodeLogin", "opencode-login-launcher.exe")
const verifyNewLauncher = async () => {
  await verifyLocalProfilePath(path.dirname(launcher))
  await assert.rejects(lstat(launcher), { code: "ENOENT" }, "The disposable launcher destination must be absent")
}
const receipt = path.join(account.home, ".codenomad-login-windows-run.json")
const taskIntent = `${receipt}.task`

await withLoginAccountLock(account, async assertLocked => {
// The registered task name is machine-wide. Refuse an existing task on a fresh run.
await verifyTaskEnvironment({ fresh: !recovering })
let journal
await verifyLocalProfilePath(receipt, true)
await verifyLocalProfilePath(taskIntent, true)
if (recovering) {
  journal = JSON.parse(await readFile(receipt, "utf8"))
  assert.ok(journal.version === 1 && journal.portEdited === true && Number.isInteger(journal.port) &&
    journal.port > 0 && journal.port <= 65535 && new Date(journal.createdAt).toISOString() === journal.createdAt,
  "Use the receipt from this fixture's interrupted run")
} else {
  assert.equal(await readTask(), null, "Refusing to touch an existing login task")
  await verifyNewLauncher()
  await assert.rejects(lstat(receipt), { code: "ENOENT" }, "Recover the previous login fixture with --cleanup")
  await assert.rejects(lstat(taskIntent), { code: "ENOENT" }, "The task intent belongs to an interrupted run")
}
await verifyLocalServiceProfile(account.home, undefined, { pristine: !recovering })
{
  let cli, selected, runCli, readRegistration, listenerProof, stopWslDaemon, checkPristine, removeServiceFiles
  const isWslLaunch = process => {
    if (process.name.toLowerCase() !== "wsl.exe" || !process.line) return false
    const [, option, name, exec, executable, verb, flag, ...rest] = parseWindowsCommandLine(process.line)
    return option === "--distribution" && name?.toLowerCase() === distro.toLowerCase() &&
      exec === "--exec" && executable === cli && verb === "serve" && flag === "--service" && !rest.length
  }
  if (distro) {
    cli = args[2]
    const fixture = await verifyRunningWslFixture(distro, cli, runWsl)
    const { home, user } = fixture
    distro = fixture.distro
    assert.equal(await linux(["/usr/bin/id", "-un"]), user, "The marker belongs to the default WSL user")
    stopWslDaemon = async () => {
      const command = `${cli.replaceAll(".", "\\.")} serve --service`
      const daemonRunning = async () => {
        try { await linux(["/usr/bin/pgrep", "-u", user, "-x", "-f", command]); return true }
        catch (error) { if (error.code === 1) return false; throw error }
      }
      if (!await daemonRunning()) return false
      try { await linux(["/usr/bin/pkill", "-TERM", "-u", user, "-x", "-f", command]) }
      catch (error) { if (error.code !== 1) throw error }
      await until(async () => !await daemonRunning(), "the fixture WSL daemon stops", 10_000)
      return true
    }
    selected = `\\\\wsl.localhost\\${distro}${cli.replaceAll("/", "\\")}`
    runCli = passed => linux([cli, ...passed])
    const profile = await verifyWslServiceProfile(home, linux, recovering ? undefined : runCli, { pristine: !recovering })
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
    const profile = await verifyLocalServiceProfile(account.home, recovering ? undefined : runCli, { pristine: !recovering })
    checkPristine = () => verifyLocalServiceProfile(account.home)
    removeServiceFiles = () => removeFixtureServiceFiles(profile)
    readRegistration = state => {
      assert.equal(path.normalize(state), profile.state)
      return readFile(path.join(profile.state, "service.json"), "utf8")
    }
  }
  const service = (...passed) => runCli(["service", ...passed])
  let port
  if (recovering) {
    assert.equal(journal.selected, selected, "Recovery must select the CLI recorded by this fixture")
    port = journal.port
  } else {
    assert.equal(await service("status"), "stopped")
    const listeners = distro ? await linux(["/usr/bin/ss", "-Hltn"]) : ""
    const excludedPorts = listeners.split("\n").filter(Boolean).map(row => {
      const port = Number(row.trim().split(/\s+/)[3]?.split(":").at(-1))
      assert.ok(Number.isInteger(port) && port > 0 && port <= 65535, "Expected a numeric WSL listener port")
      return port
    })
    const reservation = await reservePort(0, { excludedPorts })
    await reservation.close()
    port = reservation.port
  }
  const expectedArgs = distro ? ["--", wsl, "--distribution", distro, "--exec", cli, "serve", "--service"]
    : ["--", cli, "serve", "--service"]
  const verifyRegisteredTask = row => {
    assertLocked()
    assert.ok(row, "The fixture task must exist")
    assert.equal(row.description, "CodeNomad: start OpenCode at login")
    assert.equal(row.principal, row.sid, "The task must belong to this disposable account")
    assert.deepEqual(row.triggers, ["LogonTrigger"])
    assert.equal(row.trigger, row.sid)
    assert.equal(row.logon, "InteractiveToken")
    assert.equal(row.level, "Limited")
    assert.equal(row.actionCount, 1)
    assert.equal(row.execute, launcher)
    assert.equal(row.directory, account.home)
    assert.deepEqual(parseWindowsCommandLine(`launcher ${row.arguments}`).slice(1), expectedArgs)
  }
  const disable = async route => {
    await verifyLocalProfilePath(launcher, true)
    assertLocked()
    const row = await readTask()
    if (row) verifyRegisteredTask(row)
    return route(false)
  }
  const proof = () => serviceInfo(runCli, readRegistration, port, { listenerProof, anonymous: !!distro })

  await withLoginStartRoutes(account, selected, async route => {
    if (!recovering) assert.equal(await route(), "off")
    let taskArmed = recovering && !!await lstat(taskIntent).catch(error => {
      if (error.code !== "ENOENT") throw error
    })
    const cleanup = serviceFixtureCleanup(async () => {
      if (!journal?.portEdited) return
      const confirmTaskDisabled = async () => {
        const row = await readTask()
        if (!row) return
        verifyRegisteredTask(row)
        assert.equal(row.state, "Disabled", "The fixture scheduled task is still enabled")
      }
      const drainWindowsLaunches = async () => {
        const selectedImage = distro ? "$null" : `'${cli.replaceAll("'", "''")}'`
        const launcherImage = `'${launcher.replaceAll("'", "''")}'`
        const rows = JSON.parse(await ps(`
          $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
          $after=[DateTime]::Parse('${journal.createdAt}').ToUniversalTime()
          $bin=${selectedImage}
          $seen=@(
            foreach ($row in Get-CimInstance Win32_Process) {
              $daemon=$bin -and $row.ExecutablePath -ieq $bin -and $row.CommandLine -match ' serve --service$'
              $launcher=$row.ExecutablePath -ieq ${launcherImage}
              $wsl=!$bin -and $row.Name -ieq 'wsl.exe'
              if ((!$launcher -and !$daemon -and !$wsl) -or !$row.CreationDate -or
                  $row.CreationDate.ToUniversalTime() -lt $after) { continue }
              try { $owner=(Invoke-CimMethod -InputObject $row -MethodName GetOwnerSid).Sid }
              catch {
                if (Get-Process -Id $row.ProcessId -ErrorAction SilentlyContinue) { throw }
                continue
              }
              if ($owner -ne $sid) { continue }
              @{ name=$row.Name; line=$row.CommandLine; launcher=$launcher; daemon=[bool]$daemon }
              if (!$daemon) { continue }
              $p=Get-Process -Id $row.ProcessId -ErrorAction SilentlyContinue
              if (!$p) { continue }
              try {
                $null=$p.Handle
                if ($p.Path -ieq $bin -and
                    [Math]::Abs(($p.StartTime.ToUniversalTime()-$row.CreationDate.ToUniversalTime()).TotalMilliseconds) -lt 2) {
                  $p.Kill()
                  if (!$p.WaitForExit(3000)) { throw 'Fixture process did not exit' }
                }
              } finally { $p.Dispose() }
            }
          )
          ConvertTo-Json -Compress -InputObject $seen
        `))
        return rows.some(process => process.launcher || process.daemon || (distro && isWslLaunch(process)))
      }
      try {
        assertLocked()
        await verifyTaskEnvironment()
        if (taskArmed) {
          await verifyLocalProfilePath(launcher, true)
          const row = await readTask()
          if (row) {
            verifyRegisteredTask(row)
            await ps(`Disable-ScheduledTask ${task} | Out-Null`)
            const current = await readTask()
            if (current) {
              verifyRegisteredTask(current)
              if ([row.state, current.state].includes("Running")) await ps(`Stop-ScheduledTask ${task}`)
            }
          }
          assert.equal(await disable(route), "off")
          await confirmTaskDisabled()
          let quietSince
          await until(async () => {
            // A foreground WSL client may be waiting on the daemon.
            const daemonSeen = await stopWslDaemon?.()
            if (await drainWindowsLaunches() || daemonSeen) quietSince = undefined
            else {
              const now = performance.now()
              quietSince ??= now
              if (now - quietSince >= 3_000) return true
            }
            await delay(200)
            return false
          }, "the login launcher and OpenCode stay stopped for 3 seconds", 25_000)
          await confirmTaskDisabled()
          await until(async () => {
            await verifyLocalProfilePath(launcher, true)
            assertLocked()
            try { await rm(launcher, { force: true }); return true } catch (error) {
              if (!["EACCES", "EBUSY", "EPERM"].includes(error.code)) throw error
              return false
            }
          }, "remove the drained login launcher", 3_000)
        } else {
          assert.equal(await readTask(), null, "A login task exists without fixture task intent")
        }
        assertLocked()
      } catch (cause) {
        throw new Error(`Login-start cleanup kept the service configuration and receipt: ${cause.message}`, { cause })
      }
      await removeServiceFiles()
      await rm(taskIntent, { force: true })
      await rm(receipt)
    })
    try {
      if (recovering) return
      await cleanup.mutate(async () => {
        assertLocked()
        await verifyTaskEnvironment({ fresh: true })
        await checkPristine()
        await verifyNewLauncher()
        assert.equal(await readTask(), null, "Refusing to configure the fixture over an existing task")
        assertLocked()
        const plan = { version: 1, selected, port, portEdited: true, createdAt: new Date().toISOString() }
        await writeLoginReceipt(receipt, plan)
        journal = plan
        await service("set", "port", String(port))
      })
      assert.equal(await cleanup.mutate(async () => {
        assertLocked()
        await verifyNewLauncher()
        await writeFile(taskIntent, "", { flag: "wx", flush: true })
        taskArmed = true
        assert.equal(await readTask(), null, "Refusing to replace an existing scheduled task")
        assertLocked()
        return route(true)
      }), "on")
      assert.equal(await cleanup.mutate(async () => {
        await verifyLocalProfilePath(launcher, true)
        assertLocked()
        verifyRegisteredTask(await readTask())
        return route(true)
      }), "on")
      const registered = await readTask()
      verifyRegisteredTask(registered)
      const bytes = await readFile(launcher)
      const pe = bytes.readUInt32LE(0x3c)
      assert.equal(bytes.readUInt16LE(pe + 0x5c), 2, "the copied launcher is a GUI-subsystem image")
      assert.equal(await service("status"), "stopped", "enable waits for a logon trigger")

      const visibleBefore = new Set(await visibleWindows())
      await cleanup.mutate(async () => {
        assertLocked()
        await verifyTaskEnvironment()
        verifyRegisteredTask(await readTask())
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
      const running = distro ? rows.filter(isWslLaunch) : rows.filter(process => process.image === cli)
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

      assert.equal(await cleanup.mutate(() => disable(route)), "off")
      assert.equal(await cleanup.mutate(() => disable(route)), "off")
      assert.equal(await readTask(), null)
      assert.deepEqual(await proof(), info, "disabling login start does not stop or replace the daemon")
    } finally { await cleanup.cleanup() }
  })
  if (!recovering) assert.equal(await service("status"), "stopped")
}

console.log(`PASS ${distro ? "Windows-to-WSL" : "Windows"} login-start ${recovering ? "recovery" : "task and hidden detached service"}`)
})
