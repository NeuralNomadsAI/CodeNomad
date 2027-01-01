# Tries the Blood application against reality: a private OpenCode and an existing Rust server in a throwaway
# profile, with a test repository that already has two sessions. Nothing of the user's own CodeNomad or
# OpenCode is read or written; ports are free ones. Closing the application stops everything and removes
# the profile. All children are in one Job Object, so nothing outlives this script.
# OpenCode asks before every shell command and file edit. A file "restart" in the profile, holding "server" or
# "opencode", restarts that one.
# Usage: pwsh -NoProfile -File blood\tools\try.ps1 [-Visible] [-Build] [-Keep] [-Desktop name]
#   -Visible  the window opens on the user's desktop instead of the hidden one (only with their consent)
#   -Build    rebuilds the application (it is built once when missing)
#   -Keep     keeps the profile and the logs
#   -Desktop  the hidden desktop: one per trial, for trials at the same time
param(
    [switch] $Visible, [switch] $Build, [switch] $Keep,
    [string] $App = 'R:\cn-blood\out\cn-try-app.exe',
    [string] $Server = 'R:\cn-cargo\rune-bump\debug\codenomad-rs.exe',
    [string] $OpenCode = 'R:\cn-native-cli\opencode-2.6.7\node_modules\@opencode\cli\bin\opencode.exe',
    [string] $Desktop = 'cn-try',
    [string] $Root, [switch] $Inner
)
$ErrorActionPreference = 'Stop'

if (!$Inner) {
    foreach ($file in $Server, $OpenCode) { if (!(Test-Path $file)) { "Missing: $file"; exit 2 } }
    if ($Build -or !(Test-Path $App)) {
        & (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.main.main -o $App
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    }
    if (!$Root) { $Root = Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) ('cn-try-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)) }
    New-Item -ItemType Directory $Root -Force | Out-Null
    $pass = @('-NoProfile', '-File', $PSCommandPath, '-Inner', '-Root', $Root, '-App', $App, '-Server', $Server, '-OpenCode', $OpenCode, '-Desktop', $Desktop)
    if ($Visible) { $pass += '-Visible' }
    try { & (Get-Process -Id $PID).Path @pass; $code = $LASTEXITCODE }
    finally {
        if (!$Keep) {
            for ($i = 0; $i -lt 20 -and (Test-Path $Root); $i++) { Remove-Item $Root -Recurse -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500 }
        }
        if (Test-Path $Root) { "Profile and logs: $Root" }
    }
    exit $code
}

# This process and every child join one job that dies with this process.
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class TryJob {
    [StructLayout(LayoutKind.Sequential)] struct Basic { public long a, b; public uint Flags; public UIntPtr c, d; public uint e; public UIntPtr f; public uint g, h; }
    [StructLayout(LayoutKind.Sequential)] struct Extended { public Basic Basic; public ulong a, b, c, d, e, f; public UIntPtr g, h, i, j; }
    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateJobObject(IntPtr a, string name);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool SetInformationJobObject(IntPtr job, int kind, ref Extended info, int size);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
    static IntPtr job;
    public static void Enter() {
        job = CreateJobObject(IntPtr.Zero, null);
        var info = new Extended(); info.Basic.Flags = 0x2000; // KILL_ON_JOB_CLOSE
        if (!SetInformationJobObject(job, 9, ref info, Marshal.SizeOf(info)) || !AssignProcessToJobObject(job, GetCurrentProcess()))
            throw new System.ComponentModel.Win32Exception();
    }
}
'@
[TryJob]::Enter()

function Free-Port { $l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
function Secret { [Guid]::NewGuid().ToString('N').Substring(0, 12) }
function Wait-For($what, [scriptblock] $check) {
    for ($i = 0; $i -lt 600; $i++) { $v = & $check; if ($v) { return $v }; Start-Sleep -Milliseconds 100 }
    throw "Timed out waiting for $what (logs in $Root, rerun with -Keep)"
}
function Start-Quiet($file, [string[]] $arguments, $log) {
    Start-Process -FilePath $file -ArgumentList $arguments -WorkingDirectory $Root -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput "$Root\$log.log" -RedirectStandardError "$Root\$log.err"
}

# A private profile: nothing inherited that names a store, a credential or an installation.
$git = Split-Path (Get-Command git.exe).Source
$node = (Get-Command node.exe).Source
$pwshHome = Split-Path (Get-Process -Id $PID).Path
foreach ($name in @(Get-ChildItem env: | ForEach-Object Name)) {
    if ($name -match '^(OPENCODE_|CNRS_|CODENOMAD_|CLI_|XDG_|GIT_|AWS_|AZURE_|GOOGLE_|CLOUDSDK_|npm_)|(_API_KEY|_TOKEN|_PASSWORD)$') { Remove-Item "env:$name" }
}
$home_ = "$Root\home"
$dirs = @{
    HOME = $home_; USERPROFILE = $home_; APPDATA = "$home_\AppData\Roaming"; LOCALAPPDATA = "$home_\AppData\Local"
    TEMP = "$Root\tmp"; TMP = "$Root\tmp"; XDG_CONFIG_HOME = "$home_\.config"; XDG_DATA_HOME = "$home_\.local\share"
    XDG_STATE_HOME = "$home_\.local\state"; XDG_CACHE_HOME = "$home_\.cache"; OPENCODE_CONFIG_DIR = "$Root\opencode-config"
}
foreach ($d in $dirs.GetEnumerator()) { New-Item -ItemType Directory $d.Value -Force | Out-Null; Set-Item "env:$($d.Key)" $d.Value }
$env:HOMEDRIVE = Split-Path $home_ -Qualifier; $env:HOMEPATH = $home_.Substring($env:HOMEDRIVE.Length)
$env:PATH = @((Split-Path $OpenCode), $git, "$env:SystemRoot\System32", $env:SystemRoot, $pwshHome) -join ';'
$env:OPENCODE_DB = "$Root\opencode.db"
$env:OPENCODE_DISABLE_MODELS_FETCH = '1'; $env:OPENCODE_DISABLE_AUTOUPDATE = '1'
$env:OPENCODE_DISABLE_PROJECT_CONFIG = '1'; $env:OPENCODE_CONFIG_PROJECT_DISABLE = '1'
# The only provider is try-model.mjs, on this machine: no real model can be called.
$model = Start-Quiet $node "`"$PSScriptRoot\try-model.mjs`"", "`"$Root\model.port`"" 'model'
$modelPort = Wait-For 'the trial model' { if ($model.HasExited) { throw (Get-Content "$Root\model.err" -Raw) }; Get-Content "$Root\model.port" -Raw -ErrorAction SilentlyContinue }
$env:OPENCODE_CONFIG_CONTENT = '{"update":"disable","model":"trial/trial","enabled_providers":["trial"],"disabled_providers":["opencode"],"permissions":[{"action":"shell","resource":"*","effect":"ask"},{"action":"edit","resource":"*","effect":"ask"}],"providers":{"trial":{"package":"@opencode/ai/providers/openai-compatible","settings":{"baseURL":"http://127.0.0.1:' + $modelPort.Trim() + '/v1","apiKey":"none"},"models":{"trial":{}}}}}'
$env:CODENOMAD_REMOTE_CONTROL = 'disabled'
# A debug build of the server runs Missions only when asked; everything it writes for them stays in this profile.
$env:CODENOMAD_MISSIONS_ENGINE = 'server'

$repo = "$Root\trial-repository"
New-Item -ItemType Directory $repo | Out-Null
Set-Content "$repo\README.md" '# Trial repository'
git -C $repo init -q
git -C $repo add README.md
git -C $repo -c user.name=Trial -c user.email=trial@example.invalid commit -q -m 'first commit'

function Start-Daemon($log) { Start-Quiet $OpenCode 'serve', '--service', '--hostname', '127.0.0.1', '--port', '0', '--print-logs' $log }
$daemon = Start-Daemon 'opencode'
$service = Wait-For 'OpenCode' {
    if ($daemon.HasExited) { throw "OpenCode stopped: $(Get-Content "$Root\opencode.err" -Tail 20)" }
    Get-Content "$($env:XDG_STATE_HOME)\opencode\service.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json
}
$auth = @{ Authorization = 'Basic ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("opencode:$($service.password)")) }
foreach ($title in 'First trial session', 'Second trial session') {
    $body = @{ location = @{ directory = $repo }; title = $title } | ConvertTo-Json -Compress
    Invoke-RestMethod "$($service.url.TrimEnd('/'))/api/session" -Method Post -Headers $auth -ContentType 'application/json' -Body $body -TimeoutSec 60 | Out-Null
}

$port = Free-Port
$password = Secret
function Start-Web($log) {
    $env:CODENOMAD_SERVER_PASSWORD = $password
    Start-Quiet $Server 'serve', '--config', "`"$Root\server\config.json`"", '--https=false', '--http=true', '--http-port', "$port", '--workspace-root', "`"$Root`"" $log
    Remove-Item env:CODENOMAD_SERVER_PASSWORD
}
$web = Start-Web 'server'
$url = "http://127.0.0.1:$port"
Wait-For 'the server' {
    if ($web.HasExited) { throw "The server stopped: $(Get-Content "$Root\server.err" -Tail 20)" }
    try { Invoke-WebRequest "$url/api/meta" -SkipHttpErrorCheck -TimeoutSec 2 } catch {}
} | Out-Null

$command = "cmd.exe /s /c `"`"$App`" $url >> `"$Root\app.log`" 2>&1`""
"Server     $url"
"Password   $password"
"Repository $repo"
"Close the application window to stop everything."
# Creating $Root\again before closing the window opens it once more on the same server and profile.
do {
    Remove-Item "$Root\again" -ErrorAction SilentlyContinue
    $appPid = & 'D:\opencode_bundles-work\hidden-desktop\launch-hidden.ps1' -CommandLine $command -WorkingDirectory $Root -Desktop $Desktop -Visible:$Visible
    @{ root = $Root; url = $url; password = $password; repository = $repo; desktop = $(if ($Visible) { '' } else { $Desktop }); pid = $appPid } |
        ConvertTo-Json | Set-Content "$Root\try.json"
    $restarts = 0
    while (Get-Process -Id $appPid -ErrorAction SilentlyContinue) {
        if (Test-Path "$Root\restart") {
            $which = (Get-Content "$Root\restart" -Raw).Trim()
            Remove-Item "$Root\restart"
            $restarts++
            # Each is one process that this script started; neither is ever stopped by its tree.
            if ($which -eq 'opencode') { Stop-Process -Id $daemon.Id -Force; [void]$daemon.WaitForExit(5000); $daemon = Start-Daemon "opencode$restarts" }
            else { Stop-Process -Id $web.Id -Force; [void]$web.WaitForExit(5000); $web = Start-Web "server$restarts" }
            "Restarted $which."
        }
        Start-Sleep -Milliseconds 200
    }
    "The application closed."
} while (Test-Path "$Root\again")
