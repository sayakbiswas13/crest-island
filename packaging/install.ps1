# Installs Crest Island for the current user (no admin):
#   1. copies the release build to %LOCALAPPDATA%\Programs\CrestIsland
#   2. registers its package identity for that folder
#   3. makes it start at every sign-in (HKCU ...\Run, value "CrestIsland")
#   4. starts it now
# Undo everything with:  .\install.ps1 -Remove
param([string]$From = "", [switch]$Remove)
# The release build: the repository's own target folder, or a redirected one
# (CARGO_TARGET_DIR, or the short path a local .cargo\config.toml may set).
if (-not $From) {
    $From = @(
        # A downloaded release: the program sits beside this script.
        "$PSScriptRoot\crest-island.exe",
        "$PSScriptRoot\..\target\release\crest-island.exe",
        "$env:CARGO_TARGET_DIR\release\crest-island.exe",
        "$env:USERPROFILE\.cargo-target\crest-island\release\crest-island.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $From -and -not $Remove) { throw "crest-island.exe not found. Download a release, or build first: cargo build --release -p island-app (or pass -From <path to crest-island.exe>)" }
}
$dir = "$env:LOCALAPPDATA\Programs\CrestIsland"
$exe = "$dir\crest-island.exe"
# Only this app's own processes are stopped.
# (Repeated, because its supervisor may restart the bar once in between.)
foreach ($try in 1..6) {
  $running = Get-Process crest-island -ErrorAction SilentlyContinue
  if (-not $running) { break }
  $running | Stop-Process -Force -ErrorAction SilentlyContinue
  Start-Sleep -Milliseconds 500
}
if ($Remove) {
  if (Test-Path $exe) { & $exe --autostart off }
  & "$PSScriptRoot\register.ps1" -Remove
  if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
  "Crest Island removed"; return
}
if (-not (Test-Path $From)) { throw "build not found: $From" }
New-Item -ItemType Directory -Force $dir | Out-Null
if ((Resolve-Path $From).Path -ne $exe) { Copy-Item $From $exe -Force }
# The identity is registered from a copy kept with the program, so the
# download folder can be deleted afterwards. The scripts stay there too:
# uninstall later with  install.ps1 -Remove  from that folder.
foreach ($f in 'AppxManifest.xml', 'register.ps1', 'install.ps1', 'Uninstall.cmd') {
  if ((Test-Path "$PSScriptRoot\$f") -and "$PSScriptRoot\$f" -ne "$dir\$f") { Copy-Item "$PSScriptRoot\$f" "$dir\$f" -Force }
}
# Files from a downloaded zip carry Windows' "from the internet" mark.
Get-ChildItem $dir -File | Unblock-File
try {
  & "$dir\register.ps1" -ExeDir $dir
} catch {
  # Not fatal: without the identity the bar still runs; the notification
  # list then refreshes when the pointer comes onto the bar or it is opened.
  "Note: the package identity was not registered ($($_.Exception.Message.Split([char]10)[0]))."
  "      Turn on Developer Mode (Settings > System > For developers) and run this again for live notification updates."
}
& $exe --autostart on
Start-Process $exe
Start-Sleep -Milliseconds 1500
"running: $([bool](Get-Process crest-island -ErrorAction SilentlyContinue))"
