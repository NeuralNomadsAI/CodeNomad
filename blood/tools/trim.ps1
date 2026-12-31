# Gives back the memory of this PowerShell and of those waiting above it: eighty idle ones held 11 GB.
Add-Type -Namespace Cn -Name Ws -MemberDefinition '[DllImport("psapi.dll")] public static extern bool EmptyWorkingSet(System.IntPtr h);'
$p = Get-Process -Id $PID
while ($p -and $p.Name -eq 'pwsh') { try { [void][Cn.Ws]::EmptyWorkingSet($p.Handle) } catch {}; $p = $p.Parent }