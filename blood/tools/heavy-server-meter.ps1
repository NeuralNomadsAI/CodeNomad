# Answers heavy-server.mjs, one line for each order: `read <pid>`, `threads <pid>`, `load` (of the whole machine), `stop <port>`, and `quiet` and `release`, which take the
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
            'threads' { $o = @{}; foreach ($x in (Get-Process -Id $value).Threads) { $o["$($x.Id)"] = $x.TotalProcessorTime.TotalMilliseconds }; $o | ConvertTo-Json -Compress }
            'load' { "processor $((Get-CimInstance Win32_Processor | Measure-Object LoadPercentage -Average).Average) %, $([int]((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB)) GB free, $(@(Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue).Count) compilers" }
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
                # What had started has a minute to end: the others wait meanwhile.
                for ($i = 0; $i -lt 60 -and (Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
                "$(@(Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue).Count)"
            }
            'release' { if ((Quiet-Owner) -eq $PID) { Remove-Item $quiet }; 'ok' }
        }
    }
} finally { if ((Quiet-Owner) -eq $PID) { Remove-Item $quiet } }
