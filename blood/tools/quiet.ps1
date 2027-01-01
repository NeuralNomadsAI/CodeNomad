# Dot-sourced by bl.ps1 and heavy.ps1. Whoever measures has the machine alone: while quiet.txt names a live process,
# bl.ps1 starts nothing, landings included.
$quiet = 'R:\cn-blood\quiet.txt'
function Quiet-Owner {
    $file = Get-Item $quiet -ErrorAction SilentlyContinue
    $id = try { [int][IO.File]::ReadAllText($quiet) } catch { 0 }
    $p = if ($id) { Get-Process -Id $id -ErrorAction SilentlyContinue }
    # Windows gives the number of a dead process to one started later.
    if ($p -and $p.StartTime -le $file.LastWriteTime) { $id } else { 0 }
}
