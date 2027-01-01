# Builds the probe's arm64 library. Needs ANDROID_NDK_HOME and Blood's sources at its tag.
# Usage: pwsh -NoProfile -File blood\android\probe\build.ps1 -Out <libapp.so> [-Blood <blood sources>]
param([Parameter(Mandatory)][string]$Out, [string]$Blood = 'R:\cn-blood\blood-src')
$ui = "$Blood\pkg\ui"
New-Item -ItemType Directory -Force "$PSScriptRoot\gen\host", "$PSScriptRoot\mac" | Out-Null
Copy-Item "$ui\android\AndroidApp.h" "$PSScriptRoot\gen\"
Copy-Item "$ui\android\host\*.h", "$ui\android\host\*.inc" "$PSScriptRoot\gen\host\"
foreach ($f in 'native_activity', 'vulkan_android', 'vulkan_text_android', 'text_android', 'text_atlas_android') { Copy-Item "$ui\android\host\$f.c" "$PSScriptRoot\gen\host\" }
Copy-Item "$ui\ui_host_abi.h", "$ui\ui_host_abi_gen.h", "$ui\ui_clips.h", "$ui\ui_icons.h", "$ui\ui_ime.h" $PSScriptRoot
Copy-Item "$ui\mac\ui_types.h" "$PSScriptRoot\mac\"
Copy-Item "$PSScriptRoot\..\..\host\native\*.c", "$PSScriptRoot\..\..\host\native\*.h", "$PSScriptRoot\..\..\app\platform\desktop\hwnd_posix.c" "$PSScriptRoot\gen\" -ErrorAction SilentlyContinue
while (Test-Path R:\cn-blood\quiet.txt) { Start-Sleep 5 }
$env:PATH = "$env:LOCALAPPDATA\Programs\Blood\bin;$env:PATH"
Remove-Item Env:BLOOD_CC, Env:BLOOD_CPU -ErrorAction SilentlyContinue
if (!$env:BLOOD_CACHE_DIR) { $env:BLOOD_CACHE_DIR = 'R:\cn-blood\cache\android' }
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
# The probe depends on `cn.app`, so it must be a member; only for the time of the build, which leaves
# the checks of every other task alone.
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$was = @{}; foreach ($f in 'workspace.blood', 'package.lock') { $was[$f] = [IO.File]::ReadAllBytes("$root\$f") }
try {
    [IO.File]::WriteAllText("$root\workspace.blood", [IO.File]::ReadAllText("$root\workspace.blood").Replace('members: ["*", ', 'members: ["*", "android/probe", '))
    Set-Location $PSScriptRoot
    blood pkg lock
    if (!$LASTEXITCODE) { blood build cn.android --emit cdylib --target android-arm64 -o $Out }
    $code = $LASTEXITCODE
} finally {
    foreach ($f in $was.Keys) { [IO.File]::WriteAllBytes("$root\$f", $was[$f]) }
}
exit $code
