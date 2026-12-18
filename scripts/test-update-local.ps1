<#
  Little Alexey: full check of the app's self-update on this computer, isolated from the working
  installation. Nothing is published and the working Little Alexey is not touched.

      powershell -ExecutionPolicy Bypass -File scripts\test-update-local.ps1

  How it is isolated: it builds the TEST variant (identifier com.rhinozu.littlealexey.test, program
  "Little Alexey TEST", its own install folder and data folder), signs it with a throwaway key made in
  a temporary folder (not your real update key), and serves the update from a local test server on
  127.0.0.1 (plain HTTP is allowed only in these TEST builds). The two test versions are 0.9.0 and
  0.9.1 — test numbers inside the TEST variant, never a real release.

  Steps: build TEST 0.9.0 and TEST 0.9.1 (MSVC) → install 0.9.0 silently (no admin rights) → put a
  marker file in the TEST data folder → start the local server and the TEST app → you click
  «Установить» in the update window → the script waits for the program to become 0.9.1 and checks
  that the marker and the WebView2 data (settings) are still there → removes the TEST app (unless
  -KeepTestApp). Report: reports\0.9.0\Windows_Update_Test.txt
#>
param([int]$Port = 47615, [switch]$KeepTestApp, [int]$WaitMinutes = 15)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Root = Split-Path -Parent $PSScriptRoot
$Target = "x86_64-pc-windows-msvc"
$TauriCli = "@tauri-apps/cli@2.13.1"
$Work = Join-Path $env:TEMP ("little-alexey-update-test-" + (Get-Date -Format "yyyyMMdd-HHmmss"))
$Serve = Join-Path $Work "serve"
$TestData = Join-Path $env:LOCALAPPDATA "com.rhinozu.littlealexey.test"
$InstallDir = Join-Path $env:LOCALAPPDATA "Little Alexey TEST"
$TestExe = Join-Path $InstallDir "little-alexey-test.exe"
$Report = Join-Path $Root "reports\0.9.0\Windows_Update_Test.txt"
$results = New-Object System.Collections.Generic.List[string]
$failed = 0

function Step($text) { Write-Host ""; Write-Host "== $text" -ForegroundColor Cyan }
function Record($status, $case, $details) {
  $line = "{0,-11} {1} — {2}" -f $status, $case, $details
  $results.Add($line)
  $color = if ($status -eq "PASS") { "Green" } elseif ($status -eq "FAIL") { "Red" } else { "Yellow" }
  Write-Host $line -ForegroundColor $color
  if ($status -eq "FAIL") { $script:failed++ }
}
function Utf8NoBom($path, $text) { [IO.File]::WriteAllText($path, $text, (New-Object Text.UTF8Encoding $false)) }

Step "Среда"
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "build-msvc.ps1") -CheckOnly
if ($LASTEXITCODE -ne 0) { Write-Host "Сначала подготовьте среду (scripts\build-msvc.ps1 -InstallMissing)." -ForegroundColor Red; exit 1 }
if (Test-Path -LiteralPath $TestExe) { Write-Host "TEST-версия уже установлена в $InstallDir — сначала удалите её (Параметры → Приложения)." -ForegroundColor Red; exit 1 }
New-Item -ItemType Directory -Force -Path $Serve | Out-Null

$server = $null
try {
  Step "Временный ключ (только для этой проверки)"
  $key = Join-Path $Work "throwaway.key"
  # Windows PowerShell drops empty arguments, so the empty password is written as --password=.
  & npx --yes $TauriCli signer generate --ci "--password=" -w $key | Out-Null
  if (-not (Test-Path -LiteralPath "$key.pub")) { throw "Временный ключ не создан." }
  $env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content -Raw -LiteralPath $key).Trim()
  $pub = (Get-Content -Raw -LiteralPath "$key.pub").Trim()

  & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "prepare-windows-tools.ps1") | Out-Null

  $built = @{}
  foreach ($version in "0.9.0", "0.9.1") {
    Step "Сборка TEST $version (MSVC)"
    $conf = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "src-tauri\tauri.test.conf.json") | ConvertFrom-Json
    $conf.version = $version
    $conf.bundle | Add-Member -NotePropertyName createUpdaterArtifacts -NotePropertyValue $true -Force
    $conf | Add-Member -NotePropertyName plugins -NotePropertyValue ([pscustomobject]@{
      updater = [pscustomobject]@{
        pubkey = $pub
        endpoints = @("http://127.0.0.1:$Port/latest.json")
        dangerousInsecureTransportProtocol = $true
        windows = [pscustomobject]@{ installMode = "passive" }
      }
    }) -Force
    $configFile = Join-Path $Work "test-$version.json"
    Utf8NoBom $configFile ($conf | ConvertTo-Json -Depth 10)
    Push-Location $Root
    try {
      $env:LITTLE_ALEXEY_BUILD = "$version-msvc-updatetest"
      & npx --yes $TauriCli build --ci --target $Target --features test-build --config $configFile -- --locked
      if ($LASTEXITCODE -ne 0) { throw "Сборка TEST $version не удалась." }
    } finally { Pop-Location }
    $bundle = Join-Path $Root "target\$Target\release\bundle\nsis"
    $setup = Get-ChildItem -LiteralPath $bundle -Filter "Little Alexey TEST_$($version)_x64-setup.exe" | Select-Object -First 1
    if (-not $setup) { throw "Не найден установщик TEST $version" }
    $copy = Join-Path $Work "Little-Alexey-TEST-$version-setup.exe"
    Copy-Item -LiteralPath $setup.FullName -Destination $copy
    Copy-Item -LiteralPath "$($setup.FullName).sig" -Destination "$copy.sig"
    $built[$version] = $copy
  }
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
  Remove-Item -LiteralPath $key -Force   # the throwaway private key is no longer needed
  Record "PASS" "UPDTEST-build" "TEST 0.9.0 и TEST 0.9.1 собраны (MSVC) и подписаны временным ключом"

  Copy-Item -LiteralPath $built["0.9.1"] -Destination (Join-Path $Serve "new-setup.exe")
  $latest = [ordered]@{
    version = "0.9.1"; notes = "Проверочное обновление (TEST)"; pub_date = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    platforms = [ordered]@{ "windows-x86_64" = [ordered]@{
      signature = (Get-Content -Raw -LiteralPath "$($built['0.9.1']).sig").Trim()
      url = "http://127.0.0.1:$Port/new-setup.exe" } }
  } | ConvertTo-Json -Depth 6
  Utf8NoBom (Join-Path $Serve "latest.json") $latest

  Step "Установка TEST 0.9.0 (без прав администратора)"
  Start-Process -FilePath $built["0.9.0"] -ArgumentList "/S" -Wait
  if (-not (Test-Path -LiteralPath $TestExe)) { throw "TEST 0.9.0 не установилась в $InstallDir" }
  $before = (Get-Item -LiteralPath $TestExe).VersionInfo.ProductVersion
  Record $(if ($before -like "0.9.0*") { "PASS" } else { "FAIL" }) "UPDTEST-install-old" "установлена TEST $before в $InstallDir"
  New-Item -ItemType Directory -Force -Path $TestData | Out-Null
  $marker = Join-Path $TestData "update-test-marker.txt"
  Utf8NoBom $marker "marker $(Get-Date -Format o)"

  Step "Локальный тестовый сервер http://127.0.0.1:$Port"
  $requests = Join-Path $Work "requests.log"
  $server = Start-Job -ArgumentList $Serve, $Port, $requests -ScriptBlock {
    param($folder, $port, $log)
    $listener = New-Object System.Net.Sockets.TcpListener ([Net.IPAddress]::Loopback, $port)
    $listener.Start()
    while ($true) {
      $client = $listener.AcceptTcpClient()
      try {
        $stream = $client.GetStream()
        $reader = New-Object IO.StreamReader($stream)
        $first = $reader.ReadLine()
        while (($line = $reader.ReadLine()) -ne $null -and $line -ne "") { }
        $path = ($first -split " ")[1].TrimStart("/")
        Add-Content -LiteralPath $log -Value $path
        $file = Join-Path $folder $path
        if ($path -and ($path -notmatch '[\\/]|\.\.') -and (Test-Path -LiteralPath $file -PathType Leaf)) {
          $body = [IO.File]::ReadAllBytes($file)
          $head = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 200 OK`r`nContent-Length: $($body.Length)`r`nConnection: close`r`n`r`n")
          $stream.Write($head, 0, $head.Length); $stream.Write($body, 0, $body.Length)
        } else {
          $head = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 404 Not Found`r`nContent-Length: 0`r`nConnection: close`r`n`r`n")
          $stream.Write($head, 0, $head.Length)
        }
        $stream.Flush()
      } finally { $client.Close() }
    }
  }
  Start-Sleep -Seconds 2

  Step "Обновление"
  Start-Process -FilePath $TestExe
  Write-Host "Открылась Little Alexey TEST. Через несколько секунд появится окно «Обновление Little Alexey»" -ForegroundColor Yellow
  Write-Host "с версией 0.9.1 — нажмите «Установить». (Окно подготовки компонентов TEST-версии можно не ждать.)" -ForegroundColor Yellow
  $deadline = (Get-Date).AddMinutes($WaitMinutes)
  $after = $before
  while ((Get-Date) -lt $deadline) {
    Start-Sleep -Seconds 3
    if (Test-Path -LiteralPath $TestExe) {
      try { $after = (Get-Item -LiteralPath $TestExe).VersionInfo.ProductVersion } catch { }
      if ($after -like "0.9.1*") { break }
    }
  }
  $log = if (Test-Path -LiteralPath $requests) { Get-Content -LiteralPath $requests } else { @() }
  Record $(if ($log -contains "latest.json") { "PASS" } else { "FAIL" }) "UPDTEST-detect" "приложение запросило latest.json: $(@($log | Where-Object { $_ -eq 'latest.json' }).Count) раз"
  Record $(if ($log -contains "new-setup.exe") { "PASS" } else { "FAIL" }) "UPDTEST-download" "пакет 0.9.1 скачан с тестового сервера"
  Record $(if ($after -like "0.9.1*") { "PASS" } else { "FAIL" }) "UPDTEST-installed" "версия программы после обновления: $after (подпись проверена приложением до запуска установщика)"
  Record $(if (Test-Path -LiteralPath $marker) { "PASS" } else { "FAIL" }) "UPDTEST-data-kept" "файл в папке данных TEST-версии сохранился"
  Record $(if (Test-Path -LiteralPath (Join-Path $TestData "EBWebView")) { "PASS" } else { "NOT TESTED" }) "UPDTEST-settings-kept" "папка WebView2 с настройками на месте"
  Start-Sleep -Seconds 5
  $running = Get-Process -Name "little-alexey-test" -ErrorAction SilentlyContinue
  Record $(if ($running) { "PASS" } else { "NOT TESTED" }) "UPDTEST-restarted" $(if ($running) { "программа снова запущена после обновления" } else { "программа не запущена — откройте её и посмотрите версию в «Проверить компоненты»" })
} catch {
  Record "FAIL" "UPDTEST-error" $_.Exception.Message
} finally {
  if ($server) { Stop-Job $server -ErrorAction SilentlyContinue; Remove-Job $server -Force -ErrorAction SilentlyContinue }
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
  if (Test-Path -LiteralPath (Join-Path $Work "throwaway.key")) { Remove-Item -LiteralPath (Join-Path $Work "throwaway.key") -Force }
  if (-not $KeepTestApp -and (Test-Path -LiteralPath (Join-Path $InstallDir "uninstall.exe"))) {
    Get-Process -Name "little-alexey-test" -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Process -FilePath (Join-Path $InstallDir "uninstall.exe") -ArgumentList "/S" -Wait
    Write-Host "TEST-версия удалена. Её данные остаются в $TestData (можно удалить вручную)."
  }
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Report) | Out-Null
  $header = @("Little Alexey — проверка обновления приложения (изолированная TEST-установка)",
              "Дата: $((Get-Date).ToString('yyyy-MM-dd HH:mm:ss')); $([Environment]::OSVersion.VersionString)", "")
  [IO.File]::WriteAllLines($Report, [string[]]($header + $results + @("", "Итого FAIL: $failed")), (New-Object Text.UTF8Encoding $true))
  Write-Host ""
  Write-Host "Отчёт: $Report"
}
exit $failed
