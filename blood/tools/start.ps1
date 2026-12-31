# Creates a worktree on the tip of feat/blood for one porting task and prints its path.
# Usage: pwsh -NoProfile -File blood\tools\start.ps1 <task name>
param([Parameter(Mandatory)][string]$Name)
$dir = "D:\CodeNomad\.codenomad\worktrees\blood-$Name"
if (!(Test-Path $dir)) { git -C D:\CodeNomad worktree add -q --detach $dir feat/blood; if ($LASTEXITCODE) { exit 1 } }
$dir