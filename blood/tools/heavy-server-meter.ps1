# Answers heavy-server.mjs, one line for each order: `read <pid>`, `stop <port>`, and `quiet` and `release`, which take the
# machine for a measure and give it back (quiet.ps1).
. "$PSScriptRoot\quiet.ps1"
try {
    while ($null -ne ($line = [Console]::In.ReadLine())) {
        $order, $value = $line.Split(' ')
        switch ($order) {
            'read' {
                $p = Get-Process -Id $value -ErrorAction SilentlyContinue
                '{{"cpu":{0},"private":{1},"ram":{2},"handles":{3},"threads":{4}}}' -f [int64]$p.TotalProcessorTime.TotalMilliseconds, [int]($p.PrivateMemorySize64 / 1MB), [int]($p.WorkingSet64 / 1MB), [int]$p.HandleCount, [int]$p.Threads.Count
            }
            'stop' {
                # Only a server of this trial: its port was given by try.ps1.
                Get-NetTCPConnection -LocalPort $value -State Listen -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process -Id $_.OwningProcess -Force }
                'ok'
            }
            'quiet' {
                do {
                    while (Quiet-Owner) { Start-Sleep -Milliseconds 100 }
                    [IO.File]::WriteAllText($quiet, "$PID"); Start-Sleep -Milliseconds 300
                } until ((Quiet-Owner) -eq $PID)
                # What had started ends first.
                for ($i = 0; $i -lt 900 -and (Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
                "$(@(Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue).Count)"
            }
            'release' { if ((Quiet-Owner) -eq $PID) { Remove-Item $quiet }; 'ok' }
        }
    }
} finally { if ((Quiet-Owner) -eq $PID) { Remove-Item $quiet } }
