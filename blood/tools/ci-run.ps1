# One macOS run of .github/workflows/blood-macos.yml: waits until no run of the repository is queued for or
# on a macOS machine, pushes HEAD to ci/blood-macos, cancels the run as soon as a pull request needs one,
# then fetches its picture and logs (the run fetches our fork from github.com/NeuralNomadsAI/blood). Usage: pwsh -NoProfile -File blood\tools\ci-run.ps1 [folder for them]
param([string] $Into = "R:\cn-tmp\blood-macos-$(Get-Date -Format yyyyMMdd-HHmmss)")
$repository = 'NeuralNomadsAI/CodeNomad'; $branch = 'ci/blood-macos'
Set-Location (Split-Path (Split-Path $PSScriptRoot))

# The unfinished runs with an unfinished macOS job, by event; $null when GitHub did not answer.
function Mac-Runs {
    $runs = gh run list -R $repository --limit 60 --json databaseId,status,event,headBranch | ConvertFrom-Json
    if ($LASTEXITCODE) { return $null }
    $found = @(foreach ($run in $runs | Where-Object { $_.status -ne 'completed' -and $_.headBranch -ne $branch }) {
        $mac = gh api "repos/$repository/actions/runs/$($run.databaseId)/jobs" --jq '[.jobs[] | select(.status != "completed" and (.labels | any(test("macos|xcode"))))] | length'
        if ($LASTEXITCODE) { return $null }
        if ([int]$mac) { $run }
    })
    , $found
}

$sha = git rev-parse HEAD
# Already pushed: run again, this takes up the watch of its run.
if ("$(git ls-remote origin "refs/heads/$branch")" -notmatch $sha) {
    while ($true) {
        $busy = Mac-Runs
        if ($null -ne $busy -and !$busy.Count) { break }
        Start-Sleep 120
    }
    $env:GIT_TERMINAL_PROMPT = '0'; $env:GCM_INTERACTIVE = 'Never'
    git -c credential.helper= -c 'credential.helper=!gh auth git-credential' push -q -f origin "HEAD:refs/heads/$branch"
    if ($LASTEXITCODE) { 'push failed'; exit 1 }
    "pushed $($sha.Substring(0, 10))"
}
for ($i = 0; !$id -and $i -lt 30; $i++) {
    Start-Sleep 5
    $id = gh run list -R $repository -b $branch -c $sha --json databaseId --jq '.[0].databaseId'
}
if (!$id) { 'no run started'; exit 1 }
"run https://github.com/$repository/actions/runs/$id"
while ((gh run view $id -R $repository --json status --jq .status) -ne 'completed') {
    if ((Mac-Runs) | Where-Object event -like 'pull_request*') {
        gh run cancel $id -R $repository
        'cancelled: a pull request needs the machine'
        exit 2
    }
    Start-Sleep 60
}
gh run view $id -R $repository --log | Select-String -Pattern '\s(ok|FAIL)\s|step\(s\) failed' | ForEach-Object { $_.Line -replace '^.*?Z ', '' }
gh run download $id -R $repository -n blood-macos -D $Into
"results in $Into"
