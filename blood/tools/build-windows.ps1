# Builds out\windows: codenomad.exe (the application, which holds its server), the programs its logon task and dictation start and every library they load
# that Windows does not have, so that the folder runs on another PC. Needs `blood` and `clang` on PATH,
# and Visual Studio's C++ redistributable files when a program loads them.
# CODENOMAD_UPDATER_PUBKEY pins the release key; without it the build never installs an update.
# -Public (or CN_PUBLIC) is the built web interface (scripts/rune/bundle-web.mjs), which goes inside codenomad.exe.
# Publishes nothing: a Blood build is never offered to users of the Rust application.
param([string] $Public = $env:CN_PUBLIC)
$ErrorActionPreference = 'Stop'
if (!$Public) { throw 'Give -Public the built web interface: a phone opens it from a pairing link.' }
$Public = (Resolve-Path $Public).Path
Set-Location (Split-Path $PSScriptRoot)
# Blood targets AVX2 machines by default.
if (!$env:BLOOD_CPU) { $env:BLOOD_CPU = 'x86-64-v2' }
. "$PSScriptRoot\fork-env.ps1"
$version = [regex]::Match((Get-Content updater\version.blood -Raw), 'VERSION: str = "([^"]+)"').Groups[1].Value
if (!$version) { throw 'No version in updater\version.blood' }
$out = 'out\windows'
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory $out -Force | Out-Null

$key = "$(@($env:CODENOMAD_UPDATER_PUBKEY, $env:TAURI_UPDATER_PUBKEY) | Where-Object { $_ } | Select-Object -First 1)".Trim()
if ($key -and $key -notmatch '^[A-Za-z0-9+/=]+$') { throw 'The updater public key is not base64.' }
$pin = 'app\updates\key.blood'
$unpinned = Get-Content $pin -Raw
try {
    if ($key) { Set-Content $pin $unpinned.Replace('PUBLIC_KEY: str = ""', "PUBLIC_KEY: str = `"$key`"") -NoNewline }
    & "$PSScriptRoot\desktop.ps1" build cn.desktop.main -o "$out\codenomad.exe"
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    node "$PSScriptRoot\pack-ui.mjs" "$out\codenomad.exe" $Public
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    blood --no-color build cn.login.main -o "$out\codenomad-login-launcher.exe"
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    # See dictation\package.blood.
    $cpu, $env:BLOOD_CPU = $env:BLOOD_CPU, 'x86-64-v3'
    blood --no-color build cn.dictation.main --release -o "$out\codenomad-dictation.exe"
    $env:BLOOD_CPU = $cpu
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    Copy-Item dictation\NOTICE.txt "$out\codenomad-dictation.txt"
    Copy-Item dictation\silero_vad.onnx.gz "$out\codenomad-dictation.onnx.gz"
} finally {
    Set-Content $pin $unpinned -NoNewline
}

$readobj = Join-Path (Split-Path (Get-Command clang).Source) 'llvm-readobj.exe'
$redist = Get-ChildItem "$env:ProgramFiles*\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory -ErrorAction SilentlyContinue |
    Sort-Object { [version]$_.Parent.Parent.Name } | Select-Object -Last 1
$queue = [Collections.Generic.Queue[string]]::new()
Get-ChildItem $out -Filter *.exe | ForEach-Object { $queue.Enqueue($_.FullName) }
while ($queue.Count) {
    $file = $queue.Dequeue()
    $imports = & $readobj --coff-imports $file | Select-String '^\s*Name: (\S+\.dll)$' | ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -Unique
    if ($LASTEXITCODE -or !$imports) { throw "Cannot list what $file loads" }
    "$(Split-Path $file -Leaf) loads $($imports -join ', ')"
    foreach ($name in $imports) {
        if ($name -match '^(api|ext)-ms-' -or (Test-Path "$out\$name")) { continue }
        # The C++ runtime is often in System32 without being part of Windows.
        if ($name -notmatch '^(vcruntime|msvcp|concrt|vcomp)' -and (Test-Path "$env:SystemRoot\System32\$name")) { continue }
        if (!$redist -or !(Test-Path "$($redist.FullName)\$name")) { throw "$name is neither part of Windows nor a redistributable library" }
        Copy-Item "$($redist.FullName)\$name" $out
        $queue.Enqueue((Resolve-Path "$out\$name").Path)
    }
}
Set-Content "$out\codenomad-blood.version" $version -NoNewline
"Built $((Resolve-Path $out).Path)"
