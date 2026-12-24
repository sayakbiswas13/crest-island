# Gives crest-island.exe its package identity for the current user, so that
# Windows delivers notification change events to it. No admin, no certificate:
# a loose manifest registration, which needs Developer Mode to be on.
# Undo with:  .\register.ps1 -Remove
param([string]$ExeDir = "", [switch]$Remove)
if (-not $ExeDir) {
    $ExeDir = @(
        "$PSScriptRoot\..\target\release",
        "$env:CARGO_TARGET_DIR\release",
        "$env:USERPROFILE\.cargo-target\crest-island\release"
    ) | Where-Object { Test-Path "$_\crest-island.exe" } | Select-Object -First 1
    if (-not $ExeDir -and -not $Remove) { throw "Build first: cargo build --release -p island-app (or pass -ExeDir <folder of crest-island.exe>)" }
}
if ($PSVersionTable.PSVersion.Major -ge 6) { Import-Module Appx -UseWindowsPowerShell -WarningAction SilentlyContinue }
Get-AppxPackage CrestIsland | Remove-AppxPackage
if ($Remove) { "identity removed"; return }
if (-not (Test-Path "$ExeDir\crest-island.exe")) { throw "crest-island.exe not found in $ExeDir" }
Add-AppxPackage -Register "$PSScriptRoot\AppxManifest.xml" -ExternalLocation $ExeDir -ErrorAction Stop
"identity registered for $ExeDir"
