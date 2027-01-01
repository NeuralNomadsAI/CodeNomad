# Runs the live program against a server started for it: a throwaway profile, a private OpenCode, a test
# repository, free ports, no way out to the network. Nothing of the user's own CodeNomad or OpenCode is
# read or written. All children are in one Job Object, so nothing outlives this script.
# Usage: pwsh -NoProfile -File blood\client\live\run.ps1 [-Build] [-Keep]
param(
    [switch] $Build, [switch] $Keep,
    [string] $Program = 'R:\cn-blood\out\cn-live.exe',
    [string] $Server = 'R:\cn-cargo\rune-bump\debug\codenomad-rs.exe',
    [string] $OpenCode = 'R:\cn-native-cli\opencode-2.6.7\node_modules\@opencode\cli\bin\opencode.exe',
    [string] $Root, [switch] $Inner
)
$ErrorActionPreference = 'Stop'

if (!$Inner) {
    foreach ($file in $Server, $OpenCode) { if (!(Test-Path $file)) { "Missing: $file"; exit 2 } }
    if ($Build -or !(Test-Path $Program)) {
        & (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\..\..\tools\bl.ps1" build cn.live.main -o $Program
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    }
    if (!$Root) { $Root = Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) ('cn-live-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)) }
    New-Item -ItemType Directory $Root -Force | Out-Null
    try {
        & (Get-Process -Id $PID).Path -NoProfile -File $PSCommandPath -Inner -Root $Root -Program $Program -Server $Server -OpenCode $OpenCode
        $code = $LASTEXITCODE
    } finally {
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
public static class LiveJob {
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
[LiveJob]::Enter()

function Free-Port { $l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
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
$pwshHome = Split-Path (Get-Process -Id $PID).Path
foreach ($name in @(Get-ChildItem env: | ForEach-Object Name)) {
    if ($name -match '^(OPENCODE_|CNRS_|CODENOMAD_|CLI_|XDG_|GIT_|AWS_|AZURE_|GOOGLE_|CLOUDSDK_|npm_)|(_API_KEY|_TOKEN|_PASSWORD)$') { Remove-Item "env:$name" }
}
$home_ = "$Root\home"
$dirs = @{
    HOME = $home_; USERPROFILE = $home_; APPDATA = "$home_\AppData\Roaming"; LOCALAPPDATA = "$home_\AppData\Local"
    ProgramData = "$Root\program-data"
    TEMP = "$Root\tmp"; TMP = "$Root\tmp"; XDG_CONFIG_HOME = "$home_\.config"; XDG_DATA_HOME = "$home_\.local\share"
    XDG_STATE_HOME = "$home_\.local\state"; XDG_CACHE_HOME = "$home_\.cache"; OPENCODE_CONFIG_DIR = "$Root\opencode-config"
}
foreach ($d in $dirs.GetEnumerator()) { New-Item -ItemType Directory $d.Value -Force | Out-Null; Set-Item "env:$($d.Key)" $d.Value }
$env:HOMEDRIVE = Split-Path $home_ -Qualifier; $env:HOMEPATH = $home_.Substring($env:HOMEDRIVE.Length)
$env:PATH = @((Split-Path $OpenCode), $git, "$env:SystemRoot\System32", $env:SystemRoot, $pwshHome) -join ';'
$env:OPENCODE_DB = "$Root\opencode.db"
$env:OPENCODE_DISABLE_MODELS_FETCH = '1'; $env:OPENCODE_DISABLE_AUTOUPDATE = '1'
# The only provider answers on a closed port: no model can be called.
$env:OPENCODE_CONFIG_CONTENT = '{"update":"disable","model":"none/none","enabled_providers":["none"],"providers":{"none":{"package":"@opencode/ai/providers/openai-compatible","settings":{"baseURL":"http://127.0.0.1:9/v1","apiKey":"none"},"models":{"none":{}}}}}'
$env:CODENOMAD_REMOTE_CONTROL = 'disabled'; $env:CODENOMAD_MISSIONS_ENGINE = 'server'
foreach ($k in 'HTTP_PROXY', 'HTTPS_PROXY', 'CODENOMAD_UPDATE_FEED') { Set-Item "env:$k" 'http://127.0.0.1:9' }
$env:NO_PROXY = '127.0.0.1,localhost'

$repo = "$Root\trial-repository"
New-Item -ItemType Directory "$repo\src" -Force | Out-Null
Set-Content "$repo\README.md" '# Trial repository'
Set-Content "$repo\src\main.txt" "first line`nsecond line"
[IO.File]::WriteAllBytes("$repo\pixel.png", [Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='))
git -C $repo init -q -b main
git -C $repo config user.name Trial
git -C $repo config user.email trial@example.invalid
git -C $repo add .
git -C $repo commit -q -m 'first commit'

$daemon = Start-Quiet $OpenCode 'serve', '--service', '--hostname', '127.0.0.1', '--port', '0', '--print-logs' 'opencode'
Wait-For 'OpenCode' {
    if ($daemon.HasExited) { throw "OpenCode stopped: $(Get-Content "$Root\opencode.err" -Tail 20)" }
    Test-Path "$($env:XDG_STATE_HOME)\opencode\service.json"
} | Out-Null

$port = Free-Port
$password = [Guid]::NewGuid().ToString('N')
$env:CODENOMAD_SERVER_PASSWORD = $password
$web = Start-Quiet $Server 'serve', '--config', "`"$Root\server\config.json`"", '--https=false', '--http=true', '--http-port', "$port", '--workspace-root', "`"$Root`"", '--username', 'trial' 'server'
Remove-Item env:CODENOMAD_SERVER_PASSWORD
$url = "http://127.0.0.1:$port"
Wait-For 'the server' {
    if ($web.HasExited) { throw "The server stopped: $(Get-Content "$Root\server.err" -Tail 20)" }
    try { Invoke-WebRequest "$url/api/auth/status" -SkipHttpErrorCheck -TimeoutSec 2 } catch {}
} | Out-Null

$env:CN_LIVE_URL = $url; $env:CN_LIVE_PASSWORD = $password; $env:CN_LIVE_REPOSITORY = $repo
& $Program
exit $LASTEXITCODE
