# Builds Mellos Workstation in release mode and installs it for the current user:
# the three programs side by side in one folder, plus the Explorer right-click entry.
# Run again to update. No administrator rights needed.
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\Mellos Workstation')
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

function Invoke-Step([string]$Dir, [string]$Exe, [string[]]$Arguments) {
    Push-Location $Dir
    try {
        & $Exe @Arguments
        if ($LASTEXITCODE -ne 0) { throw "$Exe $Arguments failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

Invoke-Step $repo 'cargo' @('build', '--release', '-p', 'mellos-cli', '-p', 'mellos-daemon')
Invoke-Step "$repo\apps\desktop" 'pnpm' @('install', '--frozen-lockfile')
Invoke-Step "$repo\apps\desktop" 'pnpm' @('build')
# custom-protocol embeds the built frontend; without it the app loads the dev server URL.
Invoke-Step "$repo\apps\desktop\src-tauri" 'cargo' @('build', '--release', '--features', 'tauri/custom-protocol')

# Windows refuses to overwrite a running program. Stopping the daemon ends its agent sessions.
$running = Get-Process mellosd, mellos-desktop -ErrorAction SilentlyContinue
if ($running) {
    $running | Stop-Process -Force
    $running | Wait-Process
}

New-Item -ItemType Directory -Force $InstallDir | Out-Null
Copy-Item -Force -Destination $InstallDir -Path @(
    "$repo\target\release\mellos.exe",
    "$repo\target\release\mellosd.exe",
    "$repo\apps\desktop\src-tauri\target\release\mellos-desktop.exe"
)

& "$InstallDir\mellos.exe" shell-install
if ($LASTEXITCODE -ne 0) { throw "shell-install failed with exit code $LASTEXITCODE" }

Write-Host "Installed to $InstallDir"
