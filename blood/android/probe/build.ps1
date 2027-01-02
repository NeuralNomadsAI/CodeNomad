# Builds the probe's arm64 library with the Blood fork's Android host. Needs ANDROID_NDK_HOME.
# Usage: pwsh -NoProfile -File blood\android\probe\build.ps1 -Out <libapp.so> [-Blood <fork worktree>]
# The host C comes from the worktree as it stands, the Blood code from its HEAD commit (blood/FORK.md).
param([Parameter(Mandatory)][string]$Out, [string]$Blood = 'R:\cn-blood\blood-fork\carry-030')
$ui = "$Blood\pkg\ui"
New-Item -ItemType Directory -Force "$PSScriptRoot\gen\host", "$PSScriptRoot\mac" | Out-Null
Copy-Item "$ui\android\AndroidApp.h" "$PSScriptRoot\gen\"
Copy-Item "$ui\android\host\*.h", "$ui\android\host\*.inc" "$PSScriptRoot\gen\host\"
foreach ($f in 'native_activity', 'vulkan_android', 'vulkan_text_android', 'text_android', 'text_atlas_android') { Copy-Item "$ui\android\host\$f.c" "$PSScriptRoot\gen\host\" }
Copy-Item "$ui\ui_host_abi.h", "$ui\ui_host_abi_gen.h", "$ui\ui_clips.h", "$ui\ui_icons.h", "$ui\ui_ime.h" $PSScriptRoot
Copy-Item "$ui\mac\ui_types.h" "$PSScriptRoot\mac\"
while (Test-Path R:\cn-blood\quiet.txt) { Start-Sleep 5 }
Remove-Item Env:BLOOD_CC, Env:BLOOD_CPU -ErrorAction SilentlyContinue
if (!$env:BLOOD_CACHE_DIR) { $env:BLOOD_CACHE_DIR = 'R:\cn-blood\cache\android' }
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
$env:BLOOD_PKG_OFFICIAL_REPO = $null
. "$PSScriptRoot\..\..\tools\fork-env.ps1"
$env:BLOOD_PKG_OFFICIAL_REPO = $null
Use-Fork (git -C $Blood rev-parse HEAD)
# The probe depends on `cn.app`, so it must be a member; only for the time of the build, which leaves
# the checks of every other task alone.
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$was = @{}; foreach ($f in 'workspace.blood', 'package.lock') { $was[$f] = [IO.File]::ReadAllBytes("$root\$f") }
try {
    [IO.File]::WriteAllText("$root\workspace.blood", [IO.File]::ReadAllText("$root\workspace.blood").Replace('members: ["*", ', 'members: ["*", "android/probe", '))
    # Resolved again, from the fork.
    Remove-Item "$root\package.lock"
    Set-Location $PSScriptRoot
    blood pkg lock
    if (!$LASTEXITCODE) { blood build cn.android --emit cdylib --target android-arm64 -o $Out }
    $code = $LASTEXITCODE
} finally {
    foreach ($f in $was.Keys) { [IO.File]::WriteAllBytes("$root\$f", $was[$f]) }
}
exit $code
