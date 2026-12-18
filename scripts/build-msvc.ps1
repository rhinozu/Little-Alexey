<#
  Little Alexey: native Windows x64 build (MSVC) and a ready release folder — one script.

      powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1 -CheckOnly        только проверить среду
      powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1 -InstallMissing   установить недостающее (winget)
      powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1 -NewKey           создать ключ обновлений (один раз)
      powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1                   собрать выпуск
      powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1 -PackageOnly      упаковать уже собранное
                                                                                     (без компиляции, с теми же проверками)

  What a build does, in order; it stops at the first failure:
    1. Checks the environment: Visual Studio Build Tools (C++ x64), Windows SDK, rustup with the
       x86_64-pc-windows-msvc target, Node.js (npx), WebView2 Runtime. Installs nothing unless
       -InstallMissing is given (then only from official sources through winget).
    2. Checks the project: one version in tauri.conf.json and both Cargo.toml, ui\ cleaned
       (scripts\cleanup-0.9.0.ps1), no private key inside the project.
    3. Prepares src-tauri\tools (VC++ runtime DLLs for whisper.cpp, notices), runs the engine tests.
    4. Builds little-alexey.exe (static C runtime) and the NSIS installer with the Tauri CLI. With the
       update key (%USERPROFILE%\.little-alexey\updater, made once with -NewKey) the update package is
       signed with the free Tauri signature and the public key and the update source go into the app.
    5. Verifies the result: x64 MSVC executable (no MinGW runtime), file version, installer size and
       contents (with 7-Zip if present), the signature against the public key, latest.json.
    6. Writes dist\Release_<version>-msvc\ — the installer, CHANGELOG.md, SHA256.txt, BUILD_INFO.txt,
       symbols\little-alexey.pdb — and publish\ with exactly the files for GitHub Releases
       (installer, .sig, latest.json, RELEASE_NOTES.md). Nothing is published: that stays a
       separate step (reports\0.9.0\UPDATES.md).
  The private key and its password never enter the project, the installer, the app or the logs.
#>
param(
  [switch]$CheckOnly,
  [switch]$InstallMissing,
  [switch]$NewKey,
  [switch]$NoSign,
  [string]$ReleasesRepo = "rhinozu/little-alexey-releases",
  [string]$NotesFile = "",
  [switch]$SkipTests,
  [switch]$PackageOnly
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Target = "x86_64-pc-windows-msvc"
$TauriCli = "@tauri-apps/cli@2.13.1"
$Root = Split-Path -Parent $PSScriptRoot
$KeyDir = Join-Path $env:USERPROFILE ".little-alexey\updater"
$KeyFile = Join-Path $KeyDir "little-alexey-updater.key"
# What a real private update key looks like (Tauri signer / minisign, rsign2 format): the header
# line "untrusted comment: rsign encrypted secret key" followed by the base64 key data, or all of it
# as one base64 string (how Tauri writes the .key file and how it goes into
# TAURI_SIGNING_PRIVATE_KEY). The patterns require the key data after the header, so a mere mention of
# the header (as in this script or in tests) is not taken for a key.
$SecretPatterns = @(
  'dW50cnVzdGVkIGNvbW1lbnQ6IHJzaWduIGVuY3J5cHRlZCBzZWNyZXQga2V5[A-Za-z0-9+/]{100,}',
  'untrusted comment: rsign encrypted secret key\r?\n[A-Za-z0-9+/]{100,}'
)
function Test-Secret([string]$text) {
  foreach ($pattern in $SecretPatterns) { if ([regex]::IsMatch($text, $pattern)) { return $true } }
  return $false
}

function Step($text) { Write-Host ""; Write-Host "== $text" -ForegroundColor Cyan }
function Fail($text) { Write-Host "ОШИБКА: $text" -ForegroundColor Red; exit 1 }
function Ok($text) { Write-Host "  OK  $text" -ForegroundColor Green }
function Sha($path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant() }
function Utf8NoBom($path, $text) { [IO.File]::WriteAllText($path, $text, (New-Object Text.UTF8Encoding $false)) }

# ---------- Update key (once) ----------
if ($NewKey) {
  Step "Ключ обновлений"
  if ((Test-Path -LiteralPath $KeyFile) -or (Test-Path -LiteralPath "$KeyFile.pub")) {
    Write-Host "Ключ уже есть: $KeyFile"
    Write-Host "Новый не создаётся: установленные копии принимают обновления только с этим ключом."
    exit 0
  }
  if (-not (Get-Command npx -ErrorAction SilentlyContinue)) { Fail "Нет Node.js (npx). Сначала: scripts\build-msvc.ps1 -InstallMissing" }
  New-Item -ItemType Directory -Force -Path $KeyDir | Out-Null
  Write-Host "Сейчас Tauri попросит пароль для ключа (дважды). Придумай надёжный и сохрани его в менеджере паролей."
  & npx --yes $TauriCli signer generate -w $KeyFile
  if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath "$KeyFile.pub")) { Fail "Ключ не создан." }
  # Only the current user may read the private key.
  & icacls $KeyFile /inheritance:r /grant:r "$($env:USERNAME):(R,W)" | Out-Null
  Write-Host ""
  Write-Host "Готово. Закрытый ключ: $KeyFile"
  Write-Host "Сделай резервную копию папки $KeyDir на флешку или в менеджер паролей."
  Write-Host "Никому не передавай ключ и пароль; без них установленные копии не получат обновлений."
  exit 0
}

# ---------- 1. Environment ----------
Step "1. Среда сборки"
$missing = New-Object System.Collections.Generic.List[string]
$winget = New-Object System.Collections.Generic.List[string]

$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$vs = $null
if (Test-Path -LiteralPath $vswhere) {
  $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if ($vs) { Ok "Visual Studio Build Tools (C++ x64): $vs" } else {
  $missing.Add("Visual Studio Build Tools с компонентом C++ (MSVC x64)")
  $winget.Add('winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"')
}

$sdk = $null
$kits = Get-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots" -ErrorAction SilentlyContinue
if ($kits -and $kits.PSObject.Properties["KitsRoot10"]) {
  $lib = Join-Path $kits.KitsRoot10 "Lib"
  if (Test-Path -LiteralPath $lib) {
    $sdk = Get-ChildItem -LiteralPath $lib -Directory | Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName "um\x64\kernel32.lib") } |
      Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
  }
}
if ($sdk) { Ok "Windows SDK $($sdk.Name)" } else {
  $missing.Add("Windows 10/11 SDK (ставится вместе с компонентом C++ Build Tools)")
  if ($vs) { $winget.Add('Откройте Visual Studio Installer → Изменить → отметьте «Windows 11 SDK»') }
}

$rustup = Get-Command rustup -ErrorAction SilentlyContinue
if ($rustup) {
  $targets = & rustup target list --installed
  if ($targets -contains $Target) { Ok ("Rust: " + (& rustc --version) + ", цель $Target") } else {
    $missing.Add("цель Rust $Target")
    $winget.Add("rustup target add $Target")
  }
} else {
  $missing.Add("Rust (rustup)")
  $winget.Add("winget install --id Rustlang.Rustup -e")
  $winget.Add("rustup target add $Target")
}

$node = Get-Command node -ErrorAction SilentlyContinue
if ($node -and (Get-Command npx -ErrorAction SilentlyContinue)) {
  $nodeVersion = (& node --version).TrimStart("v")
  if ([version]($nodeVersion -replace '-.*$', '') -ge [version]"18.0") { Ok "Node.js $nodeVersion" } else {
    $missing.Add("Node.js 18 или новее (сейчас $nodeVersion)")
    $winget.Add("winget upgrade --id OpenJS.NodeJS.LTS -e")
  }
} else {
  $missing.Add("Node.js LTS")
  $winget.Add("winget install --id OpenJS.NodeJS.LTS -e")
}

$webview = $null
foreach ($key in "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
                 "HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}") {
  $item = Get-ItemProperty -Path $key -ErrorAction SilentlyContinue
  if ($item -and $item.PSObject.Properties["pv"] -and $item.pv -ne "0.0.0.0") { $webview = $item.pv }
}
if ($webview) { Ok "WebView2 Runtime $webview" } else {
  $missing.Add("WebView2 Runtime (нужен только для запуска собранного приложения)")
  $winget.Add("winget install --id Microsoft.EdgeWebView2Runtime -e")
}

if ($missing.Count) {
  Write-Host ""
  Write-Host "Не хватает:" -ForegroundColor Yellow
  $missing | ForEach-Object { Write-Host "  - $_" }
  Write-Host "Команды из официальных источников:" -ForegroundColor Yellow
  $winget | ForEach-Object { Write-Host "  $_" }
  if ($InstallMissing) {
    if (-not (Get-Command winget -ErrorAction SilentlyContinue)) { Fail "Нет winget (App Installer из Microsoft Store). Установите перечисленное вручную." }
    foreach ($command in $winget) {
      if ($command -notmatch '^(winget|rustup) ') { Write-Host "Вручную: $command"; continue }
      Write-Host "> $command"
      & powershell -NoProfile -Command $command
    }
    Write-Host "Готово. Откройте новое окно PowerShell и запустите сценарий ещё раз."
    exit 0
  }
  if ($CheckOnly) { exit 1 }
  Fail "Среда не готова. Установите недостающее (или запустите с -InstallMissing) и повторите."
}
$signing = (-not $NoSign) -and (Test-Path -LiteralPath $KeyFile) -and (Test-Path -LiteralPath "$KeyFile.pub")
if ($signing) { Ok "Ключ обновлений: $KeyDir" } else { Write-Host "  --  Ключа обновлений нет или -NoSign: обновление приложения в этой сборке будет выключено (создать ключ: -NewKey)." -ForegroundColor Yellow }
if ($CheckOnly) { Write-Host ""; Write-Host "Среда готова к сборке."; exit 0 }

# ---------- 2. Project ----------
Step "2. Проект"
$conf = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "src-tauri\tauri.conf.json") | ConvertFrom-Json
$Version = $conf.version
foreach ($toml in "src-tauri\Cargo.toml", "src-tauri\engine\Cargo.toml") {
  $line = Select-String -LiteralPath (Join-Path $Root $toml) -Pattern '^version = "([^"]+)"' | Select-Object -First 1
  if (-not $line -or $line.Matches[0].Groups[1].Value -ne $Version) { Fail "Версия в $toml не совпадает с tauri.conf.json ($Version)." }
}
Ok "Версия $Version во всех файлах"
if (Test-Path -LiteralPath (Join-Path $Root "ui\assets\audio\survival\voice\bob-001.ogg")) {
  Fail "В ui\ остались неиспользуемые файлы (424 старые реплики и др.). Сначала: scripts\cleanup-0.9.0.ps1"
}
Ok "ui\ очищен от старых ресурсов"
# Secret files are recognised by what they are, not by a mention of "key" in a service file:
#  - name: a Tauri/minisign private key file (*.key), never its public half (*.key.pub);
#  - content: the private key itself, wherever it was pasted (Test-Secret: header plus key data,
#    plain or base64 — also inside .env, JSON or a script).
# (In 0.9.0 Get-ChildItem -LiteralPath -Include ignored the filter in Windows PowerShell 5.1 and
#  returned the first file of the folder, .gitignore.) target, node_modules, .git and old are skipped:
#  build output and the archive are not part of the sources; dist is checked again after the build.
function Find-SecretFiles([string]$folder) {
  $skip = @("target", "node_modules", ".git", "old")
  $found = New-Object System.Collections.Generic.List[string]
  $pending = New-Object System.Collections.Generic.Stack[string]
  $pending.Push($folder)
  while ($pending.Count) {
    $current = $pending.Pop()
    foreach ($dir in [IO.Directory]::GetDirectories($current)) {
      if ($skip -notcontains [IO.Path]::GetFileName($dir)) { $pending.Push($dir) }
    }
    foreach ($file in [IO.Directory]::GetFiles($current)) {
      $name = [IO.Path]::GetFileName($file)
      if ($name.EndsWith(".key", [StringComparison]::OrdinalIgnoreCase)) { $found.Add($file); continue }
      $info = New-Object IO.FileInfo $file
      if ($info.Length -eq 0 -or $info.Length -gt 2MB) { continue }   # text files only; media is larger
      $bytes = [IO.File]::ReadAllBytes($file)
      # ASCII/UTF-8 and UTF-16 (what Out-File writes in Windows PowerShell 5.1).
      if ((Test-Secret ([Text.Encoding]::ASCII.GetString($bytes))) -or (Test-Secret ([Text.Encoding]::Unicode.GetString($bytes)))) { $found.Add($file) }
    }
  }
  return ,$found
}
$leaked = Find-SecretFiles $Root
if ($leaked.Count) {
  $leaked | ForEach-Object { Write-Host "  закрытый ключ: $_" -ForegroundColor Red }
  Fail "В проекте лежит закрытый ключ (см. выше). Перенесите его в $KeyDir."
}
Ok "В проекте нет закрытых ключей (по имени *.key и по содержимому)"

$Out = Join-Path $Root "dist\Release_$Version-msvc"
$Publish = Join-Path $Out "publish"
$Installer = "Little-Alexey-$Version-x64-Online-setup.exe"
# What users see in the update window: reports\<version>\RELEASE_NOTES.md (short), else CHANGELOG.md.
$notesPath = if ($NotesFile) { $NotesFile } elseif (Test-Path -LiteralPath (Join-Path $Root "reports\$Version\RELEASE_NOTES.md")) { Join-Path $Root "reports\$Version\RELEASE_NOTES.md" } else { Join-Path $Root "reports\$Version\CHANGELOG.md" }
$changelog = Join-Path $Root "reports\$Version\CHANGELOG.md"
if (-not (Test-Path -LiteralPath $changelog)) { $changelog = $notesPath }
if (-not (Test-Path -LiteralPath $notesPath)) { Fail "Нет описания выпуска $notesPath (укажите -NotesFile)." }

$config = $null
try {
  if ($PackageOnly) {
    Step "3–4. Компиляция пропущена (-PackageOnly): проверяется и упаковывается уже собранное"
  }
  if ($signing -and -not $PackageOnly) {
    $pub = (Get-Content -Raw -LiteralPath "$KeyFile.pub").Trim()
    $endpoint = "https://github.com/$ReleasesRepo/releases/latest/download/latest.json"
    $config = Join-Path $env:TEMP "little-alexey-updater-$PID.json"
    $json = [ordered]@{
      bundle  = [ordered]@{ createUpdaterArtifacts = $true }
      plugins = [ordered]@{ updater = [ordered]@{ pubkey = $pub; endpoints = @($endpoint); windows = [ordered]@{ installMode = "passive" } } }
    } | ConvertTo-Json -Depth 6
    Utf8NoBom $config $json
    $secure = Read-Host "Пароль ключа обновлений" -AsSecureString
    $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
    [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
    $env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content -Raw -LiteralPath $KeyFile).Trim()
    Ok "Источник обновлений: $endpoint"
  }

  # ---------- 3. Tools and tests ----------
  if (-not $PackageOnly) {
  Step "3. src-tauri\tools и тесты"
  & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "prepare-windows-tools.ps1") | Out-Null
  if ($LASTEXITCODE -ne 0) { Fail "prepare-windows-tools.ps1 завершился с ошибкой." }
  Ok "VC++ runtime для whisper.cpp и уведомления"
  Push-Location $Root
  try {
    if (-not $SkipTests) {
      & cargo test --locked -p little-alexey-engine --target $Target
      if ($LASTEXITCODE -ne 0) { Fail "Тесты движка не прошли." }
      Ok "Тесты движка"
    }

    # ---------- 4. Build ----------
    Step "4. Сборка MSVC и установщик"
    $env:LITTLE_ALEXEY_BUILD = "$Version-msvc"
    $env:RUSTFLAGS = "-C target-feature=+crt-static"
    $arguments = @("--yes", $TauriCli, "build", "--ci", "--target", $Target)
    if ($config) { $arguments += @("--config", $config) }
    $arguments += @("--", "--locked")
    & npx @arguments
    if ($LASTEXITCODE -ne 0) { Fail "Сборка не удалась." }
  } finally {
    Pop-Location
  }
  }
} finally {
  if ($config -and (Test-Path -LiteralPath $config)) { Remove-Item -LiteralPath $config -Force }
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
  Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
}

# ---------- 5. Verify ----------
Step "5. Проверка результата"
$release = Join-Path $Root "target\$Target\release"
$exe = Join-Path $release "little-alexey.exe"
$bundle = Join-Path $release "bundle\nsis"
foreach ($need in $exe, $bundle) { if (-not (Test-Path -LiteralPath $need)) { Fail "Нет результата сборки: $need" } }
$built = @(Get-ChildItem -LiteralPath $bundle -File -Filter "*_$($Version)_x64-setup.exe" -ErrorAction SilentlyContinue)
if ($built.Count -ne 1) { Fail "В $bundle ожидался один установщик версии $Version, найдено: $($built.Count)" }
$built = $built[0]
Ok "Установщик: $($built.FullName)"
# The installer must come from this exe: built after it (the bundler packs the exe it just linked).
if ($built.LastWriteTimeUtc -lt (Get-Item -LiteralPath $exe).LastWriteTimeUtc) { Fail "Установщик старше little-alexey.exe — он собран из другой сборки. Запустите полную сборку." }
$bytes = [IO.File]::ReadAllBytes($exe)
$pe = [BitConverter]::ToInt32($bytes, 0x3C)
if ([BitConverter]::ToUInt16($bytes, $pe + 4) -ne 0x8664) { Fail "little-alexey.exe — не x64." }
$text = [Text.Encoding]::ASCII.GetString($bytes)
foreach ($gnu in "libgcc_s_seh", "libwinpthread") {
  if ($text.IndexOf($gnu, [StringComparison]::OrdinalIgnoreCase) -ge 0) { Fail "В little-alexey.exe найдены следы MinGW ($gnu): это не MSVC-сборка." }
}
# The MSVC linker writes a CodeView record (RSDS) that names the .pdb; GNU ld does not.
if (-not ($text.Contains("RSDS") -and $text.Contains(".pdb"))) { Fail "В little-alexey.exe нет записи отладки MSVC (RSDS/.pdb): это не MSVC-сборка." }
Ok "x64, компоновщик MSVC (запись RSDS, без библиотек MinGW)"
$fileVersion = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
if (-not $fileVersion -or -not $fileVersion.StartsWith($Version)) { Fail "Версия файла little-alexey.exe: $fileVersion, ожидалась $Version." }
Ok "Версия little-alexey.exe: $fileVersion"
if ($text.Contains("com.rhinozu.littlealexey.test")) { Fail "В exe идентификатор TEST-сборки." }
if (Test-Secret $text) { Fail "В exe найден закрытый ключ." }
Ok "Идентификатор com.rhinozu.littlealexey, закрытого ключа нет"
if ($signing) {
  $pub = (Get-Content -Raw -LiteralPath "$KeyFile.pub").Trim()
  $endpoint = "https://github.com/$ReleasesRepo/releases/latest/download/latest.json"
  if (-not $text.Contains($pub)) { Fail "В little-alexey.exe нет открытого ключа обновлений из $KeyDir — сборка сделана без ключа или с другим ключом." }
  if (-not $text.Contains($endpoint)) { Fail "В little-alexey.exe нет адреса обновлений $endpoint." }
  Ok "В приложении открытый ключ обновлений и адрес $endpoint"
  $sigFile = "$($built.FullName).sig"
  if (-not (Test-Path -LiteralPath $sigFile)) { Fail "Нет подписи обновления $sigFile" }
  if ((Get-Item -LiteralPath $sigFile).LastWriteTimeUtc -lt $built.LastWriteTimeUtc) { Fail "Подпись старше установщика: она относится к другой сборке." }
  # The same verification the installed app performs before installing (minisign, Ed25519).
  # Built once (seconds); run directly: no stderr redirection, which Windows PowerShell 5.1 would turn
  # into a terminating error under $ErrorActionPreference = "Stop".
  & cargo build --quiet --release --locked --manifest-path (Join-Path $PSScriptRoot "sigcheck\Cargo.toml")
  $checker = Join-Path $PSScriptRoot "sigcheck\target\release\little-alexey-sigcheck.exe"
  if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $checker)) { Fail "Не удалось собрать проверку подписи (scripts\sigcheck)." }
  $verdict = & $checker $built.FullName $sigFile "$KeyFile.pub" | Out-String
  if ($LASTEXITCODE -ne 0 -or $verdict.Trim() -ne "VALID") { Fail "Подпись обновления не прошла проверку: $($verdict.Trim())" }
  Ok "Подпись обновления проверена открытым ключом (как в приложении)"
}
$size = (Get-Item -LiteralPath $built.FullName).Length
if ($size -lt 8MB -or $size -gt 40MB) { Fail ("Размер установщика {0:N1} МБ вне ожидаемых 8–40 МБ." -f ($size / 1MB)) }
Ok ("Установщик {0:N2} МиБ" -f ($size / 1MB))
$sevenZip = $null
$found7z = Get-Command 7z -ErrorAction SilentlyContinue
if ($found7z) { $sevenZip = $found7z.Source } elseif (Test-Path -LiteralPath "$env:ProgramFiles\7-Zip\7z.exe") { $sevenZip = "$env:ProgramFiles\7-Zip\7z.exe" }
if ($sevenZip) {
  $listing = & $sevenZip l $built.FullName | Out-String
  foreach ($need in "little-alexey.exe", "tools\THIRD-PARTY.txt", "tools\runtime\vcruntime140.dll", "little_alexey_pinterest.py") {
    if ($listing.IndexOf($need, [StringComparison]::OrdinalIgnoreCase) -lt 0) { Fail "В установщике нет $need" }
  }
  foreach ($forbidden in "ffmpeg.exe", "ffprobe.exe", "yt-dlp.exe", "deno.exe", "whisper-cli.exe", "ggml-base.bin", ".pdb", ".key") {
    if ($listing.IndexOf($forbidden, [StringComparison]::OrdinalIgnoreCase) -ge 0) { Fail "В установщик попал $forbidden" }
  }
  Ok "Состав установщика (7-Zip): нужное на месте, скачиваемых компонентов и отладочных файлов нет"
} else {
  Write-Host "  --  7-Zip не найден: состав установщика не просмотрен (необязательно)." -ForegroundColor Yellow
}

# ---------- 6. Release folder ----------
Step "6. Папка выпуска"
if (Test-Path -LiteralPath $Out) {
  $previous = "$Out.previous-" + (Get-Date -Format "yyyyMMdd-HHmmss")
  Move-Item -LiteralPath $Out -Destination $previous
  Write-Host "Прежняя папка сохранена: $previous"
}
New-Item -ItemType Directory -Force -Path $Out, $Publish, (Join-Path $Out "symbols") | Out-Null
$setup = Join-Path $Out $Installer
Copy-Item -LiteralPath $built.FullName -Destination $setup
Copy-Item -LiteralPath $changelog -Destination (Join-Path $Out "CHANGELOG.md")
$pdb = Join-Path $release "little_alexey.pdb"
if (-not (Test-Path -LiteralPath $pdb)) { $pdb = Join-Path $release "little-alexey.pdb" }
if (Test-Path -LiteralPath $pdb) { Copy-Item -LiteralPath $pdb -Destination (Join-Path $Out "symbols") }
$sums = New-Object System.Collections.Generic.List[string]
$sums.Add("$(Sha $setup)  $Installer")

$notes = (Get-Content -Raw -Encoding UTF8 -LiteralPath $notesPath).Trim()
Copy-Item -LiteralPath $setup -Destination (Join-Path $Publish $Installer)
Utf8NoBom (Join-Path $Publish "RELEASE_NOTES.md") $notes
if ($signing) {
  $sig = "$($built.FullName).sig"
  if (-not (Test-Path -LiteralPath $sig)) { Fail "Нет подписи обновления $sig" }
  $signature = (Get-Content -Raw -LiteralPath $sig).Trim()
  Copy-Item -LiteralPath $sig -Destination "$setup.sig"
  Copy-Item -LiteralPath $sig -Destination (Join-Path $Publish "$Installer.sig")
  # The files that will be uploaded are checked again, exactly as the app will check them.
  $verdict = & $checker (Join-Path $Publish $Installer) (Join-Path $Publish "$Installer.sig") "$KeyFile.pub" | Out-String
  if ($LASTEXITCODE -ne 0 -or $verdict.Trim() -ne "VALID") { Fail "Подпись в publish\ не прошла проверку: $($verdict.Trim())" }
  Ok "publish\: установщик и подпись совпадают, подпись верна"
  $latest = [ordered]@{
    version   = $Version
    notes     = $notes
    pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    platforms = [ordered]@{
      "windows-x86_64" = [ordered]@{
        signature = $signature
        url       = "https://github.com/$ReleasesRepo/releases/download/v$Version/$Installer"
      }
    }
  } | ConvertTo-Json -Depth 6
  Utf8NoBom (Join-Path $Out "latest.json") $latest
  Copy-Item -LiteralPath (Join-Path $Out "latest.json") -Destination (Join-Path $Publish "latest.json")
  $check = Get-Content -Raw -Encoding UTF8 (Join-Path $Publish "latest.json") | ConvertFrom-Json
  if ($check.version -ne $Version -or -not $check.platforms."windows-x86_64".url.EndsWith("/v$Version/$Installer") -or $check.platforms."windows-x86_64".signature -ne $signature) {
    Fail "latest.json не совпадает с версией, именем установщика или подписью."
  }
  Ok "latest.json: версия $Version, файл $Installer, подпись совпадает"
  $sums.Add("$(Sha "$setup.sig")  $Installer.sig")
}
[IO.File]::WriteAllLines((Join-Path $Out "SHA256.txt"), $sums)
Copy-Item -LiteralPath (Join-Path $Out "SHA256.txt") -Destination (Join-Path $Publish "SHA256.txt")
if ((Sha (Join-Path $Publish $Installer)) -ne (Sha $setup)) { Fail "Копия установщика в publish\ отличается." }
foreach ($file in Get-ChildItem -LiteralPath $Out -Recurse -File | Where-Object { $_.Extension -ne ".pdb" }) {
  $content = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file.FullName))
  if (Test-Secret $content) { Fail "В папке выпуска найден закрытый ключ: $($file.FullName)" }
}
Utf8NoBom (Join-Path $Out "BUILD_INFO.txt") (@(
  "Little Alexey $Version — MSVC ($Target)",
  "Собрано: $((Get-Date).ToString('yyyy-MM-dd HH:mm:ss')) на $([Environment]::OSVersion.VersionString)",
  "Rust: $(& rustc --version); Node.js: $(& node --version); Tauri CLI: $TauriCli",
  "Visual Studio: $vs; Windows SDK: $($sdk.Name)",
  "Обновление приложения: " + $(if ($signing) { "включено, источник https://github.com/$ReleasesRepo" } else { "выключено (нет ключа)" })
) -join "`r`n")
Write-Host ""
Get-ChildItem -LiteralPath $Out -Recurse -File | Select-Object @{n = "Файл"; e = { $_.FullName.Substring($Out.Length + 1) } }, Length | Format-Table -AutoSize
Write-Host "Готово: $setup"
Write-Host "Для публикации — содержимое $Publish (шаги: reports\0.9.0\UPDATES.md). Сам сценарий ничего не публикует."
