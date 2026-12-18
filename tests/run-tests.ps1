<#
  Little Alexey — регрессионные проверки перед релизом и после обновления компонентов.
  Совместим с Windows PowerShell 5.1 и PowerShell 7.

      powershell -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1 -Mode Quick
      powershell -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1 -Mode Full
      powershell -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1 -Mode Live [-Download]
      powershell -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1 -Mode Release
      powershell -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1 -Mode All -Download

  Quick   — UNIT: cargo test движка (если есть Rust), синтаксис JavaScript (если есть Node.js),
            конфигурация сборки, ссылки интерфейса на ресурсы, лишние изображения.
  Full    — Quick + UI: tests\ui\ui_test.py (Python 3.10+, Pillow, Playwright с Chromium).
  Live    — реальные запросы к площадкам установленным yt-dlp из данных Little Alexey (только чтение).
            Метаданные всегда; с -Download — короткие файлы во временную папку и проверка FFprobe.
  Release — установщик в dist\Release_<версия>: SHA256.txt, размер, версия, подпись, состав (если есть 7-Zip).
  All     — Quick, Full, Release и Live по очереди.

  Внешние программы запускаются через System.Diagnostics.Process: stdout и stderr читаются отдельно,
  код завершения проверяется явно, у каждого запуска есть таймаут (по истечении дерево процессов
  завершается). Предупреждения yt-dlp (WARNING:) не считаются ошибкой и попадают в отчёт; результат
  проверки определяется по фактическому ответу (корректный JSON, ожидаемый тип, число видео, файл и
  потоки по FFprobe). Ошибка одной проверки даёт FAIL или BLOCKED (внешнее ограничение площадки или
  сети), и проверки продолжаются.

  Ничего не меняет в установленной программе и данных пользователя: компоненты только запускаются,
  файлы пишутся во временную папку и удаляются. Отчёты:
    reports\<версия>\Windows_<Режим>_Test.txt   (Live — reports\0.7.0\Windows_Live_Test.txt)
    tests\out\<режим>_<время>.json
  Код выхода 0 — нет FAIL, 1 — есть FAIL.
#>
param(
  [ValidateSet("Quick", "Full", "Live", "Release", "All")] [string]$Mode = "Quick",
  [switch]$Download,
  [string]$Version = "",
  [int]$MetadataTimeout = 240,
  [int]$DownloadTimeout = 900
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version 2.0
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }
$Root = Split-Path -Parent $PSScriptRoot
$Out = Join-Path $PSScriptRoot "out"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
if (-not $Version) { $Version = (Get-Content -Raw -Encoding UTF8 (Join-Path $Root "src-tauri\tauri.conf.json") | ConvertFrom-Json).version }
$ReportDir = Join-Path $Root "reports\$Version"
New-Item -ItemType Directory -Force -Path $ReportDir | Out-Null
$Utf8Bom = New-Object System.Text.UTF8Encoding($true)

$script:Results = New-Object System.Collections.Generic.List[object]
$script:Log = New-Object System.Collections.Generic.List[string]

# ---------------------------------------------------------------- общие функции

function Write-Log([string]$Text) { $script:Log.Add($Text) }

function Add-Result {
  param([string]$Id, [string]$Status, [string]$Details = "", [string[]]$Warnings = @(), $ExitCode = $null, [double]$Seconds = 0)
  $item = [pscustomobject]@{ id = $Id; status = $Status; details = $Details; warnings = @($Warnings); exitCode = $ExitCode; seconds = [Math]::Round($Seconds, 1) }
  $script:Results.Add($item)
  $color = @{ PASS = "Green"; FAIL = "Red"; BLOCKED = "Yellow"; UNSUPPORTED = "DarkYellow"; "NOT TESTED" = "Gray" }[$Status]
  if (-not $color) { $color = "White" }
  Write-Host ("{0,-11} {1}  {2}" -f $Status, $Id, $Details) -ForegroundColor $color
  Write-Log ("{0,-11} {1}  {2}" -f $Status, $Id, $Details)
  if ($null -ne $ExitCode) { Write-Log ("            код завершения: {0}; время: {1} с" -f $ExitCode, $item.seconds) }
  foreach ($w in $Warnings) { Write-Log ("            предупреждение: " + $w) }
}

function Find-Exe([string[]]$Names) {
  foreach ($name in $Names) {
    $cmd = Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { return $cmd.Source }
  }
  return $null
}

# Windows command-line quoting (rules of CommandLineToArgvW), for ProcessStartInfo.Arguments.
function Format-Argument([string]$Value) {
  if ($Value.Length -gt 0 -and $Value -notmatch '[\s"]') { return $Value }
  $sb = New-Object System.Text.StringBuilder
  [void]$sb.Append('"')
  $slashes = 0
  foreach ($ch in $Value.ToCharArray()) {
    if ($ch -eq [char]92) { $slashes++; continue }
    if ($ch -eq [char]34) {
      [void]$sb.Append([char]92, 2 * $slashes + 1); $slashes = 0
      [void]$sb.Append([char]34); continue
    }
    if ($slashes) { [void]$sb.Append([char]92, $slashes); $slashes = 0 }
    [void]$sb.Append($ch)
  }
  if ($slashes) { [void]$sb.Append([char]92, 2 * $slashes) }
  [void]$sb.Append('"')
  return $sb.ToString()
}

function Stop-ProcessTree([int]$ProcessId) {
  try {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = Join-Path $env:SystemRoot "System32\taskkill.exe"
    $psi.Arguments = "/PID $ProcessId /T /F"
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $k = [System.Diagnostics.Process]::Start($psi)
    [void]$k.WaitForExit(15000)
  } catch { }
}

# Runs a program with separate stdout and stderr, an explicit exit code and a timeout.
# Never throws for the program's own output or exit code.
function Invoke-Tool {
  param([Parameter(Mandatory)] [string]$File, [string[]]$Arguments = @(), [int]$TimeoutSec = 180, [string]$WorkDir = $Root)
  $result = [pscustomobject]@{ Started = $false; ExitCode = $null; StdOut = ""; StdErr = ""; TimedOut = $false; Seconds = 0.0; Error = "" }
  $psi = New-Object System.Diagnostics.ProcessStartInfo
  $psi.FileName = $File
  $psi.Arguments = (@($Arguments | ForEach-Object { Format-Argument ([string]$_) }) -join " ")
  $psi.UseShellExecute = $false
  $psi.CreateNoWindow = $true
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  $psi.RedirectStandardInput = $true
  $psi.WorkingDirectory = $WorkDir
  $psi.StandardOutputEncoding = New-Object System.Text.UTF8Encoding($false)
  $psi.StandardErrorEncoding = New-Object System.Text.UTF8Encoding($false)
  $p = New-Object System.Diagnostics.Process
  $p.StartInfo = $psi
  $watch = [System.Diagnostics.Stopwatch]::StartNew()
  try { [void]$p.Start() } catch { $result.Error = "не удалось запустить ${File}: $($_.Exception.Message)"; return $result }
  $result.Started = $true
  try { $p.StandardInput.Close() } catch { }
  $outTask = $p.StandardOutput.ReadToEndAsync()
  $errTask = $p.StandardError.ReadToEndAsync()
  if (-not $p.WaitForExit($TimeoutSec * 1000)) {
    $result.TimedOut = $true
    Stop-ProcessTree $p.Id
    try { if (-not $p.HasExited) { $p.Kill() } } catch { }
    [void]$p.WaitForExit(15000)
  } else {
    $p.WaitForExit()   # lets the asynchronous readers reach the end of both streams
  }
  if ($outTask.Wait(15000)) { $result.StdOut = $outTask.Result }
  if ($errTask.Wait(15000)) { $result.StdErr = $errTask.Result }
  if ($p.HasExited) { $result.ExitCode = $p.ExitCode }
  $watch.Stop()
  $result.Seconds = $watch.Elapsed.TotalSeconds
  $p.Dispose()
  return $result
}

function Get-Lines([string]$Text, [string]$Pattern) {
  return @(($Text -split "`r?`n") | Where-Object { $_ -match $Pattern } | ForEach-Object { $_.Trim() })
}

function Get-Warnings([string]$StdErr) { return @(Get-Lines $StdErr '^\s*WARNING:') }

function Get-ErrorText($Run) {
  $errors = @(Get-Lines $Run.StdErr '^\s*ERROR:')
  if ($errors.Count) { $text = $errors[-1] }
  elseif ($Run.TimedOut) { $text = "таймаут" }
  elseif ($Run.Error) { $text = $Run.Error }
  else {
    $tail = @(($Run.StdErr -split "`r?`n") | Where-Object { $_.Trim() } | Select-Object -Last 2)
    $text = ($tail -join " ").Trim()
  }
  if ($text.Length -gt 300) { $text = $text.Substring(0, 300) + "…" }
  return $text
}

# External limits of a platform or of the network are BLOCKED; everything else is a FAIL.
function Get-FailureStatus([string]$Text) {
  if ($Text -match 'was deleted|has been deleted|has been removed|This video is unavailable|Video unavailable|does not exist|is no longer available') { return "BLOCKED" }
  # Little Alexey's Pinterest plugin: the pin needs an account or is hidden/removed — an access limit.
  # Its other message («В этом пине нет видео…», known issue D-01) stays a FAIL: it does not prove an outside cause.
  if ($Text -match 'не отдаёт этот пин без входа') { return "BLOCKED" }
  $blocked = 'HTTP Error 429|Too Many Requests|rate.?limit|login required|log in|Sign in to confirm|not a bot|empty media response|redirected to the login page|registered users|Private video|not available in your country|geo.?restrict|Unable to download (webpage|API page|JSON)|getaddrinfo|Name or service not known|Failed to resolve|timed out|Connection (reset|refused|aborted)|Remote end closed|CERTIFICATE_VERIFY_FAILED|SSL|Unable to connect to proxy|ProxyError|Tunnel connection failed|Network is unreachable'
  if ($Text -match $blocked) { return "BLOCKED" }
  return "FAIL"
}

# JSON of any size in both PowerShell versions, as dictionaries and arrays.
function ConvertFrom-JsonText([string]$Text) {
  if ($PSVersionTable.PSVersion.Major -ge 7) { return ($Text | ConvertFrom-Json -AsHashtable -Depth 1024) }
  Add-Type -AssemblyName System.Web.Extensions
  $serializer = New-Object System.Web.Script.Serialization.JavaScriptSerializer
  $serializer.MaxJsonLength = [int]::MaxValue
  $serializer.RecursionLimit = 1024
  return $serializer.DeserializeObject($Text)
}

function Get-Field($Object, [string]$Key) {
  if ($Object -is [System.Collections.IDictionary] -and ([System.Collections.IDictionary]$Object).Contains($Key)) { return , $Object[$Key] }
  return $null
}

# A JSON array as a PowerShell array. Assign the result ($x = Get-List ...); do not wrap the call in @():
# @(Get-List ...) would make an array whose only element is the whole list (the 0.7.0 bug that showed
# «форматов 1» and «элементов 1»).
function Get-List($Object, [string]$Key) {
  $value = Get-Field $Object $Key
  if ($null -eq $value) { return , @() }
  return , @($value)
}

function Read-JsonOutput($Run) {
  # yt-dlp -J prints one JSON document on stdout; warnings and errors go to stderr.
  $line = @(($Run.StdOut -split "`r?`n") | Where-Object { $_.TrimStart().StartsWith("{") } | Select-Object -Last 1)
  if (-not $line.Count) { return $null }
  try { return (ConvertFrom-JsonText $line[0]) } catch { throw "некорректный JSON: $($_.Exception.Message)" }
}

# ---------------------------------------------------------------- Quick

function Invoke-Quick {
  $cargo = Find-Exe @("cargo.exe", "cargo")
  if ($cargo) {
    $run = Invoke-Tool $cargo @("test", "--locked", "-p", "little-alexey-engine") -TimeoutSec 3600
    $summary = @(Get-Lines $run.StdOut '^test result:') | Select-Object -First 1
    if ($run.ExitCode -eq 0 -and $summary) { Add-Result "UNIT-engine-cargo-test" "PASS" $summary -ExitCode $run.ExitCode -Seconds $run.Seconds }
    else { Add-Result "UNIT-engine-cargo-test" "FAIL" ("$summary " + (Get-ErrorText $run)).Trim() -ExitCode $run.ExitCode -Seconds $run.Seconds }
  } else { Add-Result "UNIT-engine-cargo-test" "NOT TESTED" "нет Rust (cargo)" }

  $node = Find-Exe @("node.exe", "node")
  if ($node) {
    foreach ($js in "ui\app.js", "ui\audio.js", "ui\dropdown.js", "ui\selftest.js", "ui\updates.js", "ui\themes\themes.js", "tests\ui\tauri_stub.js", "tests\ui\scenarios.js") {
      $run = Invoke-Tool $node @("--check", (Join-Path $Root $js)) -TimeoutSec 60
      $status = if ($run.ExitCode -eq 0) { "PASS" } else { "FAIL" }
      Add-Result "UNIT-js-syntax-$([IO.Path]::GetFileName($js))" $status (Get-ErrorText $run | Where-Object { $status -eq "FAIL" }) -ExitCode $run.ExitCode -Seconds $run.Seconds
    }
  } else { Add-Result "UNIT-js-syntax" "NOT TESTED" "нет Node.js" }

  $conf = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "src-tauri\tauri.conf.json") | ConvertFrom-Json
  $win = $conf.app.windows[0]
  $ok = $conf.identifier -eq "com.rhinozu.littlealexey" -and $conf.productName -eq "Little Alexey" -and $win.decorations -eq $false -and $win.maximizable -eq $true
  Add-Result "UNIT-config-production" ($(if ($ok) { "PASS" } else { "FAIL" })) "id=$($conf.identifier); product=$($conf.productName); version=$($conf.version)"
  $caps = (Get-Content -Raw -Encoding UTF8 (Join-Path $Root "src-tauri\capabilities\main.json") | ConvertFrom-Json).permissions
  $need = "core:window:allow-minimize", "core:window:allow-toggle-maximize", "core:window:allow-close", "core:window:allow-start-dragging"
  $missing = @($need | Where-Object { $caps -notcontains $_ })
  Add-Result "UNIT-config-window-permissions" ($(if (-not $missing.Count) { "PASS" } else { "FAIL" })) ($missing -join ", ")
  $versions = @("src-tauri\Cargo.toml", "src-tauri\engine\Cargo.toml" | ForEach-Object {
    ([regex]::Match((Get-Content -Raw -Encoding UTF8 (Join-Path $Root $_)), '(?m)^version = "([^"]+)"')).Groups[1].Value })
  $same = @($versions | Where-Object { $_ -ne $conf.version }).Count -eq 0
  Add-Result "UNIT-config-versions" ($(if ($same) { "PASS" } else { "FAIL" })) "tauri.conf $($conf.version), Cargo $($versions -join ', ')"

  $ui = Join-Path $Root "ui"
  $text = ""
  foreach ($f in "style.css", "index.html", "themes\themes.css", "app.js") { $text += Get-Content -Raw -Encoding UTF8 (Join-Path $ui $f) }
  $refs = @([regex]::Matches($text, 'assets/[A-Za-z0-9_./-]+\.(png|webm|mp3|ogg)') | ForEach-Object { $_.Value } | Sort-Object -Unique)
  $absent = @($refs | Where-Object { -not (Test-Path -LiteralPath (Join-Path $ui ($_ -replace '/', '\'))) })
  Add-Result "UNIT-ui-asset-references" ($(if (-not $absent.Count) { "PASS" } else { "FAIL" })) "ссылок: $($refs.Count); нет файлов: $($absent -join ', ')"
  $dynamic = @([regex]::Matches($text, '\[data-icon="([a-z]+)"\]') | ForEach-Object { $n = $_.Groups[1].Value; "assets/icons/$n-48.png"; "assets/icons/$n-96.png" })
  $shipped = @(Get-ChildItem -Recurse -File -Filter *.png (Join-Path $ui "assets") | ForEach-Object { $_.FullName.Substring($ui.Length + 1) -replace '\\', '/' })
  $unused = @($shipped | Where-Object { $refs -notcontains $_ -and $dynamic -notcontains $_ })
  $hint = if ($unused.Count) { " — запустите scripts\cleanup-0.7.0.ps1" } else { "" }
  Add-Result "UNIT-ui-no-unused-images" ($(if (-not $unused.Count) { "PASS" } else { "FAIL" })) "PNG в ui: $($shipped.Count); не используются: $($unused -join ', ')$hint"
}

# ---------------------------------------------------------------- Full (UI)

function Invoke-Ui {
  $py = Find-Exe @("py.exe", "python.exe", "python3.exe")
  if (-not $py) { Add-Result "UI-suite" "NOT TESTED" "нет Python"; return }
  $prefix = @(); if ([IO.Path]::GetFileName($py) -ieq "py.exe") { $prefix = @("-3") }
  $check = Invoke-Tool $py ($prefix + @("-c", "import playwright, PIL")) -TimeoutSec 60
  if ($check.ExitCode -ne 0) { Add-Result "UI-suite" "NOT TESTED" "нет playwright/pillow: pip install playwright pillow; python -m playwright install chromium"; return }
  $dir = Join-Path $Out "ui"
  $run = Invoke-Tool $py ($prefix + @((Join-Path $PSScriptRoot "ui\ui_test.py"), "--out", $dir)) -TimeoutSec 3600
  $file = Join-Path $dir "ui_results.json"
  if (-not (Test-Path $file)) { Add-Result "UI-suite" "FAIL" ("нет ui_results.json; " + (Get-ErrorText $run)) -ExitCode $run.ExitCode -Seconds $run.Seconds; return }
  foreach ($r in @(Get-Content -Raw -Encoding UTF8 $file | ConvertFrom-Json)) { Add-Result $r.id $r.status $r.details }
}

# ---------------------------------------------------------------- Live

function Find-Component([string]$Name, [string]$Exe) {
  $compHome = Join-Path $env:LOCALAPPDATA "com.rhinozu.littlealexey\components\$Name"
  $active = Join-Path $compHome "active.json"
  if (-not (Test-Path -LiteralPath $active)) { return $null }
  $slot = (Get-Content -Raw -Encoding UTF8 $active | ConvertFrom-Json).slot
  $found = Get-ChildItem -Recurse -File -Filter $Exe (Join-Path $compHome "$slot\payload") -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($found) { return $found.FullName }
  return $null
}

function Test-MediaFile([string]$FfProbe, [string]$Path) {
  $run = Invoke-Tool $FfProbe @("-v", "error", "-show_entries", "stream=codec_type,codec_name,width,height:format=duration", "-of", "json", $Path) -TimeoutSec 120
  if ($run.TimedOut -or $run.ExitCode -ne 0) { return [pscustomobject]@{ Ok = $false; Text = "FFprobe: " + (Get-ErrorText $run) } }
  try { $info = ConvertFrom-JsonText $run.StdOut } catch { return [pscustomobject]@{ Ok = $false; Text = "FFprobe вернул некорректный JSON" } }
  $streams = Get-List $info "streams"
  $video = @($streams | Where-Object { (Get-Field $_ "codec_type") -eq "video" }) | Select-Object -First 1
  $audio = @($streams | Where-Object { (Get-Field $_ "codec_type") -eq "audio" }).Count
  $duration = 0.0
  [void][double]::TryParse([string](Get-Field (Get-Field $info "format") "duration"), [System.Globalization.NumberStyles]::Float, [System.Globalization.CultureInfo]::InvariantCulture, [ref]$duration)
  if (-not $video) { return [pscustomobject]@{ Ok = $false; Text = "в файле нет видеопотока" } }
  if ($duration -le 0) { return [pscustomobject]@{ Ok = $false; Text = "длительность не определена" } }
  $w = [int](Get-Field $video "width"); $h = [int](Get-Field $video "height")
  $text = "{0} {1}x{2}, звук: {3}, {4:N1} с" -f (Get-Field $video "codec_name"), $w, $h, $(if ($audio) { "есть" } else { "нет" }), $duration
  return [pscustomobject]@{ Ok = $true; Text = $text; Short = [Math]::Min($w, $h); Audio = [bool]$audio }
}

# What the source offers for one video: the best frame (shorter side) and whether it has sound.
# Audio: "есть" — a format with a known audio codec; "нет" — every format says acodec=none;
# "неизвестно" — the site does not say (for example Instagram progressive files with acodec=null).
function Get-SourceInfo($Entry) {
  $formats = Get-List $Entry "formats"
  $best = 0; $bestText = ""; $known = $false; $unknown = $false
  foreach ($f in $formats) {
    $v = Get-Field $f "vcodec"; $a = Get-Field $f "acodec"
    $w = Get-Field $f "width"; $h = Get-Field $f "height"
    $isVideo = ($v -is [string] -and $v -ne "none") -or ($null -eq $v -and $null -ne $w -and $null -ne $h)
    if ($a -is [string] -and $a -ne "none") { $known = $true }
    if ($isVideo -and $null -eq $a) { $unknown = $true }
    if ($isVideo -and $null -ne $w -and $null -ne $h) {
      $short = [Math]::Min([int]$w, [int]$h)
      if ($short -gt $best) { $best = $short; $bestText = "${w}x${h}" }
    }
  }
  $audio = if ($known) { "есть" } elseif ($unknown) { "неизвестно" } else { "нет" }
  return [pscustomobject]@{ Best = $best; BestText = $bestText; Audio = $audio; Formats = $formats.Count }
}

function Get-EntryAt($Entries, $Position) {
  return @($Entries | Where-Object { "$(Get-Field $_ 'playlist_index')" -eq "$Position" }) | Select-Object -First 1
}

function Invoke-Live {
  $yt = Find-Component "yt-dlp" "yt-dlp.exe"
  $ffmpeg = Find-Component "ffmpeg" "ffmpeg.exe"
  $ffprobe = Find-Component "ffmpeg" "ffprobe.exe"
  $deno = Find-Component "deno" "deno.exe"
  if (-not ($yt -and $ffmpeg -and $deno)) { Add-Result "LIVE-components" "BLOCKED" "компоненты Little Alexey не установлены (запустите программу один раз)"; return }

  $versions = @()
  foreach ($c in @(@($yt, "--version"), @($ffmpeg, "-version"), @($ffprobe, "-version"), @($deno, "--version"))) {
    if (-not $c[0]) { continue }
    $run = Invoke-Tool $c[0] @($c[1]) -TimeoutSec 60
    $first = @(($run.StdOut -split "`r?`n") | Where-Object { $_.Trim() } | Select-Object -First 1)
    $label = [IO.Path]::GetFileName($c[0])
    if ($run.ExitCode -eq 0 -and $first.Count) { $versions += "${label}: $($first[0].Trim())"; Write-Log "Компонент ${label}: $($first[0].Trim()) — $($c[0])" }
    else { Add-Result "LIVE-component-$label" "FAIL" ("не запускается: " + (Get-ErrorText $run)) -ExitCode $run.ExitCode -Seconds $run.Seconds }
  }
  Add-Result "LIVE-components" "PASS" ($versions -join "; ")

  $manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "src-tauri\engine\components-manifest.json") | ConvertFrom-Json
  $pinned = ($manifest.components | Where-Object { $_.key -eq "yt-dlp" }).sha256
  $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $yt).Hash.ToLowerInvariant()
  Add-Result "LIVE-component-sha-yt-dlp" ($(if ($actual -eq $pinned) { "PASS" } else { "FAIL" })) "SHA-256 $actual (закреплено $pinned)"

  $plugins = @((Join-Path $env:LOCALAPPDATA "Little Alexey\ytdlp-plugins"), (Join-Path $env:LOCALAPPDATA "Programs\Little Alexey\ytdlp-plugins")) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
  $base = @("--ignore-config", "--no-colors", "--encoding", "utf-8", "--socket-timeout", "25", "--retries", "3", "--fragment-retries", "3",
            "--no-js-runtimes", "--js-runtimes", "deno:$deno", "--ffmpeg-location", $ffmpeg, "--no-plugin-dirs")
  if ($plugins) { $base += @("--plugin-dirs", $plugins); Write-Log "Плагины yt-dlp: $plugins" } else { Write-Log "Плагины yt-dlp: папка установки не найдена (Pinterest-плагин не используется)" }

  $temp = Join-Path ([IO.Path]::GetTempPath()) ("little-alexey-live-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $temp | Out-Null
  try {
    $cases = (Get-Content -Raw -Encoding UTF8 (Join-Path $PSScriptRoot "live\live_cases.json") | ConvertFrom-Json).cases
    foreach ($c in $cases) {
      try { Invoke-LiveCase $c $yt $ffprobe $base $temp }
      catch { Add-Result $c.id "FAIL" ("$($c.type): сбой проверки: $($_.Exception.Message)") }
    }
  } finally { Remove-Item -Recurse -Force -LiteralPath $temp -ErrorAction SilentlyContinue }
}

function Invoke-LiveCase($c, [string]$yt, $ffprobe, [string[]]$base, [string]$temp) {
  $e = $c.expect
  $wantKind = [string]$e.kind
  $wantVideos = if ($e.PSObject.Properties["videos"]) { [int]$e.videos } else { 0 }
  $flat = $e.PSObject.Properties["flat"] -and $e.flat
  $wantDownload = $e.PSObject.Properties["download"] -and $e.download
  $known = if ($c.PSObject.Properties["known_issue"]) { " (известная проблема $($c.known_issue), DEFERRED)" } else { "" }

  $metaArgs = $base + @("--yes-playlist", "--ignore-no-formats-error", "--skip-download", "-J", "--playlist-items", "1:20")
  if ($flat) { $metaArgs += "--flat-playlist" }
  $urls = @([string]$c.url)
  if ($c.PSObject.Properties["alternatives"]) { $urls += @($c.alternatives | ForEach-Object { [string]$_ }) }
  $tried = @()
  foreach ($url in $urls) {
    $run = Invoke-Tool $yt ($metaArgs + @("--", $url)) -TimeoutSec $MetadataTimeout
    $hasJson = @(($run.StdOut -split "`r?`n") | Where-Object { $_.TrimStart().StartsWith("{") }).Count -gt 0
    if ($hasJson -or $run.TimedOut -or (Get-FailureStatus (Get-ErrorText $run)) -ne "BLOCKED") { break }
    $tried += "$url — $(Get-ErrorText $run)"
  }
  $warnings = @(Get-Warnings $run.StdErr)
  $label = "$($c.type)"
  if ($urls.Count -gt 1) {
    $label += " [ссылка: $url]"
    if ($tried.Count) { $warnings = @($warnings) + @($tried | ForEach-Object { "недоступная альтернатива: $_" }) }
  }

  if ($run.TimedOut) { Add-Result $c.id "FAIL" "${label}: yt-dlp не ответил за $MetadataTimeout с" $warnings $run.ExitCode $run.Seconds; return }
  try { $info = Read-JsonOutput $run } catch { Add-Result $c.id "FAIL" "${label}: $($_.Exception.Message)" $warnings $run.ExitCode $run.Seconds; return }

  if ($wantKind -eq "error") {
    if ($null -eq $info -and $run.ExitCode -ne 0) { Add-Result $c.id "PASS" "${label}: ожидаемая ошибка — $(Get-ErrorText $run)" $warnings $run.ExitCode $run.Seconds; return }
    # With --ignore-no-formats-error (as Little Alexey 0.7.0 calls it) yt-dlp answers an unavailable video with
    # сведения без форматов и кодом 0; приложение такой ответ тоже отклоняет — это ожидаемая ошибка.
    $errFormats = Get-List $info "formats"
    if ($null -ne $info -and [string](Get-Field $info "_type") -ne "playlist" -and $errFormats.Count -eq 0 -and $null -eq (Get-Field $info "url")) {
      $why = @($warnings | Where-Object { $_ -notmatch 'No video formats found|Requested format is not available' }) | Select-Object -First 1
      Add-Result $c.id "PASS" "${label}: ожидаемая ошибка — сведения без медиаформатов ($why)" $warnings $run.ExitCode $run.Seconds; return
    }
    Add-Result $c.id "FAIL" "${label}: ожидалась ошибка, а yt-dlp вернул сведения с медиаформатами" $warnings $run.ExitCode $run.Seconds
    return
  }
  if ($null -eq $info) {
    $text = Get-ErrorText $run
    $status = Get-FailureStatus $text
    if ($status -eq "BLOCKED" -and $text -match 'was deleted|has been deleted|has been removed|unavailable|does not exist|no longer available') { $text += " — тестовый материал удалён или недоступен: замените ссылку в tests\live\live_cases.json" }
    Add-Result $c.id $status ("${label}: $text" + $known) $warnings $run.ExitCode $run.Seconds
    return
  }

  $type = [string](Get-Field $info "_type")
  $entries = @()
  if ($type -eq "playlist") { $all = Get-List $info "entries"; $entries = @($all | Where-Object { $null -ne $_ }) }
  $formats = Get-List $info "formats"
  $videoEntries = @($entries | Where-Object { $f = Get-Field $_ "formats"; -not ($null -ne $f -and @($f).Count -eq 0) })
  $kind = if ($type -ne "playlist") { "video" } elseif ($wantKind -eq "post") { "post" } else { "playlist" }
  if ($kind -eq "video") { $hasMedia = $formats.Count -gt 0 -or $null -ne (Get-Field $info "url") }
  else { $hasMedia = $videoEntries.Count -gt 0 }

  $problems = @()
  if ($kind -ne $wantKind) { $problems += "тип $type, ожидался $wantKind" }
  if ($kind -ne "video" -and $videoEntries.Count -lt $wantVideos) { $problems += "видео $($videoEntries.Count), ожидалось не меньше $wantVideos" }
  if (-not $hasMedia) { $problems += "нет медиаформатов" }
  $details = "${label}: тип $type; элементов $($entries.Count); видео $($videoEntries.Count)"
  if ($kind -eq "video") { $details = "${label}: видео «$([string](Get-Field $info 'title'))», форматов $($formats.Count)" }
  if ($run.ExitCode -ne 0) { $details += "; yt-dlp завершился с кодом $($run.ExitCode): $(Get-ErrorText $run)" }

  if (-not $problems.Count -and $kind -eq "post" -and $c.PSObject.Properties["check_positions"] -and $c.check_positions) {
    # Little Alexey downloads an item by its original position (--playlist-items N, photos counted). Every video
    # position and the img_index of the link must give exactly the item with the same id as in the full list.
    $positions = @($videoEntries | ForEach-Object { Get-Field $_ "playlist_index" })
    $imgIndex = $null
    $m = [regex]::Match($url, '[?&]img_index=(\d+)')
    if ($m.Success) { $imgIndex = [int]$m.Groups[1].Value }
    if ($null -ne $imgIndex -and $positions -notcontains $imgIndex) { $positions += $imgIndex }
    $mismatch = @(); $checked = 0
    foreach ($pos in $positions) {
      $expected = Get-EntryAt $entries $pos
      $one = Invoke-Tool $yt ($base + @("--no-playlist", "--ignore-no-formats-error", "--playlist-items", "$pos", "--skip-download", "-J", "--", $url)) -TimeoutSec $MetadataTimeout
      $warnings = @($warnings) + @(Get-Warnings $one.StdErr)
      try { $oneInfo = Read-JsonOutput $one } catch { $oneInfo = $null }
      $got = $oneInfo
      if ($null -ne $oneInfo -and [string](Get-Field $oneInfo "_type") -eq "playlist") { $list = Get-List $oneInfo "entries"; $got = @($list | Where-Object { $null -ne $_ }) | Select-Object -First 1 }
      $checked++
      if ($null -eq $expected -or $null -eq $got -or "$(Get-Field $got 'id')" -ne "$(Get-Field $expected 'id')") {
        $mismatch += "позиция ${pos}: ожидался id $(Get-Field $expected 'id'), получен $(if ($got) { Get-Field $got 'id' } else { (Get-ErrorText $one) })"
      }
    }
    $details += "; позиции проверены: $checked, расхождений: $($mismatch.Count)"
    if ($null -ne $imgIndex) {
      $target = Get-EntryAt $entries $imgIndex
      $isVideo = $null -ne $target -and (@($videoEntries | Where-Object { "$(Get-Field $_ 'playlist_index')" -eq "$imgIndex" }).Count -gt 0)
      if ($null -eq $target) { $problems += "img_index=${imgIndex}: такого элемента в публикации нет" }
      elseif ($isVideo) { $details += "; img_index=${imgIndex}: видео (id $(Get-Field $target 'id')) — приложение выберет только его" }
      else { $details += "; img_index=${imgIndex}: фото — приложение выберет все видео публикации" }
    }
    if ($mismatch.Count) { $problems += $mismatch }
  }

  if (-not $problems.Count -and $Download -and $wantDownload) {
    if (-not $ffprobe) { Add-Result $c.id "BLOCKED" "$details; нет FFprobe для проверки файла" $warnings $run.ExitCode $run.Seconds; return }
    $items = @(if ($kind -eq "post") { $videoEntries | ForEach-Object { Get-Field $_ "playlist_index" } } else { 1 })
    $okFiles = 0
    $notes = @()
    $seconds = $run.Seconds
    foreach ($i in $items) {
      $dir = Join-Path $temp "$($c.id)-$i"
      New-Item -ItemType Directory -Force -Path $dir | Out-Null
      # Best quality, as the application's default; a silent source falls back to the video alone (bv*).
      $dlArgs = $base + @("--no-playlist", "--playlist-items", "$i", "--format", "bv*+ba/bv*/b",
        "--merge-output-format", "mp4", "--paths", $dir, "--output", "%(id)s.%(ext)s", "--no-simulate", "--newline",
        "--print", "after_move:LA_FILE:%(filepath)s", "--", $url)
      $dl = Invoke-Tool $yt $dlArgs -TimeoutSec $DownloadTimeout
      $seconds += $dl.Seconds
      $warnings = @($warnings) + @(Get-Warnings $dl.StdErr)
      $file = @(Get-Lines $dl.StdOut '^LA_FILE:' | ForEach-Object { $_.Substring(8) }) | Select-Object -Last 1
      if ($dl.TimedOut) { $notes += "элемент ${i}: загрузка не завершилась за $DownloadTimeout с"; continue }
      if ($dl.ExitCode -ne 0 -or -not $file -or -not (Test-Path -LiteralPath $file)) {
        $notes += "элемент ${i}: файл не создан (код $($dl.ExitCode)): $(Get-ErrorText $dl)"; continue
      }
      $size = (Get-Item -LiteralPath $file).Length
      $probe = Test-MediaFile $ffprobe $file
      $entry = if ($kind -eq "post") { Get-EntryAt $entries $i } else { $info }
      $src = Get-SourceInfo $entry
      $srcText = "источник: лучший кадр $($src.BestText), звук: $($src.Audio)"
      if (-not ($probe.Ok -and $size -gt 0)) { $notes += "элемент ${i}: $($probe.Text); $srcText"; continue }
      $itemProblems = @()
      if ($src.Audio -eq "есть" -and -not $probe.Audio) { $itemProblems += "в источнике есть звук, в файле нет" }
      if ($src.Best -gt 0 -and $probe.Short -lt $src.Best) { $itemProblems += "кадр $($probe.Short)p ниже лучшего доступного $($src.Best)p" }
      if ($kind -eq "post") {
        $stem = [IO.Path]::GetFileNameWithoutExtension($file)
        if ($stem -ne "$(Get-Field $entry 'id')") { $itemProblems += "файл $stem не соответствует элементу $(Get-Field $entry 'id')" }
      }
      $silent = if (-not $probe.Audio -and $src.Audio -ne "есть") { " (в оригинале звука нет — дорожка не добавляется)" } else { "" }
      $note = ("элемент {0}: {1:N1} МБ, {2}{3}; {4}" -f $i, ($size / 1MB), $probe.Text, $silent, $srcText)
      if ($itemProblems.Count) { $problems += "элемент ${i}: " + ($itemProblems -join ", "); $notes += $note }
      else { $okFiles++; $notes += $note }
    }
    $details += "; скачано и проверено FFprobe: $okFiles из $($items.Count) (" + ($notes -join "; ") + ")"
    if ($problems.Count) {
      # The file exists but differs from the source (sound, frame, item): a fault, never an outside limit.
      Add-Result $c.id "FAIL" ("$details; " + ($problems -join "; ")) $warnings $run.ExitCode $seconds
      return
    }
    if ($okFiles -ne $items.Count) {
      $status = Get-FailureStatus ($notes -join " ")
      Add-Result $c.id $status $details $warnings $run.ExitCode $seconds
      return
    }
    Add-Result $c.id "PASS" $details $warnings $run.ExitCode $seconds
    return
  }

  if ($problems.Count) { Add-Result $c.id "FAIL" ("$details; " + ($problems -join "; ") + $known) $warnings $run.ExitCode $run.Seconds }
  else { Add-Result $c.id "PASS" $details $warnings $run.ExitCode $run.Seconds }
}

# ---------------------------------------------------------------- Release

function Invoke-Release {
  $dist = Join-Path $Root "dist\Release_$Version"
  $setup = Join-Path $dist "Little-Alexey-$Version-x64-Online-setup.exe"
  if (-not (Test-Path -LiteralPath $setup)) { Add-Result "REL-installer-present" "FAIL" "нет $setup"; return }
  $size = (Get-Item -LiteralPath $setup).Length
  Add-Result "REL-installer-present" "PASS" ("{0:N1} МБ" -f ($size / 1MB))
  $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $setup).Hash.ToLowerInvariant()
  $sums = Join-Path $dist "SHA256.txt"
  $listed = @(if (Test-Path -LiteralPath $sums) { Get-Content -Encoding UTF8 $sums | Where-Object { $_ -like "*$([IO.Path]::GetFileName($setup))*" } })
  $match = @($listed | Where-Object { $_.ToLowerInvariant().StartsWith($hash) }).Count -gt 0
  Add-Result "REL-sha256" ($(if ($match) { "PASS" } else { "FAIL" })) $hash
  $ver = (Get-Item -LiteralPath $setup).VersionInfo
  Add-Result "REL-version" ($(if ("$($ver.ProductVersion)" -like "$Version*") { "PASS" } else { "FAIL" })) "ProductVersion=$($ver.ProductVersion); $($ver.ProductName)"
  $sig = Get-AuthenticodeSignature -LiteralPath $setup
  Add-Result "REL-signature" "PASS" "подпись: $($sig.Status) (установщик не подписан — ожидаемо, SmartScreen покажет предупреждение)"
  foreach ($doc in "README_RU.txt", "THIRD_PARTY_NOTICES.txt", "SHA256.txt", "CHANGELOG.md") {
    Add-Result "REL-doc-$doc" ($(if (Test-Path -LiteralPath (Join-Path $dist $doc)) { "PASS" } else { "FAIL" }))
  }
  $sevenZip = Find-Exe @("7z.exe")
  if (-not $sevenZip -and (Test-Path "$env:ProgramFiles\7-Zip\7z.exe")) { $sevenZip = "$env:ProgramFiles\7-Zip\7z.exe" }
  if (-not $sevenZip) { Add-Result "REL-contents" "NOT TESTED" "нет 7-Zip"; return }
  $run = Invoke-Tool $sevenZip @("l", "-ba", "-slt", $setup) -TimeoutSec 120
  if ($run.ExitCode -ne 0) { Add-Result "REL-contents" "FAIL" ("7-Zip: " + (Get-ErrorText $run)) -ExitCode $run.ExitCode; return }
  $files = @(Get-Lines $run.StdOut '^Path = ' | ForEach-Object { $_.Substring(7) -replace '\\', '/' })
  $need = "little-alexey.exe", "WebView2Loader.dll", "uninstall.exe", "tools/THIRD-PARTY.txt", "tools/COPYING.GPLv3.txt", "tools/runtime/msvcp140.dll",
          "tools/runtime/vcruntime140.dll", "tools/runtime/vcruntime140_1.dll", "tools/runtime/vcomp140.dll", "ytdlp-plugins/little_alexey/yt_dlp_plugins/extractor/little_alexey_pinterest.py"
  $missing = @($need | Where-Object { $files -notcontains $_ })
  Add-Result "REL-contents" ($(if (-not $missing.Count) { "PASS" } else { "FAIL" })) "файлов: $($files.Count); нет: $($missing -join ', ')"
}

# ---------------------------------------------------------------- запуск и отчёты

function Save-Report([string]$Name, [datetime]$Started) {
  $stamp = Get-Date -Format "yyyyMMdd_HHmmss"
  $json = Join-Path $Out "$($Name.ToLower())_$stamp.json"
  [IO.File]::WriteAllText($json, ($script:Results | ConvertTo-Json -Depth 5), $Utf8Bom)
  $counts = @("PASS", "FAIL", "BLOCKED", "UNSUPPORTED", "NOT TESTED" | ForEach-Object { $s = $_; "$s $(@($script:Results | Where-Object { $_.status -eq $s }).Count)" })
  $warnTotal = (@($script:Results | ForEach-Object { @($_.warnings).Count }) | Measure-Object -Sum).Sum
  $head = @(
    "Little Alexey $Version — отчёт проверок, режим $Name",
    "Начало: $($Started.ToString('yyyy-MM-dd HH:mm:ss')); конец: $((Get-Date).ToString('yyyy-MM-dd HH:mm:ss'))",
    "PowerShell $($PSVersionTable.PSVersion) ($($PSVersionTable.PSEdition)); $([Environment]::OSVersion.VersionString); компьютер: $env:COMPUTERNAME",
    "Скачивание: $(if ($Download) { 'да' } else { 'нет' }); таймауты: метаданные $MetadataTimeout с, загрузка $DownloadTimeout с",
    "Итого: $($counts -join ', '); предупреждений yt-dlp: $warnTotal",
    "JSON: $json",
    "")
  $file = Join-Path $ReportDir "Windows_$($Name)_Test.txt"
  [IO.File]::WriteAllText($file, (($head + $script:Log) -join "`r`n") + "`r`n", $Utf8Bom)
  Write-Host ""
  Write-Host ("Итого ({0}): {1}" -f $Name, ($counts -join ", "))
  Write-Host "Отчёт: $file"
}

function Invoke-Mode([string]$Name) {
  $script:Results = New-Object System.Collections.Generic.List[object]
  $script:Log = New-Object System.Collections.Generic.List[string]
  $started = Get-Date
  Write-Host ""
  Write-Host "== $Name" -ForegroundColor Cyan
  try {
    switch ($Name) {
      "Quick" { $null = Invoke-Quick }
      "Full" { $null = Invoke-Quick; $null = Invoke-Ui }
      "Live" { $null = Invoke-Live }
      "Release" { $null = Invoke-Release }
    }
  } catch {
    Add-Result "RUN-$Name" "FAIL" ("сбой сценария проверок: " + $_.Exception.Message + " (строка " + $_.InvocationInfo.ScriptLineNumber + ")")
  }
  Save-Report $Name $started
  return @($script:Results | Where-Object { $_.status -eq "FAIL" }).Count
}

$failures = 0
$modes = @(if ($Mode -eq "All") { "Quick", "Full", "Release", "Live" } else { $Mode })
foreach ($m in $modes) { $failures += Invoke-Mode $m }
exit ([int]($failures -gt 0))
