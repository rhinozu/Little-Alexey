<#
  Little Alexey 0.9.0 — один сценарий наведения порядка в проекте (заменяет cleanup-0.7.0, cleanup-0.8.0,
  cleanup-0.8.1 и прежний cleanup-0.9.0; их списки входят сюда). Ничего не удаляет: переносит в old\
  по категориям и версиям, сохраняя пути, и ведёт журнал old\CLEANUP_0.9.0_LOG.csv для восстановления.

      powershell -NoProfile -ExecutionPolicy Bypass -File scripts\cleanup-0.9.0.ps1 -WhatIf    (только показать)
      powershell -NoProfile -ExecutionPolicy Bypass -File scripts\cleanup-0.9.0.ps1            (перенести)
      powershell -NoProfile -ExecutionPolicy Bypass -File scripts\cleanup-0.9.0.ps1 -Restore   (вернуть всё по журналу)
      … -Restore -Category msvc-app-updates-0.9.0                                         (вернуть только одну категорию)

  Точный перечень (464 файлов и 7 папок, без шаблонов):
    old\resources\0.6.1\     7 текстур 0.6.1 из ui\assets\ui (нигде не используются)
    old\voice\0.8.0\         424 реакции Боба bob-001…bob-424.ogg и manifest.json (в 0.8.1 их заменили
                              8 утверждённых bob-line-01…08.ogg — они остаются на месте)
    old\icons\survival-v1\   14 иконок первой версии Survival (заменены <имя>-16/-32/-64.png)
    old\scripts\0.6-0.8\     сборка 0.6.0 с Offline (build-release.ps1), прежние сценарии очистки,
                              проверки 0.8.0/0.8.1 (их заменила «Проверить приложение»), настройки Offline-установщика
    old\builds\0.7.0\        2 промежуточные сборки 0.7.0 из backups\ (финальная лежит в dist\Release_0.7.0)
    old\reports\              отчёты 0.5.0, 0.6.0, 0.7.0, 0.7.x, 0.8.0 (актуальны 0.8.1 и 0.9.0)
    old\msvc-app-updates-0.9.0\  отложенные сборка MSVC и автообновление приложения: build-msvc.ps1,
                              test-update-local.ps1, sigcheck\, tests\updater\, UPDATES.md, .github\workflows\windows.yml
                              (вернуть для продолжения: -Restore -Category msvc-app-updates-0.9.0)
    old\temp\                 preview\ (снимок интерфейса 0.8.0, пересоздаётся tests\ui\build_preview.py),
                              Claude outputs\ (рабочие сравнения), 7 старых результатов tests\out\
  Остаются: исходники 0.9.0, ui\ (ресурсы Classic и Survival), design\ (Theme Builder, Redesign_Kit, исходники
  графики и звука), _alexey\, Yandex_Storage\, dist\Release_* (финальные установщики), backups\ (резервные копии),
  лицензии и THIRD-PARTY, действующие сценарии сборки и тестов.
  Отсутствующее пропускается; если в архиве уже есть то же имя, исходник остаётся на месте и это сообщается.
#>
param([switch]$WhatIf, [switch]$Restore, [string]$Category = "")
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$Old = Join-Path $Root "old"
$Log = Join-Path $Old "CLEANUP_0.9.0_LOG.csv"

function Size-Of($path) {
  if (Test-Path -LiteralPath $path -PathType Leaf) { return (Get-Item -LiteralPath $path).Length }
  $sum = 0
  Get-ChildItem -LiteralPath $path -Recurse -File -Force -ErrorAction SilentlyContinue | ForEach-Object { $sum += $_.Length }
  return $sum
}

if ($Restore) {
  if (-not (Test-Path -LiteralPath $Log)) { Write-Host "Нет журнала $Log — возвращать нечего."; exit 0 }
  $back = 0
  foreach ($row in Import-Csv -LiteralPath $Log -Encoding UTF8) {
    if ($Category -and $row.Category -ne $Category) { continue }
    $from = Join-Path $Old (Join-Path $row.Category $row.Path)
    $to = Join-Path $Root $row.Path
    if (-not (Test-Path -LiteralPath $from) -or (Test-Path -LiteralPath $to)) { continue }
    if ($WhatIf) { Write-Host "Будет возвращено: $($row.Path)"; continue }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $to) | Out-Null
    Move-Item -LiteralPath $from -Destination $to
    $back++
  }
  Write-Host "Возвращено: $back"
  exit 0
}

$plan = New-Object System.Collections.Generic.List[object]
function Add-Plan($category, $relative) { $plan.Add([pscustomobject]@{ Category = $category; Path = $relative }) }
foreach ($p in @(
    "ui\assets\ui\animations\talkinghead-side-bar.png",
    "ui\assets\ui\animations\talkinghead-text-sheen.png",
    "ui\assets\ui\controls\castbar-full-glow.png",
    "ui\assets\ui\controls\castbar-interrupted.png",
    "ui\assets\ui\controls\dialog-button-flash.png",
    "ui\assets\ui\controls\glow-purple.png",
    "ui\assets\ui\controls\glow-white.png"
)) { Add-Plan "resources\0.6.1" $p }
for ($i = 1; $i -le 424; $i++) { Add-Plan "voice\0.8.0" ("ui\assets\audio\survival\voice\bob-{0:D3}.ogg" -f $i) }
Add-Plan "voice\0.8.0" "ui\assets\audio\survival\voice\manifest.json"
foreach ($p in @(
    "ui\themes\survival\icons\audio.png",
    "ui\themes\survival\icons\copytext.png",
    "ui\themes\survival\icons\download.png",
    "ui\themes\survival\icons\folder.png",
    "ui\themes\survival\icons\instagram.png",
    "ui\themes\survival\icons\link.png",
    "ui\themes\survival\icons\pinterest.png",
    "ui\themes\survival\icons\playlist.png",
    "ui\themes\survival\icons\state-warning.png",
    "ui\themes\survival\icons\subtitles.png",
    "ui\themes\survival\icons\themes.png",
    "ui\themes\survival\icons\video.png",
    "ui\themes\survival\icons\vkvideo.png",
    "ui\themes\survival\icons\youtube.png"
)) { Add-Plan "icons\survival-v1" $p }
foreach ($p in @(
    "scripts\build-release.ps1",
    "scripts\cleanup-0.7.0.ps1",
    "scripts\cleanup-0.8.0.ps1",
    "scripts\cleanup-0.8.1.ps1",
    "scripts\cleanup-survival-icons-v1.ps1",
    "tests\check-0.8.0.ps1",
    "tests\check-0.8.1.ps1",
    "src-tauri\tauri.offline.conf.json",
    "src-tauri\windows\install-offline.nsh"
)) { Add-Plan "scripts\0.6-0.8" $p }
foreach ($p in @(
    "backups\Little-Alexey-0.7.0-x64-Online-setup.build1-7f79d0f3.exe",
    "backups\Little-Alexey-0.7.0-x64-Online-setup.build2-07ffb0b2.exe"
)) { Add-Plan "builds\0.7.0" $p }
foreach ($p in @(
    "reports\0.5.0",
    "reports\0.6.0",
    "reports\0.7.0",
    "reports\0.7.x",
    "reports\0.8.0"
)) { Add-Plan "reports" $p }
foreach ($p in @(
    "preview",
    "Claude outputs",
    "tests\out\live_20261217_000231.json",
    "tests\out\live_20261217_000730.json",
    "tests\out\live_20261217_043420.json",
    "tests\out\live_20261217_131351.json",
    "tests\out\live_20261217_135146.json",
    "tests\out\release_20261217_131213.json",
    "tests\out\release_20261217_135549.json"
)) { Add-Plan "temp" $p }

# Second pass (finish of 0.9.0): the postponed native MSVC build and self-update of the app, kept
# together for a later return. To use them again: scripts\cleanup-0.9.0.ps1 -Restore -Category
# msvc-app-updates-0.9.0 (the scripts
# find the project from their own folder, so they work only back in place).
foreach ($p in @(
    "scripts\build-msvc.ps1",
    "scripts\test-update-local.ps1",
    "scripts\sigcheck",
    "tests\updater",
    "reports\0.9.0\UPDATES.md",
    ".github\workflows\windows.yml"
)) { Add-Plan "msvc-app-updates-0.9.0" $p }

$moved = 0; $absent = 0; $kept = 0; [long]$bytes = 0
$done = New-Object System.Collections.Generic.List[object]
foreach ($item in $plan) {
  $source = Join-Path $Root $item.Path
  if (-not (Test-Path -LiteralPath $source)) { $absent++; continue }
  $destination = Join-Path $Old (Join-Path $item.Category $item.Path)
  if (Test-Path -LiteralPath $destination) { $kept++; Write-Host "Оставлено (в архиве уже есть): $($item.Path)"; continue }
  $size = Size-Of $source
  $bytes += $size
  $moved++
  if ($WhatIf) { Write-Host ("Будет перенесено: {0}  →  old\{1}  ({2:N0} КБ)" -f $item.Path, $item.Category, ($size / 1KB)); continue }
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
  Move-Item -LiteralPath $source -Destination $destination
  $done.Add([pscustomobject]@{ Category = $item.Category; Path = $item.Path; Bytes = $size; Moved = (Get-Date).ToString("s") })
}
if (-not $WhatIf -and $done.Count) {
  New-Item -ItemType Directory -Force -Path $Old | Out-Null
  $done | Export-Csv -LiteralPath $Log -NoTypeInformation -Encoding UTF8 -Append:(Test-Path -LiteralPath $Log)
}
$verb = if ($WhatIf) { "Будет перенесено" } else { "Перенесено" }
Write-Host ("{0}: {1} из {2}, {3:N1} МБ; не найдено: {4}; оставлено: {5}." -f $verb, $moved, $plan.Count, ($bytes / 1MB), $absent, $kept)
if (-not $WhatIf) { Write-Host "Журнал: $Log  (вернуть: scripts\cleanup-0.9.0.ps1 -Restore)" }
