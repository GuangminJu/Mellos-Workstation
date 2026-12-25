# Builds Mellos Workstation in release mode and installs it for the current user:
# the programs side by side in one folder, plus the Explorer right-click entry and the
# "practice" folder: the Mellos Coding cases and the Mellos Mapping server the units build
# software with, at the commits this repository pins as submodules.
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

function Get-InputsHash([string]$Root, [System.IO.FileInfo[]]$Files, [string]$Extra = '') {
    $lines = @($Files | Sort-Object FullName | Get-FileHash -Algorithm SHA256 |
        ForEach-Object { "$($_.Hash) $($_.Path.Substring($Root.Length))" })
    if ($Extra) { $lines += $Extra }
    return ($lines -join "`n")
}

Invoke-Step $repo 'git' @('submodule', 'update', '--init', '--depth', '1')

# Skip relinking mellosd / mellos CLI when Rust crate inputs and their latest commit are unchanged,
# because MSVC embeds fresh PE timestamps on every relink and would falsely trigger a daemon restart.
$rustInputs = @(Get-ChildItem -Recurse -File "$repo\crates") + @(
    'Cargo.toml', 'Cargo.lock' | ForEach-Object { Get-Item "$repo\$_" })
$rustCommit = (& git -C $repo log -1 --format=%H -- crates Cargo.toml Cargo.lock 2>$null | Out-String).Trim()
$rustInputsHash = Get-InputsHash $repo $rustInputs "commit=$rustCommit"
$rustBuiltFrom = "$repo\target\release\.rust-built-from"
$rustOutputs = @(
    "$repo\target\release\mellos.exe",
    "$repo\target\release\mellos-open.exe",
    "$repo\target\release\mellosd.exe"
)
$rustMissing = @($rustOutputs | Where-Object { -not (Test-Path $_) }).Count -gt 0
if ($rustMissing -or -not (Test-Path $rustBuiltFrom) -or (Get-Content -Raw $rustBuiltFrom) -ne $rustInputsHash) {
    Invoke-Step $repo 'cargo' @('build', '--release', '-p', 'mellos-cli', '-p', 'mellos-daemon')
    Set-Content -NoNewline -Path $rustBuiltFrom -Value $rustInputsHash
}

# The desktop program embeds the built interface, so a rebuilt interface also rebuilds the
# program around it.
$desktop = "$repo\apps\desktop"
$inputs = @(Get-ChildItem -Recurse -File "$desktop\src") + @(
    'index.html', 'package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml', 'tsconfig.json', 'vite.config.ts' |
        ForEach-Object { Get-Item "$desktop\$_" })
$inputsHash = Get-InputsHash $desktop $inputs
$builtFrom = "$desktop\dist\.built-from"
if (-not (Test-Path $builtFrom) -or (Get-Content -Raw $builtFrom) -ne $inputsHash) {
    Invoke-Step $desktop 'pnpm' @('install', '--frozen-lockfile')
    Invoke-Step $desktop 'pnpm' @('build')
    Set-Content -NoNewline -Path $builtFrom -Value $inputsHash
}
# custom-protocol embeds the built frontend; without it the app loads the dev server URL.
$tauriDir = "$repo\apps\desktop\src-tauri"
$tauriInputs = @(Get-ChildItem -Recurse -File "$tauriDir\src") +
    @(Get-ChildItem -Recurse -File "$tauriDir\capabilities") +
    @(Get-ChildItem -Recurse -File "$tauriDir\icons") + @(
    'Cargo.toml', 'Cargo.lock', 'tauri.conf.json', 'build.rs' |
        ForEach-Object { Get-Item "$tauriDir\$_" }) + @(Get-ChildItem -Recurse -File "$repo\crates\mellos-core")
$desktopInputsHash = Get-InputsHash $repo $tauriInputs "frontend=$inputsHash"
$desktopBuiltFrom = "$tauriDir\target\release\.desktop-built-from"
$desktopExe = "$tauriDir\target\release\mellos-desktop.exe"
if (-not (Test-Path $desktopExe) -or -not (Test-Path $desktopBuiltFrom) -or (Get-Content -Raw $desktopBuiltFrom) -ne $desktopInputsHash) {
    Invoke-Step $tauriDir 'cargo' @('build', '--release', '--features', 'tauri/custom-protocol')
    Set-Content -NoNewline -Path $desktopBuiltFrom -Value $desktopInputsHash
}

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
$stopped = @()
$stoppedNames = @()
foreach ($program in $changed) {
    $name = [IO.Path]::GetFileNameWithoutExtension($program)
    if ($name -in 'mellos', 'mellos-open') { continue }
    $procs = @(Get-Process -Name $name -ErrorAction SilentlyContinue)
    if ($procs) {
        # Record names before stopping: .NET clears ProcessName once a process exits and
        # PowerShell swallows the resulting InvalidOperationException as $null.
        $stoppedNames += $name
        $stopped += $procs
    }
}
if ($stopped) {
    $stopped | Stop-Process -Force -ErrorAction SilentlyContinue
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

# Prepared beside the installed one and then swapped in, so a folder that is there is complete.
$practice = Join-Path $InstallDir 'practice'
$prepared = "$practice.new"
if (Test-Path $prepared) { Remove-Item -Recurse -Force $prepared }
New-Item -ItemType Directory "$prepared\mapping" | Out-Null
Copy-Item -Recurse "$repo\practice\mellos-mapping\dist" "$prepared\mapping\dist"
Copy-Item "$repo\practice\mellos-mapping\package.json" "$prepared\mapping"
Invoke-Step $repo 'node' @('scripts/bundle-cases.mjs', "$prepared\coding")
$replaced = "$practice.old"
if (Test-Path $replaced) { Remove-Item -Recurse -Force $replaced }
if (Test-Path $practice) { Move-Item $practice $replaced }
Move-Item $prepared $practice
if (Test-Path $replaced) { Remove-Item -Recurse -Force $replaced }

& "$InstallDir\mellos.exe" shell-install
if ($LASTEXITCODE -ne 0) { throw "shell-install failed with exit code $LASTEXITCODE" }

if ('mellosd' -in $stoppedNames) {
    & "$InstallDir\mellos.exe" daemon start
    if ($LASTEXITCODE -ne 0) { throw "daemon start failed with exit code $LASTEXITCODE" }
}

if ('mellos-desktop' -in $stoppedNames) {
    Start-Process (Join-Path $InstallDir 'mellos-desktop.exe') -ArgumentList '--restore'
}

$names = ($changed | ForEach-Object { Split-Path -Leaf $_ }) -join ', '
Write-Host "Installed to $InstallDir. Replaced: $(if ($names) { $names } else { 'nothing, all were current' })"
