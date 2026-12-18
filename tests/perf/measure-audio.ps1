<#
Little Alexey — измерение памяти и CPU звуковой системы на Windows (0.8.0 и 0.8.1 в одинаковых условиях).

Запуск (из папки проекта), сначала на установленной 0.8.0, потом после установки 0.8.1:
    powershell -NoProfile -ExecutionPolicy Bypass -File tests\perf\measure-audio.ps1 -Label 0.8.0
    powershell -NoProfile -ExecutionPolicy Bypass -File tests\perf\measure-audio.ps1 -Label 0.8.1

Что делает:
  1. Запускает установленное приложение с отладочным портом WebView2 только на 127.0.0.1 и только для
     этого запуска (переменная WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS задаётся в процессе скрипта).
  2. Через этот порт выполняет те же действия, что и пользователь (applyTheme, флажок «Музыка»,
     щелчок по аватару), и каждые 2 с снимает Working Set, Private Bytes, CPU и число процессов
     little-alexey.exe со всеми дочерними процессами msedgewebview2.exe, а также то, что сообщает
     звуковая система (LittleAlexeyAudio.state()) и размер JS-кучи.
  3. Фазы: Classic без музыки, Classic с музыкой, Survival без музыки, Survival с музыкой,
     длительная музыка Survival (-LongMinutes, по умолчанию 12), 20 переключений тем, 30 включений и
     выключений музыки, 50 голосовых реплик, музыка выключена в конце.
  4. В конце возвращает тему и флажок «Музыка», какими они были, и закрывает приложение.
  5. Пишет reports\0.8.1\perf\Audio_Perf_<метка>_<время>.csv и .json; если есть замеры обеих версий,
     пишет reports\0.8.1\perf\Audio_Perf_Compare.txt.

Тема и флажок «Музыка» на время замера меняются и затем восстанавливаются. Загрузки не запускаются.
Если приложение уже запущено, скрипт попросит его закрыть. Ничего не устанавливает и не удаляет.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Label,
    [string]$ExePath = "",
    [int]$LongMinutes = 12,
    [int]$Port = 9333,
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version 2.0
$Root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $OutDir) { $OutDir = Join-Path $Root "reports\0.8.1\perf" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$Stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$CsvPath = Join-Path $OutDir ("Audio_Perf_{0}_{1}.csv" -f $Label, $Stamp)
$JsonPath = Join-Path $OutDir ("Audio_Perf_{0}_{1}.json" -f $Label, $Stamp)
$Cpus = [Environment]::ProcessorCount

function Find-Exe {
    if ($ExePath -and (Test-Path -LiteralPath $ExePath)) { return (Resolve-Path -LiteralPath $ExePath).Path }
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "Little Alexey\little-alexey.exe"),
        (Join-Path $env:LOCALAPPDATA "Programs\Little Alexey\little-alexey.exe"),
        (Join-Path $env:ProgramFiles "Little Alexey\little-alexey.exe")
    )
    foreach ($c in $candidates) { if (Test-Path -LiteralPath $c) { return $c } }
    throw "Не найден установленный little-alexey.exe. Укажите путь: -ExePath <путь>"
}

# ---------- Chrome DevTools Protocol over the WebView2 debugging port ----------
$script:Ws = $null
$script:MsgId = 0
function Connect-Page {
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline) {
        try {
            $targets = Invoke-RestMethod -Uri ("http://127.0.0.1:{0}/json" -f $Port) -TimeoutSec 3
            $page = @($targets | Where-Object { $_.type -eq "page" -and $_.webSocketDebuggerUrl }) | Select-Object -First 1
            if ($page) {
                $ws = New-Object System.Net.WebSockets.ClientWebSocket
                [void]($ws.ConnectAsync([Uri]$page.webSocketDebuggerUrl, [Threading.CancellationToken]::None).GetAwaiter().GetResult())
                $script:Ws = $ws
                return
            }
        } catch { }
        Start-Sleep -Milliseconds 500
    }
    throw "Не удалось подключиться к окну приложения через порт $Port."
}

# [void] on the awaited sends: in Windows PowerShell 5.1 GetResult() returns a VoidTaskResult object
# that would otherwise become part of the function's output.
function Send-Cdp([string]$Method, $Params) {
    $script:MsgId += 1
    $id = $script:MsgId
    $payload = @{ id = $id; method = $Method; params = $Params } | ConvertTo-Json -Depth 10 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($payload)
    $segment = New-Object System.ArraySegment[byte] -ArgumentList @(, $bytes)
    [void]($script:Ws.SendAsync($segment, [System.Net.WebSockets.WebSocketMessageType]::Text, $true, [Threading.CancellationToken]::None).GetAwaiter().GetResult())
    $buffer = New-Object byte[] 1048576
    while ($true) {
        $stream = New-Object System.IO.MemoryStream
        do {
            $seg = New-Object System.ArraySegment[byte] -ArgumentList @(, $buffer)
            $result = $script:Ws.ReceiveAsync($seg, [Threading.CancellationToken]::None).GetAwaiter().GetResult()
            $stream.Write($buffer, 0, $result.Count)
        } while (-not $result.EndOfMessage)
        $text = [Text.Encoding]::UTF8.GetString($stream.ToArray())
        $message = $text | ConvertFrom-Json
        if (($message.PSObject.Properties.Name -contains "id") -and $message.id -eq $id) { return $message }
    }
}

function Invoke-Js([string]$Expression) {
    # userGesture: the action counts as a user's click (autoplay policy of WebView2), like a real click.
    $reply = Send-Cdp "Runtime.evaluate" @{ expression = $Expression; returnByValue = $true; awaitPromise = $true; userGesture = $true }
    if ($reply.PSObject.Properties.Name -contains "error") { throw ("CDP: " + ($reply.error | ConvertTo-Json -Compress)) }
    $r = $reply.result
    if ($r.PSObject.Properties.Name -contains "exceptionDetails") { throw ("JS: " + $r.exceptionDetails.text + " " + $Expression) }
    if ($r.result.PSObject.Properties.Name -contains "value") { return $r.result.value }
    return $null
}

$StateJs = @"
JSON.stringify({
  theme: document.documentElement.dataset.theme,
  music: document.querySelector('#music').checked,
  audio: window.LittleAlexeyAudio ? LittleAlexeyAudio.state() : null,
  heap: performance.memory ? performance.memory.usedJSHeapSize : null
})
"@
function Get-AppState { return (Invoke-Js $StateJs) | ConvertFrom-Json }
function Set-Theme([string]$Id) { [void](Invoke-Js "applyTheme('$Id'); document.documentElement.dataset.theme") }
function Set-Music([bool]$On) {
    $v = if ($On) { "true" } else { "false" }
    [void](Invoke-Js "(() => { const m = document.querySelector('#music'); if (m.checked !== $v) { m.checked = $v; m.dispatchEvent(new Event('change')); } return m.checked; })()")
}
function Play-Voice { [void](Invoke-Js "document.querySelector('#avatar').click(); true") }

# ---------- Process tree: little-alexey.exe and all its descendants (WebView2) ----------
function Get-Tree([int]$RootPid) {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name
    $ids = New-Object System.Collections.Generic.List[int]
    $ids.Add($RootPid)
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($p in $all) {
            if ($ids.Contains([int]$p.ParentProcessId) -and -not $ids.Contains([int]$p.ProcessId)) { $ids.Add([int]$p.ProcessId); $changed = $true }
        }
    }
    return $ids
}

$script:Rows = New-Object System.Collections.Generic.List[object]
$script:LastCpu = $null
$script:LastTime = $null
$script:TreeIds = $null
$script:TreeAt = [DateTime]::MinValue
function Take-Sample([string]$Phase) {
    if (((Get-Date) - $script:TreeAt).TotalSeconds -gt 10) { $script:TreeIds = Get-Tree $script:AppPid; $script:TreeAt = Get-Date }
    $ws = 0L; $priv = 0L; $cpu = 0.0; $count = 0
    foreach ($id in $script:TreeIds) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if (-not $p) { continue }
        $count += 1
        $ws += $p.WorkingSet64
        $priv += $p.PrivateMemorySize64
        try { $cpu += $p.TotalProcessorTime.TotalSeconds } catch { }
    }
    $now = Get-Date
    $pct = $null
    if ($script:LastCpu -ne $null) {
        $elapsed = ($now - $script:LastTime).TotalSeconds
        if ($elapsed -gt 0) { $pct = [math]::Round(100.0 * ($cpu - $script:LastCpu) / ($elapsed * $Cpus), 2) }
    }
    $script:LastCpu = $cpu; $script:LastTime = $now
    $st = $null
    try { $st = Get-AppState } catch { }
    $audio = if ($st) { $st.audio } else { $null }
    $mem = $null
    if ($audio -and ($audio.PSObject.Properties.Name -contains "memory")) { $mem = $audio.memory }
    $row = [pscustomobject]@{
        time          = $now.ToString("HH:mm:ss")
        phase         = $Phase
        workingSetMb  = [math]::Round($ws / 1MB, 1)
        privateMb     = [math]::Round($priv / 1MB, 1)
        cpuPercent    = $pct
        processes     = $count
        theme         = if ($st) { $st.theme } else { "" }
        music         = if ($st) { $st.music } else { "" }
        jsHeapMb      = if ($st -and $st.heap) { [math]::Round($st.heap / 1MB, 1) } else { $null }
        decoded       = if ($audio -and ($audio.music.PSObject.Properties.Name -contains "buffers")) { "buffers=" + $audio.music.buffers } elseif ($mem) { "decodedMb=" + [math]::Round($mem.decodedBytes / 1MB, 2) } else { "" }
        blobMb        = if ($mem) { [math]::Round($mem.blobBytes / 1MB, 2) } else { $null }
        decks         = if ($audio) { $audio.music.decks } else { $null }
    }
    $script:Rows.Add($row)
    return $row
}

function Run-Phase([string]$Name, [int]$Seconds) {
    Write-Host ("  {0} ({1} с)" -f $Name, $Seconds)
    [void](Take-Sample $Name)
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) {
        Start-Sleep -Seconds 2
        $r = Take-Sample $Name
    }
    Write-Host ("    Working Set {0} МБ, Private {1} МБ, CPU {2} %, процессов {3}" -f $r.workingSetMb, $r.privateMb, $r.cpuPercent, $r.processes)
}

function Summary([string]$Phase) {
    $rows = @($script:Rows | Where-Object { $_.phase -eq $Phase })
    if (-not $rows.Count) { return $null }
    $cpu = @($rows | Where-Object { $_.cpuPercent -ne $null } | ForEach-Object { [double]$_.cpuPercent })
    $tail = $rows[[math]::Max(0, $rows.Count - 5)..($rows.Count - 1)]
    # Linear trend of Private Bytes (MB per minute) over the phase.
    $n = $rows.Count; $slope = $null
    if ($n -ge 10) {
        $xs = 0..($n - 1) | ForEach-Object { $_ * 2.0 / 60.0 }
        $ys = $rows | ForEach-Object { [double]$_.privateMb }
        $mx = ($xs | Measure-Object -Average).Average; $my = ($ys | Measure-Object -Average).Average
        $num = 0.0; $den = 0.0
        for ($i = 0; $i -lt $n; $i++) { $num += ($xs[$i] - $mx) * ($ys[$i] - $my); $den += ($xs[$i] - $mx) * ($xs[$i] - $mx) }
        if ($den -gt 0) { $slope = [math]::Round($num / $den, 2) }
    }
    return [pscustomobject]@{
        phase              = $Phase
        samples            = $n
        workingSetMbEnd    = [math]::Round((($tail | Measure-Object workingSetMb -Average).Average), 1)
        privateMbEnd       = [math]::Round((($tail | Measure-Object privateMb -Average).Average), 1)
        privateMbMax       = ($rows | Measure-Object privateMb -Maximum).Maximum
        cpuPercentAvg      = if ($cpu.Count) { [math]::Round((($cpu | Measure-Object -Average).Average), 2) } else { $null }
        processes          = $rows[-1].processes
        privateTrendMbMin  = $slope
        audio              = $rows[-1].decoded + $(if ($rows[-1].blobMb -ne $null) { "; blobMb=" + $rows[-1].blobMb } else { "" })
    }
}

# ---------- Run ----------
Write-Host "Little Alexey — замер звуковой системы, метка $Label"
$exe = Find-Exe
Write-Host "Приложение: $exe"
$running = Get-Process -Name "little-alexey" -ErrorAction SilentlyContinue
if ($running) {
    Write-Host "Little Alexey уже запущен. Закройте его и нажмите Enter (или Ctrl+C для отмены)." -ForegroundColor Yellow
    [void](Read-Host)
    if (Get-Process -Name "little-alexey" -ErrorAction SilentlyContinue) { throw "Приложение всё ещё запущено." }
}
Write-Host "Во время замера (~$($LongMinutes + 10) мин) не трогайте окно приложения. Тема и флажок «Музыка» будут восстановлены."
$answer = Read-Host "Начать? (Y/N)"
if ($answer -notmatch '^[YyДд]') { Write-Host "Отменено."; exit 1 }

# The variable replaces the arguments the app passes itself (wry: the --disable-features list below), so
# they are repeated here unchanged and only the local debugging port is added.
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --remote-debugging-port=$Port"
$app = Start-Process -FilePath $exe -PassThru
$script:AppPid = $app.Id
Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
$restore = $null
try {
    Connect-Page
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline) {
        try { if (Invoke-Js "typeof applyTheme === 'function' && !!window.LittleAlexeyAudio") { break } } catch { }
        Start-Sleep -Milliseconds 500
    }
    # The first click of a user: unlocks sound under the WebView2 autoplay policy, as in normal use.
    [void](Invoke-Js "document.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })); true")
    $first = Get-AppState
    $restore = @{ theme = $first.theme; music = [bool]$first.music }
    $version = Invoke-Js "document.title"
    Write-Host ("Окно: {0}; тема {1}; музыка {2}" -f $version, $first.theme, $first.music)
    Start-Sleep -Seconds 15   # startup settles (component check, first paint)

    Set-Music $false; Set-Theme "wow-v2"; Run-Phase "classic-music-off" 60
    Set-Music $true;  Run-Phase "classic-music-on" 60
    Set-Music $false; Set-Theme "survival"; Run-Phase "survival-music-off" 60
    Set-Music $true;  Start-Sleep -Seconds 3
    $check = Get-AppState
    if (-not $check.audio.music.playing) { Write-Host "  Внимание: музыка Survival не играет (state: $($check.audio.music | ConvertTo-Json -Compress))" -ForegroundColor Yellow }
    Run-Phase "survival-music-on" 57
    Run-Phase "survival-music-long" ($LongMinutes * 60)

    Write-Host "  20 переключений тем (музыка включена)"
    for ($i = 0; $i -lt 20; $i++) {
        Set-Theme $(if ($i % 2 -eq 0) { "wow-v2" } else { "survival" })
        Start-Sleep -Milliseconds 1500
        [void](Take-Sample "theme-switching")
    }
    Run-Phase "after-20-theme-switches" 30

    Write-Host "  30 выключений и включений музыки"
    for ($i = 0; $i -lt 30; $i++) {
        Set-Music $false; Start-Sleep -Milliseconds 1000
        Set-Music $true; Start-Sleep -Milliseconds 1000
        [void](Take-Sample "music-toggling")
    }
    Run-Phase "after-30-music-toggles" 30

    Write-Host "  50 голосовых реплик"
    for ($i = 0; $i -lt 50; $i++) {
        Play-Voice; Start-Sleep -Milliseconds 800
        if ($i % 3 -eq 0) { [void](Take-Sample "voice-lines") }
    }
    Run-Phase "after-50-voice-lines" 30

    Set-Music $false
    Run-Phase "music-off-at-end" 60
}
finally {
    if ($restore -and $script:Ws) {
        try { Set-Theme $restore.theme; Set-Music $restore.music; Start-Sleep -Seconds 1; Write-Host ("Восстановлено: тема {0}, музыка {1}" -f $restore.theme, $restore.music) } catch { Write-Host "Не удалось восстановить тему/музыку: $_" -ForegroundColor Yellow }
    }
    if ($script:Ws) { try { $script:Ws.Dispose() } catch { } }
    try { if (-not $app.HasExited) { [void]$app.CloseMainWindow(); Start-Sleep -Seconds 3; if (-not $app.HasExited) { Stop-Process -Id $app.Id } } } catch { }
}

$script:Rows | Export-Csv -LiteralPath $CsvPath -NoTypeInformation -Encoding UTF8
$phases = "classic-music-off", "classic-music-on", "survival-music-off", "survival-music-on", "survival-music-long", "after-20-theme-switches", "after-30-music-toggles", "after-50-voice-lines", "music-off-at-end"
$summary = @($phases | ForEach-Object { Summary $_ } | Where-Object { $_ })
$report = [pscustomobject]@{
    label = $Label; window = $version; exe = $exe; started = $Stamp; logicalCpus = $Cpus; longMinutes = $LongMinutes
    os = (Get-CimInstance Win32_OperatingSystem).Caption
    note = "CPU — процент от всех логических процессоров (как в диспетчере задач). Private = Private Bytes, сумма по little-alexey.exe и дочерним msedgewebview2.exe."
    phases = $summary
}
$report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $JsonPath -Encoding UTF8
Write-Host ""
$summary | Format-Table phase, workingSetMbEnd, privateMbEnd, privateMbMax, cpuPercentAvg, processes, privateTrendMbMin -AutoSize | Out-String | Write-Host
Write-Host "Замер: $JsonPath"

# ---------- Comparison of the latest 0.8.0 and 0.8.1 runs ----------
$a = Get-ChildItem -LiteralPath $OutDir -Filter "Audio_Perf_0.8.0_*.json" -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1
$b = Get-ChildItem -LiteralPath $OutDir -Filter "Audio_Perf_0.8.1_*.json" -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1
if ($a -and $b) {
    $ra = Get-Content -LiteralPath $a.FullName -Raw -Encoding UTF8 | ConvertFrom-Json
    $rb = Get-Content -LiteralPath $b.FullName -Raw -Encoding UTF8 | ConvertFrom-Json
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add("Little Alexey — звуковая система, 0.8.0 и 0.8.1 на этом компьютере ($($rb.os), логических CPU: $($rb.logicalCpus))")
    $lines.Add("0.8.0: $($a.Name)")
    $lines.Add("0.8.1: $($b.Name)")
    $lines.Add("")
    $lines.Add(("{0,-26} {1,12} {2,12} {3,10} {4,10} {5,10} {6,10}" -f "Фаза", "Private 080", "Private 081", "WS 080", "WS 081", "CPU% 080", "CPU% 081"))
    foreach ($p in $phases) {
        $x = @($ra.phases | Where-Object { $_.phase -eq $p }) | Select-Object -First 1
        $y = @($rb.phases | Where-Object { $_.phase -eq $p }) | Select-Object -First 1
        if (-not $x -or -not $y) { continue }
        $lines.Add(("{0,-26} {1,12} {2,12} {3,10} {4,10} {5,10} {6,10}" -f $p, $x.privateMbEnd, $y.privateMbEnd, $x.workingSetMbEnd, $y.workingSetMbEnd, $x.cpuPercentAvg, $y.cpuPercentAvg))
    }
    $get = { param($r, $p) (@($r.phases | Where-Object { $_.phase -eq $p }) | Select-Object -First 1).privateMbEnd }
    $da = (& $get $ra "survival-music-on") - (& $get $ra "survival-music-off")
    $db = (& $get $rb "survival-music-on") - (& $get $rb "survival-music-off")
    $lines.Add("")
    $lines.Add(("Добавка музыки Survival к Private Bytes: 0.8.0 {0:N1} МБ, 0.8.1 {1:N1} МБ" -f $da, $db))
    if ($da -gt 0) { $lines.Add(("Снижение: {0:N0} %" -f (100.0 * (1 - $db / $da)))) }
    $lines.Add("Тренд Private Bytes за длительное воспроизведение (МБ/мин): 0.8.0 $((@($ra.phases | Where-Object { $_.phase -eq 'survival-music-long' }))[0].privateTrendMbMin), 0.8.1 $((@($rb.phases | Where-Object { $_.phase -eq 'survival-music-long' }))[0].privateTrendMbMin)")
    $lines.Add("Кеш WebView2 и сборка мусора дают колебания в десятки МБ; рост считается утечкой, только если он продолжается от фазы к фазе и не спадает при выключенной музыке.")
    $cmp = Join-Path $OutDir "Audio_Perf_Compare.txt"
    $lines | Set-Content -LiteralPath $cmp -Encoding UTF8
    Write-Host ""
    $lines | ForEach-Object { Write-Host $_ }
    Write-Host "Сравнение: $cmp"
}
