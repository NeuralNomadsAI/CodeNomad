# Draws one gallery page to a PNG: gallery.ps1 PALETTE dark|light PAGE OUT.png [-Steps 'l_30_30,w_10'] [-Build]
# The gallery is not a member of the application's workspace: it builds from a copy, in a workspace of its own.
param([string]$Palette, [string]$Mode, [string]$Page, [string]$Out, [string]$Steps = "w_1", [switch]$Build)
$root = 'R:\cn-blood\gallery'
$exe = "$root\gallery.exe"
if ($Build -or -not (Test-Path $exe)) {
    $env:PATH = "$env:LOCALAPPDATA\Programs\Blood\bin;$env:LOCALAPPDATA\Programs\LLVM\bin;$env:PATH"
    $env:BLOOD_CC = "$env:LOCALAPPDATA\Programs\LLVM\bin\clang.exe"
    $env:BLOOD_CPU = 'x86-64-v2'
    $env:BLOOD_CACHE_DIR = 'R:\cn-blood\cache\theme-gallery'
    . "$PSScriptRoot\..\..\tools\fork-env.ps1"
    robocopy "$PSScriptRoot\.." "$root\src\theme" *.blood /S /PURGE /XD gallery /XF *_tests.blood | Out-Null
    robocopy $PSScriptRoot "$root\src\gallery" *.blood | Out-Null
    "Workspace {`n    toolchain: `"0.0.28`"`n    members: [`"*`"]`n}`n" | Set-Content "$root\src\workspace.blood"
    Push-Location "$root\src"
    & blood pkg lock | Out-Null
    & blood build --dev cn.theme.gallery.main -o $exe
    $code = $LASTEXITCODE
    Pop-Location
    if ($code) { exit $code }
}
if ($Out) { Start-Process $exe -ArgumentList $Palette, $Mode, $Page, $Steps, '--headless-render', $Out, '--frames', 9999 -WindowStyle Hidden -Wait }
