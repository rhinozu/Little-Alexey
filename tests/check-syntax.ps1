<#
  Little Alexey: syntax check of the PowerShell scripts with the real PowerShell parser
  (System.Management.Automation.Language.Parser.ParseFile). Works in Windows PowerShell 5.1 and PowerShell 7.

      powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\check-syntax.ps1
      powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\check-syntax.ps1 -RunLive

  Checks every file for parser errors (with line and column), for more than one UTF-8 BOM and for
  non-ASCII text without a BOM (Windows PowerShell 5.1 would read such a file in the ANSI code page).
  Report: reports\0.9.0\Syntax_Check.txt. Exit code 0 only when no file has a problem.
  -RunLive: when everything is clean, runs tests\run-tests.ps1 -Mode Live -Download and returns its exit code.
#>
param(
  [string[]]$Path = @(),
  [switch]$RunLive
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Path.Count) {
  $Path = @(
    (Join-Path $PSScriptRoot "run-tests.ps1"),
    (Join-Path $PSScriptRoot "check-syntax.ps1"),
    (Join-Path $PSScriptRoot "perf\measure-audio.ps1"),
    (Join-Path $root "scripts\prepare-windows-tools.ps1"),
    (Join-Path $root "scripts\cleanup-0.9.0.ps1")
  )
}
$reportDir = Join-Path $root "reports\0.9.0"
New-Item -ItemType Directory -Force -Path $reportDir | Out-Null
$report = Join-Path $reportDir "Syntax_Check.txt"
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("Little Alexey: проверка синтаксиса PowerShell (Parser.ParseFile)")
$lines.Add("Дата: $((Get-Date).ToString('yyyy-MM-dd HH:mm:ss')); PowerShell $($PSVersionTable.PSVersion) ($($PSVersionTable.PSEdition)); $([Environment]::OSVersion.VersionString)")
$lines.Add("")
$problems = 0

foreach ($file in $Path) {
  if (-not (Test-Path -LiteralPath $file)) { $lines.Add("НЕТ ФАЙЛА  $file"); $problems++; continue }
  $full = (Resolve-Path -LiteralPath $file).ProviderPath
  $bytes = [IO.File]::ReadAllBytes($full)
  $boms = 0
  while ($bytes.Length -ge 3 * ($boms + 1) -and $bytes[3 * $boms] -eq 0xEF -and $bytes[3 * $boms + 1] -eq 0xBB -and $bytes[3 * $boms + 2] -eq 0xBF) { $boms++ }
  $nonAscii = @($bytes | Where-Object { $_ -gt 127 }).Count -gt 0
  $tokens = $null
  $errors = $null
  [void][System.Management.Automation.Language.Parser]::ParseFile($full, [ref]$tokens, [ref]$errors)
  $fileProblems = @()
  if ($boms -gt 1) { $fileProblems += "кодировка: $boms метки BOM подряд (должна быть одна) — PowerShell не распознает начало скрипта" }
  if ($boms -eq 0 -and $nonAscii) { $fileProblems += "кодировка: есть не-ASCII символы, но нет BOM — Windows PowerShell 5.1 прочитает файл в кодировке ANSI" }
  $source = [IO.File]::ReadAllLines($full)
  foreach ($e in @($errors)) {
    $n = $e.Extent.StartLineNumber
    $text = if ($n -ge 1 -and $n -le $source.Length) { $source[$n - 1].Trim() } else { "" }
    $fileProblems += ("строка {0}, столбец {1}: {2} — {3} | {4}" -f $n, $e.Extent.StartColumnNumber, $e.ErrorId, $e.Message, $text)
  }
  if ($fileProblems.Count) {
    $problems += $fileProblems.Count
    $lines.Add("ОШИБКИ    $full  ($($fileProblems.Count))")
    foreach ($p in $fileProblems) { $lines.Add("          $p") }
  } else {
    $lines.Add("OK        $full  (BOM: $boms, токенов: $(@($tokens).Count))")
  }
}
$lines.Add("")
$lines.Add("Итого проблем: $problems")
[IO.File]::WriteAllText($report, ($lines -join "`r`n") + "`r`n", (New-Object System.Text.UTF8Encoding($true)))
foreach ($l in $lines) {
  if ($l.StartsWith("OK")) { Write-Host $l -ForegroundColor Green }
  elseif ($l.StartsWith("ОШИБКИ") -or $l.StartsWith("НЕТ") -or $l.StartsWith("          ")) { Write-Host $l -ForegroundColor Red }
  else { Write-Host $l }
}
Write-Host "Отчёт: $report"
if ($problems) {
  if ($RunLive) { Write-Host "Live -Download не запускается: сначала исправьте ошибки синтаксиса." -ForegroundColor Red }
  exit 1
}
if ($RunLive) {
  Write-Host ""
  Write-Host "Синтаксис в порядке, запускаю tests\run-tests.ps1 -Mode Live -Download" -ForegroundColor Cyan
  & (Join-Path $PSScriptRoot "run-tests.ps1") -Mode Live -Download
  exit $LASTEXITCODE
}
exit 0
