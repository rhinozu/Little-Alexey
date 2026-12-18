# Little Alexey: measures CPU and memory of the running app and its WebView2 processes.
# Run in PowerShell while the app is open:  .\scripts\measure-load.ps1 -Seconds 20
# Run once with the window open, once minimised, once with "Музыка" unchecked, and compare.
param([int]$Seconds = 20)

function Get-AppProcesses {
    $app = Get-Process -Name "little-alexey" -ErrorAction SilentlyContinue
    if (-not $app) { throw "Little Alexey is not running." }
    $ids = @($app.Id)
    # WebView2 processes of this app carry its data folder in the command line.
    $web = Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'" |
        Where-Object { $_.CommandLine -match "com\.rhinozu\.littlealexey" }
    $ids += $web.ProcessId
    Get-Process -Id $ids -ErrorAction SilentlyContinue
}

$cores = [Environment]::ProcessorCount
$before = Get-AppProcesses
$cpu0 = @{}; foreach ($p in $before) { $cpu0[$p.Id] = $p.TotalProcessorTime.TotalSeconds }
Start-Sleep -Seconds $Seconds
$after = Get-AppProcesses
$used = 0.0
foreach ($p in $after) { if ($cpu0.ContainsKey($p.Id)) { $used += $p.TotalProcessorTime.TotalSeconds - $cpu0[$p.Id] } }
$memory = ($after | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB
$private = ($after | Measure-Object -Property PrivateMemorySize64 -Sum).Sum / 1MB
"Processes:        {0}" -f $after.Count
"CPU, one core:    {0:N1} %" -f ($used / $Seconds * 100)
"CPU, all {0} cores: {1:N2} %" -f $cores, ($used / $Seconds * 100 / $cores)
"Working set:      {0:N0} MB" -f $memory
"Private memory:   {0:N0} MB" -f $private
"GPU: Task Manager > Details > add the 'GPU' column, or Performance > GPU."
