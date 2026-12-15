$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$mingw = "C:\Users\Terence\AppData\Local\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin"
if (Test-Path $mingw) {
  $env:Path = "$mingw;$env:USERPROFILE\.cargo\bin;" + $env:Path
} else {
  $env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path
}

Write-Host "==> Building Tappy release..."
npm run tauri build
if ($LASTEXITCODE -ne 0) { throw "tauri build failed" }

$makensis = @(
  "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
  "$env:ProgramFiles\NSIS\makensis.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1

if (-not $makensis) {
  throw "makensis.exe not found. Install NSIS first: winget install NSIS.NSIS"
}

New-Item -ItemType Directory -Force -Path (Join-Path $root "dist-installer") | Out-Null

Write-Host "==> Packaging NSIS installer..."
& $makensis "/V2" (Join-Path $root "installer\tappy.nsi")
if ($LASTEXITCODE -ne 0) { throw "makensis failed" }

$setup = Get-ChildItem (Join-Path $root "dist-installer\Tappy_*_x64-setup.exe") | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Write-Host "==> Done: $($setup.FullName)"
Write-Host ("    Size: {0:N1} MB" -f ($setup.Length / 1MB))
