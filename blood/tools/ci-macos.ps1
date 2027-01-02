# The run of .github/workflows/blood-macos.yml: the application built, opened and pictured, then the tests of
# each package. Each step prints one line; its output goes to ci-out, which the workflow uploads.
$blood = Split-Path $PSScriptRoot
$out = "$env:GITHUB_WORKSPACE/ci-out"; $logs = "$out/logs"
New-Item -ItemType Directory $logs -Force | Out-Null
$script:failed = 0

function Step([string] $name, [scriptblock] $run) {
    $time = [Diagnostics.Stopwatch]::StartNew()
    $log = "$logs/$($name -replace '[^\w.]+', '-').log"
    $global:LASTEXITCODE = 0
    try { & $run *> $log; $ok = !$LASTEXITCODE } catch { $_ | Out-File $log -Append; $ok = $false }
    if (!$ok) { $script:failed++ }
    "$($ok ? 'ok  ' : 'FAIL') $name ($([int]$time.Elapsed.TotalSeconds) s)"
}

$version = [regex]::Match((Get-Content "$blood/workspace.blood" -Raw), 'toolchain: "([^"]+)"').Groups[1].Value
Step 'install Blood' {
    $file = "blood-$version-macos-arm64.tar.gz"
    $base = "https://github.com/anomalyco/blood/releases/download/v$version"
    New-Item -ItemType Directory "$env:RUNNER_TEMP/toolchain" -Force | Out-Null
    Set-Location "$env:RUNNER_TEMP/toolchain"
    curl -fsSLO --retry 3 "$base/$file"
    curl -fsSL --retry 3 "$base/SHA256SUMS.txt" | grep " .*$file" | shasum -a 256 -c -
    if ($LASTEXITCODE) { throw 'checksum' }
    tar -xzf $file
}
$binary = Get-ChildItem "$env:RUNNER_TEMP/toolchain" -Recurse -Depth 3 -File -Filter blood | Select-Object -First 1
if (!$binary) { 'FAIL no blood executable'; exit 1 }
$env:PATH = "$($binary.DirectoryName):$env:PATH"

# The commit of our fork that package.lock pins.
$env:CN_FORK_REPO = "$env:RUNNER_TEMP/blood-fork/repo"
Step 'fetch the fork' {
    $sha = [regex]::Match((Get-Content "$blood/package.lock" -Raw), 'commit: "([0-9a-f]{40})"').Groups[1].Value
    git init -q $env:CN_FORK_REPO
    git -C $env:CN_FORK_REPO fetch -q --depth 1 https://github.com/NeuralNomadsAI/blood.git $sha
}
. "$PSScriptRoot/fork-env.ps1"
if (!$env:BLOOD_PKG_OFFICIAL_REPO) { 'FAIL the locked commit is not in github.com/NeuralNomadsAI/blood'; exit 1 }

$env:BLOOD_CACHE_DIR = "$env:RUNNER_TEMP/blood-cache"
$env:SOURCE_DATE_EPOCH = '1767225600'
Set-Location $blood
$packages = @(Get-ChildItem -Directory | Where-Object { Test-Path "$($_.Name)/package.blood" } | ForEach-Object Name) + 'panels/preview', 'client/live'
Step 'build' { bash tools/build-macos.sh }
# The build stops at its first refusal: every package's own, for one run to fix them all.
if ($script:failed) { foreach ($package in $packages) { Step "check $package" { blood --no-color --all-errors check $package } } }

$app = "$blood/out/CodeNomad Blood.app"
if (Test-Path $app) {
    Step 'open the application' {
        open -n $app --stdout "$logs/app.out" --stderr "$logs/app.err"
        Start-Sleep 30
        screencapture -x "$out/window.png"
        if (!(pgrep -f 'CodeNomad Blood.app/Contents/MacOS/codenomad$')) { throw 'the application is no longer running' }
    }
    pkill -f 'CodeNomad Blood.app'
    Copy-Item "$HOME/Library/Logs/DiagnosticReports/*" $logs -ErrorAction SilentlyContinue
}

foreach ($package in $packages) { Step "test $package" { blood --no-color test $package } }

"$script:failed step(s) failed"
exit [int]($script:failed -gt 0)
