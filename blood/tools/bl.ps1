# Runs the blood that workspace.blood names with this machine's toolchain, leaving 16 GB of RAM to the user.
# Usage: pwsh -NoProfile -File blood\tools\bl.ps1 check .   (from any folder of the worktree)
$env:PATH = "$env:LOCALAPPDATA\Programs\LLVM\bin;$env:PATH"
$env:BLOOD_CC = "$env:LOCALAPPDATA\Programs\LLVM\bin\clang.exe"
# CN_CPU=x86-64-v3 for cn.dictation.main, which needs AVX2.
$env:BLOOD_CPU = $env:CN_CPU ?? 'x86-64-v2'
# Without a fixed date, Blood runs every test again above a C file that silences warnings, as QuickJS does.
$env:SOURCE_DATE_EPOCH = '1767225600'
. "$PSScriptRoot\fork-env.ps1"
$root = Split-Path $PSScriptRoot
# One cache for every worktree: a new one starts with what the others compiled, and Blood keeps each one's results apart.
$env:BLOOD_CACHE_DIR = 'R:\cn-blood\cache\shared'; $env:BLOOD_CACHE_MAX_GB = '150'
Set-Location $root
# Children inherit it: the user's own programs come first.
if (!$env:CN_LANDING) { (Get-Process -Id $PID).PriorityClass = 'BelowNormal' }

# What stays free for the user, in GB. R:\cn-blood\keep-free.txt changes it for every task at once, those that wait included.
function Keep { try { [int][IO.File]::ReadAllText('R:\cn-blood\keep-free.txt') } catch { 16 } }

. "$PSScriptRoot\quiet.ps1"
. "$PSScriptRoot\unseen.ps1"

# One start at a time, so that each sees the memory the previous one took. A landing does not queue.
$admit = [Threading.Mutex]::new($false, 'Local\cn-blood-admit')
if (!$env:CN_LANDING) {
    & "$PSScriptRoot\trim.ps1"
    try { [void]$admit.WaitOne() } catch [Threading.AbandonedMutexException] {}
    # Below 8 GB of commit left, Windows starts refusing memory to the user's own programs.
    # A run started less than three minutes ago is still growing: 2 GB are set aside for it.
    while ($(
        $young = @(Get-Process blood -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt (Get-Date).AddMinutes(-3) }).Count
        $os = Get-CimInstance Win32_OperatingSystem
        (Quiet-Owner) -or $os.FreePhysicalMemory / 1MB - 2 * $young -lt (Keep) -or $os.FreeVirtualMemory / 1MB -lt 8
    )) { Start-Sleep 2 }
}
while (Quiet-Owner) { Start-Sleep 1 }
$run = Start-Unseen (Get-Command blood -CommandType Application | Select-Object -First 1).Source $args $root
if (!$env:CN_LANDING) { [void]$run.WaitForExit(700); $admit.ReleaseMutex() }

# What it is asked to do, after options such as --no-color.
$verb = @($args) -notlike '-*' | Select-Object -First 1
# A normal check stays under 3 GB. A runaway one starves every other task.
$cap = $(if ($verb -in 'build', 'run', 'profile', 'bench') { 14GB } else { 8GB })
while (!$run.WaitForExit(500)) {
    $run.Refresh()
    if ($verb -eq 'test' -and $run.TotalProcessorTime.TotalMinutes -gt 30) {
        $run.Kill($true)
        "bl.ps1 stopped tests after 30 minutes of processor time: one of them never ends. Find it by running your folders one at a time, and fix the loop, which may be in the application itself."
        exit 98
    }
    if ($run.PrivateMemorySize64 -gt $cap) {
        $run.Kill($true)
        "bl.ps1 stopped blood above $($cap / 1GB) GB. A definition of yours makes the compiler blow up: find it with 'check <file>' on your last changes, write it differently, and note it in gaps/."
        exit 97
    }
}
exit $run.ExitCode