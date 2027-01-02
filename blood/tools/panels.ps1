# Uses the panel extensions as a person does, in the real window on a hidden desktop: Notes and Design from the
# catalogue, and the panel of panels\ from a ZIP. Then asks the server every panel call and says which ones it answers.
# One line a step and a picture each; exit code 1 when a step failed.
# Usage: pwsh -NoProfile -File blood\tools\panels.ps1 [-NoBuild] [-Server <codenomad server .exe>] [-CallsOnly] [-Clipboard]
#   -Server     the server to try instead of the Rust one
#   -CallsOnly  only the calls, without the window's steps
#   -Clipboard  also lets a panel copy: that replaces what the user's own clipboard holds
param(
    [switch] $NoBuild, [switch] $CallsOnly, [switch] $Clipboard, [string] $Server,
    [string] $Pictures = (Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) "panels-$(Get-Date -Format yyyyMMdd-HHmmss)"),
    [string] $App = 'R:\cn-blood\out\panels-app.exe'
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Pictures -Force | Out-Null
if (!$NoBuild) {
    & (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.main.main --dev -o $App *> "$Pictures\build.log"
    if ($LASTEXITCODE) { "FAIL  build (see $Pictures\build.log)"; exit 1 }
}
$root = "$Pictures\profile"
$desktop = "cn-panels-$PID"
. "$PSScriptRoot\steps.ps1"

$first = 'First trial session'
$second = 'Second trial session'
$more = [char]0x2026
$zip = "$Pictures\trial.zip"
Compress-Archive "$PSScriptRoot\panels\manifest.json", "$PSScriptRoot\panels\init.js" $zip -Force

# The server's own answers.
function Ask([string] $method, [string] $path, $body) {
    $ask = @{ Method = $method; Uri = "$($trial.url)$path"; SkipHttpErrorCheck = $true; TimeoutSec = 60; WebSession = $login }
    if ($null -ne $body) { $ask.Body = ConvertTo-Json $body -Depth 20 -Compress; $ask.ContentType = 'application/json' }
    $reply = Invoke-WebRequest @ask
    $text = if ($reply.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($reply.Content) } else { $reply.Content }
    [pscustomobject]@{ code = [int]$reply.StatusCode; text = $text; json = $(try { $text | ConvertFrom-Json } catch {}) }
}
function Package([string] $id) { (Ask GET '/api/panel-scripts').json | Where-Object { $_.manifest.id -eq $id } }
function Call([string] $id, [string] $method, $in = @{}, [string] $title = $first) {
    Ask POST "/api/panel-scripts/$id/call" @{ instanceId = $workspace; digest = (Package $id).digest; method = $method; sessionID = (Session $title).id; input = $in }
}
function Note([string] $title = $first) { (Call 'neuralnomads.notes' 'notes.get' @{} $title).json.note.text }
function Colour([string] $name, [string] $window = 'CodeNomad') { if ((Drive "window:$window", "colour:$name") -match 'colour (\d+,\d+,\d+)') { $Matches[1] } }
function Keys([string[]] $keys) { Drive (@('window:CodeNomad') + $keys) | Out-Null }
function Accept([string] $name) {
    Press 'I trust this package and its author'
    # A long review scrolls.
    Keys 'wheel:1040,400,-20'
    Press 'Install'
    Wait-Until "'$name' installed" { Has 'Install from ZIP' } | Out-Null
    Keys 'key:27'
    Press $name
}
function From-Catalogue([string] $name, [int] $nth) {
    Press 'Panel extensions'
    Wait-Until 'the catalogue' { Has $name } | Out-Null
    Press "Install$more" $nth
    Accept $name
}

try {
    New-Item -ItemType Directory "$root\opencode-config\plugins\viewport" -Force | Out-Null
    Copy-Item "$PSScriptRoot\panels\viewport-plugin.js" "$root\opencode-config\plugins\viewport\index.js"
    Set-Content "$root\opencode-config\plugins\viewport\package.json" '{"name":"trial-viewport","type":"module","exports":{".":"./index.js"},"opencode":{"server":"./index.js"}}'
    Start-Trial '-Remote', 'https://github.com/example/trial.git'

    Step 'start, sign in and open the repository' -Needed {
        $script:trial = Wait-Until 'trial' { Read-Trial } 180
        node --no-warnings --input-type=module -e "import { png } from '$(([Uri]"$PSScriptRoot\panels\viewport-plugin.js").AbsoluteUri)'; import fs from 'node:fs'; fs.writeFileSync(process.argv[1], png(64, 64, [200, 40, 160]))" "$($trial.repository)\picture.png"
        Set-Content "$($trial.repository)\README.md" "# Trial repository`nsecond line"
        Invoke-WebRequest "$($trial.url)/api/auth/login" -Method Post -ContentType 'application/json' -SessionVariable jar `
            -Body (@{ username = 'codenomad'; password = $trial.password } | ConvertTo-Json) | Out-Null
        $script:login = $jar
        if ($CallsOnly) {
            # Over HTTP: a server need not list folders nor sign a window in to answer a panel.
            $made = Ask POST '/api/workspaces' @{ path = $trial.repository }
            if ($made.code -ge 300) { throw "the server refused the repository: $($made.code) $($made.text)" }
            Api "/api/session/$((Session $first).id)/prompt" -body @{ text = 'show me the picture' } | Out-Null
            Wait-Until 'the answer' { Messages $first | Where-Object { $_.type -eq 'idle' } } | Out-Null
        } else {
            Sign-In
            Press 'Browse for a folder'
            Press 'trial-repository'
            Press 'Open'
            Press $first
        }
        $script:workspace = Wait-Until 'the workspace' { @((Ask GET '/api/workspaces').json | Where-Object { $_.location.directory -eq $trial.repository })[0].id }
    }
    if (!$CallsOnly) {
        Step 'Notes: install from the catalogue after a review' {
            From-Catalogue 'Notes' 1
            Wait-Until 'the panel' { Has 'Project (0)' } | Out-Null
            Shot 'notes'
        }
        Step 'Notes: write a note' {
            Press 'Notes' 3
            Keys 'type:Remember the blue door', 'key:13', 'type:at noon'
            Wait-Until 'the note on the server' { (Note) -eq "Remember the blue door`nat noon" } | Out-Null
            Wait-Until "'Saved'" { Has 'Saved' } | Out-Null
            Shot 'note'
        }
        Step 'Notes: a note belongs to its conversation' {
            Press $second
            Wait-Until 'an empty note' { Has 'Insert into message' } | Out-Null
            if (Note $second) { throw 'the other conversation has a note' }
            Press $first
            Wait-Until 'the count' { Has 'Project (1)' } | Out-Null
        }
        Step 'Notes: change it' {
            Press 'Notes' 3
            Keys 'key:35', 'type:, twice'
            Wait-Until 'the change on the server' { (Note) -match 'twice' -and (Note) -match 'blue door' } | Out-Null
        }
        Step 'Notes: insert it into the prompt, then send' {
            $note = Note
            Press 'Insert into message'
            Start-Sleep 1
            Shot 'inserted'
            Press 'Send message'
            Wait-Until 'the prompt in OpenCode' { Messages $first | Where-Object { $_.type -eq 'user' -and $_.text.Trim() -eq $note.Trim() } } | Out-Null
            Wait-Until 'window at rest' { !(Has 'Working') } | Out-Null
        }
        Step 'Trial panel: pick a ZIP in the system dialog, and install it' {
            Press 'Panel extensions'
            Press "Install from ZIP$more"
            Wait-Until 'the dialog' { (Drive 'list') -match "Install from ZIP" } | Out-Null
            Drive "window:Install from ZIP$more", "file:$zip" | Out-Null
            Wait-Until 'the review' { Has 'Trial 1.0.0' } | Out-Null
            Shot 'review'
            Accept 'Trial'
            Wait-Until 'the panel' { Has 'Worktree: -' } | Out-Null
        }
        Step 'Viewport: each frame is drawn' {
            Wait-Until 'the first frame' { (Has 'frames: 1') -and (Colour 'Trial viewport') -eq '60,180,90' } | Out-Null
            Press 'Next frame'
            Wait-Until 'the next frame' { (Has 'frames: 2') -and (Colour 'Trial viewport') -eq '70,110,230' } | Out-Null
            Shot 'viewport'
        }
        Step 'Links: a file, a SideCar and a preview' {
            Press 'Refused link'; Wait-Until 'a refusal' { Has 'Refused link: invalid' } | Out-Null
            Press 'Open missing SideCar'; Wait-Until 'no such SideCar' { Has 'Open missing SideCar: not-found' } | Out-Null
            Press 'Open file'
            Wait-Until 'the file' { (Has 'Open file: opened') -and (Has 'README.md') } | Out-Null
            Shot 'file'
            Press 'Back to conversation'
            $made = Ask POST '/api/sidecars' @{ kind = 'port'; name = 'trial'; port = ([Uri]$trial.url).Port; insecure = $true; prefixMode = 'strip' }
            if ($made.code -ge 300) { throw "the server refused a SideCar: $($made.code) $($made.text)" }
            Press 'Open SideCar'; Wait-Until 'the SideCar' { Has 'Open SideCar: opened' } | Out-Null
            Start-Sleep 2
            Shot 'sidecar'
        }
        if ($Clipboard) {
            Step 'Clipboard' {
                Press 'Copy'; Wait-Until 'the copy' { Has 'Copy: copied' } | Out-Null
                if ((Get-Clipboard -Raw) -ne 'copied by a panel') { throw 'the clipboard holds something else' }
            }
        }
        Step 'Detach, draw in its own window, and dock' {
            # The window moved to asks for a frame of its own: any of the three colours.
            $frame_ = '^(220,60,60|60,180,90|70,110,230)$'
            Press 'Detach to floating window'
            Wait-Until 'the window' { (Drive 'list') -match ' Trial \d' } | Out-Null
            Press 'Next frame' 0 'Trial'
            Wait-Until 'a frame there' { (Has 'frames: 3' (Tree 'Trial')) -and (Colour 'Trial viewport' 'Trial') -match $frame_ } | Out-Null
            Shot 'detached' 'Trial'
            Press 'Reattach to panel' 0 'Trial'
            Wait-Until 'the panel docked again, with a frame' { (Drive 'list') -notmatch ' Trial \d' -and (Has 'frames: 3') -and (Colour 'Trial viewport') -match $frame_ } | Out-Null
        }
        Step 'Design: install, and see the picture of the conversation' {
            Send $first 'show me the picture'
            Wait-Until 'a completed read' { Messages $first | ForEach-Object content | Where-Object { $_.type -eq 'tool' -and $_.name -eq 'read' -and $_.state.status -eq 'completed' } } | Out-Null
            From-Catalogue 'Design' 0
            Wait-Until 'the picture' { (Has 'picture') -and (Colour 'picture') -eq '200,40,160' } | Out-Null
            Shot 'design'
        }
        Step 'Worktree: refused, then made after the question' {
            Press 'Trial'
            Press 'Worktree'
            Press 'Cancel'
            Wait-Until 'the refusal' { Has 'Worktree: cancelled' } | Out-Null
            if (git -C $trial.repository branch --list issue-7) { throw 'a branch was made without consent' }
            Press 'Worktree'
            Wait-Until 'the question' { Has 'Create and move' } | Out-Null
            Shot 'worktree'
            Press 'Create and move' 1
            Wait-Until 'the answer' { Has 'Worktree: opened' } | Out-Null
            if (!(git -C $trial.repository worktree list | Select-String 'issue-7')) { throw 'git has no such worktree' }
            if ((Session $first).location.directory -eq $trial.repository) { throw 'the conversation did not move' }
        }
        Step 'Restart: the panels and the note are still there' {
            $note = Note
            Restart-App
            Press $first
            Press 'Notes'
            Press 'Project (1)'
            Wait-Until 'the note' { Has 'Remember the blue door' } | Out-Null
            if ((Note) -ne $note) { throw 'the note changed' }
            Shot 'again'
        }
        Step 'Idle: no panel shown' { Press 'Status'; Measure-Idle }
        Step 'Idle: Notes docked' { Press 'Notes'; Measure-Idle }
        Step 'Idle: Notes in its own window' { Press 'Detach to floating window'; Measure-Idle }
        Step 'application log' {
            $bad = Get-Content "$root\app.log" | Where-Object { $_ -match 'panic|^\[fatal' } | Select-Object -First 1
            if ($bad) { throw $bad }
        }
    }

    # Every call a panel can make. "answers" is a 200; what it says is checked for the ones with a known answer.
    Step 'the trial panel is on the server' -Needed {
        if (!(Package 'trial.panel')) {
            $archive = [Convert]::ToBase64String([IO.File]::ReadAllBytes($zip))
            $seen = Ask POST '/api/panel-scripts/inspect' @{ archiveBase64 = $archive }
            $made = Ask POST '/api/panel-scripts?enableByDefault=true' @{ archiveBase64 = $archive; digest = $seen.json.digest; installed = $null; acknowledged = $true }
            if ($made.code -ne 200) { throw "inspect $($seen.code), install $($made.code) $($made.text)" }
        }
    }
    $script:refused = 0
    function Try-Call([string] $name, $reply, [scriptblock] $right = { $true }) {
        $ok = $reply.code -eq 200 -and ($reply.json | ForEach-Object $right)
        if (!$ok) { $script:refused++ }
        "$($ok ? 'answers' : 'REFUSES')  $($name.PadRight(24)) $($reply.code) $(($reply.text ?? '') -replace '\s+', ' ' | ForEach-Object { $_.Substring(0, [Math]::Min(110, $_.Length)) })"
    }
    $p = 'trial.panel'
    $digest = (Package $p).digest
    $item = @{ kind = 'issue'; number = 9; repository = 'github.com/example/trial' }
    Try-Call 'catalog' (Ask GET '/api/panel-scripts/catalog') { @($_.manifest.id) -match 'notes|design' }
    Try-Call 'sources' (Ask GET "/api/panel-scripts/$p/sources?digest=$digest")
    Try-Call 'notes.set' (Call $p 'notes.set' @{ text = 'by the run'; revision = 0 })
    $note = Call $p 'notes.get'
    Try-Call 'notes.get' $note { $_.note.text -eq 'by the run' }
    Try-Call 'notes.list' (Call $p 'notes.list')
    Try-Call 'notes.open' (Call $p 'notes.open' (Session $first).id)
    Try-Call 'notes.delete' (Call $p 'notes.delete' @{ sessionID = (Session $first).id; revision = $note.json.note.revision })
    Try-Call 'preferences.set' (Call $p 'preferences.set' @{ shown = 1 })
    Try-Call 'preferences.get' (Call $p 'preferences.get') { $_.shown -eq 1 }
    Try-Call 'images.status' (Call $p 'images.status')
    $images = Call $p 'images.list'
    Try-Call 'images.list' $images { $_.status -eq 'page' }
    $target = @($images.json.entries | Where-Object kind -eq 'image')[0].target
    if ($target) {
        Try-Call 'images.read' (Call $p 'images.read' @{ target = $target }) { $_.uri -like 'data:image/*' }
        Try-Call 'composer.references' (Call $p 'composer.references' @(, $target)) { $null -ne $_.paths }
    } else { 'NOT TRIED images.read, composer.references: no picture was listed' }
    Try-Call 'conversation.status' (Call $p 'conversation.status') { $_.lookup }
    Try-Call 'conversation.open' (Call $p 'conversation.open') { $_.opened }
    Try-Call 'conversation.startNew' (Call $p 'conversation.startNew') { $_.opened }
    Try-Call 'workItems.list' (Call $p 'workItems.list' @{ kind = 'issue'; query = ''; page = 1 }) { $_.status }
    Try-Call 'workItems.open' (Call $p 'workItems.open' $item) { $_.status }
    Try-Call 'worktrees.list' (Call $p 'worktrees.list') { $_.repository }
    $plan = Call $p 'worktrees.prepare' $item $second
    Try-Call 'worktrees.prepare' $plan { $_.status -eq 'confirm' }
    Try-Call 'worktree (confirmed)' (Ask POST "/api/panel-scripts/$p/worktree" @{ instanceId = $workspace; digest = $digest; sessionId = (Session $second).id; target = $plan.json.target; plan = $plan.json.plan }) { $_.status -eq 'opened' }
    $port = @{ integration = 'trial' }
    Try-Call 'viewport.state' (Call $p 'viewport.state' $port) { $_.status -eq 'ok' }
    Try-Call 'viewport.input' (Call $p 'viewport.input' $port) { $_.status -eq 'ok' }
    Try-Call 'viewport.frame' (Call $p 'viewport.frame' $port) { $_.status -eq 'ok' }
    $frame = Ask POST "/api/panel-scripts/$p/viewport-frame" @{ instanceId = $workspace; digest = $digest; sessionID = (Session $first).id; input = $port }
    $frame.text = "$($frame.text.Length) characters"; $frame.json = 1
    Try-Call 'viewport-frame (binary)' $frame
    Try-Call 'plugin.getData (global)' (Call $p 'plugin.getData' @{ scope = 'global' })
    Try-Call 'plugin.getData (session)' (Call $p 'plugin.getData' @{ scope = 'session' })
    Try-Call 'plugin.action' (Call $p 'plugin.action' @{ action = 'echo'; payload = 1 }) { $_.status }
    "$script:refused calls refused"
} catch {
    if ($_.Exception.Message -ne 'stop') { $script:failed++; "FAIL  panels: $($_.Exception.Message) $($_.InvocationInfo.PositionMessage)" }
} finally {
    Stop-Trial
}
"$(if ($script:failed) { "$script:failed failed" } else { 'all passed' }); pictures in $Pictures"
exit [int](($script:failed + $script:refused) -gt 0)
