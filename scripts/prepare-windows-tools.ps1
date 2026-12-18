$ErrorActionPreference = 'Stop'
# Little Alexey 0.6.0: prepares src-tauri/tools for the installer.
# The download tools (yt-dlp, FFmpeg/FFprobe, Deno, whisper.cpp) are no longer bundled: the app
# installs the pinned releases on first start and checks their SHA-256 (see THIRD-PARTY.txt).
# The installer only carries the Visual C++ runtime DLLs that whisper.cpp needs and the notice.
$Root = Split-Path -Parent $PSScriptRoot
$Tools = Join-Path $Root 'src-tauri/tools'
$Runtime = Join-Path $Tools 'runtime'

# Remove a full tool set left by 0.5.0 builds so it cannot slip into the new installer.
foreach ($Old in @('yt-dlp', 'deno', 'ffmpeg', 'whisper')) {
    $Path = Join-Path $Tools $Old
    if (Test-Path -LiteralPath $Path) { Remove-Item -LiteralPath $Path -Recurse -Force }
}
New-Item $Runtime -ItemType Directory -Force | Out-Null

$VsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$Vs = & $VsWhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$Vs) { throw 'Visual Studio C++ Build Tools were not found' }
$Redist = Get-ChildItem (Join-Path $Vs 'VC/Redist/MSVC') -Directory |
    Where-Object { $_.Name -match '^\d+\.\d+\.\d+(\.\d+)?$' } |
    Sort-Object { [version]$_.Name } -Descending |
    Select-Object -First 1
if (!$Redist) { throw 'The Visual C++ x64 redistributable files were not found' }
$X64 = Join-Path $Redist.FullName 'x64'
foreach ($Dll in @('msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll', 'vcomp140.dll')) {
    $Match = Get-ChildItem -LiteralPath $X64 -Recurse -File -Filter $Dll | Select-Object -First 1
    if (!$Match) { throw "Missing $Dll in the Visual C++ redistributable" }
    Copy-Item -LiteralPath $Match.FullName -Destination $Runtime
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'THIRD-PARTY.txt') -Destination $Tools
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'COPYING.GPLv3.txt') -Destination $Tools
Get-ChildItem -LiteralPath $Tools -Recurse -File | Select-Object FullName, Length
