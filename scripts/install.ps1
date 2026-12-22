# Builds Mellos Workstation in release mode and installs it for the current user:
# the programs side by side in one folder, plus the Explorer right-click entry.
# Run again to update. No administrator rights needed.
#
# An update redoes only what changed: the interface is rebuilt when its sources differ from
# the ones the last build was made from, and a program is replaced, and stopped for it, only
# when the built file differs from the installed one. The daemon holds the agent sessions, so
# an update that leaves the daemon as it is leaves every agent running. One that replaces it
# starts it again, and the daemon starts the units that were running.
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

# The desktop program embeds the built interface, so a rebuilt interface also rebuilds the
# program around it.
$desktop = "$repo\apps\desktop"
$inputs = @(Get-ChildItem -Recurse -File "$desktop\src") + @(
    'index.html', 'package.json', 'pnpm-lock.yaml', 'tsconfig.json', 'vite.config.ts' |
        ForEach-Object { Get-Item "$desktop\$_" })
$inputsHash = ($inputs | Sort-Object FullName | Get-FileHash -Algorithm SHA256 |
    ForEach-Object { "$($_.Hash) $($_.Path.Substring($desktop.Length))" }) -join "`n"
$builtFrom = "$desktop\dist\.built-from"
if (-not (Test-Path $builtFrom) -or (Get-Content -Raw $builtFrom) -ne $inputsHash) {
    Invoke-Step $desktop 'pnpm' @('install', '--frozen-lockfile')
    Invoke-Step $desktop 'pnpm' @('build')
    Set-Content -NoNewline -Path $builtFrom -Value $inputsHash
}
# custom-protocol embeds the built frontend; without it the app loads the dev server URL.
Invoke-Step "$repo\apps\desktop\src-tauri" 'cargo' @('build', '--release', '--features', 'tauri/custom-protocol')

$programs = @(
    "$repo\target\release\mellos.exe",
    "$repo\target\release\mellos-open.exe",
    "$repo\target\release\mellosd.exe",
    "$repo\apps\desktop\src-tauri\target\release\mellos-desktop.exe"
)

New-Item -ItemType Directory -Force $InstallDir | Out-Null
$changed = @($programs | Where-Object {
    $installed = Join-Path $InstallDir (Split-Path -Leaf $_)
    -not (Test-Path $installed) -or (Get-FileHash $installed).Hash -ne (Get-FileHash $_).Hash
})

# Windows refuses to overwrite a running program. The command-line program and the Explorer
# entry's opener run only for a moment at a time; the other two stay up and are stopped. Stopping the daemon ends its agent
# sessions; it is ended rather than asked to stop, because units it was asked to stop stay stopped.
$stopped = @($changed | ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_) } |
    Where-Object { $_ -notin 'mellos', 'mellos-open' } |
    ForEach-Object { Get-Process $_ -ErrorAction SilentlyContinue })
if ($stopped) {
    $stopped | Stop-Process -Force
    $stopped | Wait-Process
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

foreach ($program in $changed) {
    Wait-Replaceable (Join-Path $InstallDir (Split-Path -Leaf $program))
    Copy-Item -Force -Destination $InstallDir -Path $program
}

& "$InstallDir\mellos.exe" shell-install
if ($LASTEXITCODE -ne 0) { throw "shell-install failed with exit code $LASTEXITCODE" }

if ($stopped | Where-Object ProcessName -EQ 'mellosd') {
    & "$InstallDir\mellos.exe" daemon start
    if ($LASTEXITCODE -ne 0) { throw "daemon start failed with exit code $LASTEXITCODE" }
}

$names = ($changed | ForEach-Object { Split-Path -Leaf $_ }) -join ', '
Write-Host "Installed to $InstallDir. Replaced: $(if ($names) { $names } else { 'nothing, all were current' })"
