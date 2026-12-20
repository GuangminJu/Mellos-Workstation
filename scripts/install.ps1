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

$programs = @(
    "$repo\target\release\mellos.exe",
    "$repo\target\release\mellosd.exe",
    "$repo\apps\desktop\src-tauri\target\release\mellos-desktop.exe"
)

# Windows refuses to overwrite a running program. Stopping the daemon ends its agent sessions.
$running = Get-Process mellosd, mellos-desktop -ErrorAction SilentlyContinue
if ($running) {
    $running | Stop-Process -Force
    $running | Wait-Process
}

# Windows keeps a program's file locked for a moment after its process has exited (measured:
# 2 to 30 ms), so the end of the process does not yet mean the file can be replaced.
function Wait-Replaceable([string]$Path) {
    if (-not (Test-Path $Path)) { return }
    $waited = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        try {
            [IO.File]::Open($Path, 'Open', 'ReadWrite', 'None').Close()
            return
        } catch [IO.IOException] {
            if ($waited.Elapsed.TotalSeconds -ge 10) { throw "$Path is still in use: $_" }
            Start-Sleep -Milliseconds 20
        }
    }
}

New-Item -ItemType Directory -Force $InstallDir | Out-Null
foreach ($program in $programs) {
    Wait-Replaceable (Join-Path $InstallDir (Split-Path -Leaf $program))
}
Copy-Item -Force -Destination $InstallDir -Path $programs

& "$InstallDir\mellos.exe" shell-install
if ($LASTEXITCODE -ne 0) { throw "shell-install failed with exit code $LASTEXITCODE" }

Write-Host "Installed to $InstallDir"
