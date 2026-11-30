# J.A.R.V.I.S. Stream Deck plugin duplicate cleanup script
#
# Symptom: all keys show "?" and "Plugin not found".
# Cause: the same plugin UUID exists in two folders.
#   - %APPDATA%\Elgato\StreamDeck\Plugins\com.jarvis.control.sdPlugin      (keep)
#   - C:\Program Files\Elgato\StreamDeck\Plugins\com.jarvis.control.sdPlugin (remove)
#
# Usage: run fix-duplicate-plugin.cmd (UAC prompt appears).
#         The script re-launches itself elevated via UAC.

$ErrorActionPreference = 'Stop'
$pluginFolderName = 'com.jarvis.control.sdPlugin'

# --- Re-launch elevated when not administrator ---
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

if (-not $isAdmin) {
    $argList = @(
        '-NoProfile'
        '-ExecutionPolicy', 'Bypass'
        '-File', "`"$PSCommandPath`""
    ) -join ' '
    Start-Process -FilePath 'powershell.exe' -ArgumentList $argList -Verb RunAs
    return
}

# --- 1) Remove the duplicate copy under Program Files ---
$duplicate = Join-Path $env:ProgramFiles "Elgato\StreamDeck\Plugins\$pluginFolderName"
if (Test-Path -LiteralPath $duplicate) {
    Remove-Item -LiteralPath $duplicate -Recurse -Force
    Write-Host "Removed: $duplicate"
}
else {
    Write-Host "Duplicate not found: $duplicate"
}

# --- 2) Copy the workspace plugin into AppData when missing ---
$target = Join-Path $env:APPDATA "Elgato\StreamDeck\Plugins\$pluginFolderName"
if (-not (Test-Path -LiteralPath $target)) {
    $source = Join-Path $PSScriptRoot $pluginFolderName
    if (Test-Path -LiteralPath $source) {
        New-Item -ItemType Directory -Path (Split-Path $target) -Force | Out-Null
        Copy-Item -LiteralPath $source -Destination $target -Recurse -Force
        Write-Host "Copied: $source -> $target"
    }
    else {
        Write-Warning "Plugin missing in AppData and in source: $target"
    }
}
else {
    Write-Host "AppData plugin present: $target"
}

# --- 3) Restart Stream Deck to rescan plugins ---
Get-Process StreamDeck -ErrorAction SilentlyContinue | Stop-Process -Force
$exe = Join-Path $env:ProgramFiles 'Elgato\StreamDeck\StreamDeck.exe'
if (Test-Path -LiteralPath $exe) {
    Start-Process $exe
    Write-Host 'Stream Deck restarted.'
}

Write-Host 'Done. The keys should recover in a few seconds.'; Read-Host 'Press Enter to close'
