param([string]$Out = 'shots\glass', [string]$Exe = "$env:USERPROFILE\.cargo-target\crest-island\release\crest-island.exe", [string[]]$Extra = @())
# Starts a test copy of the bar (its own instance name; the installed bar is
# left alone), opens drop-down pages by test command 6 and saves captures of
# the top of the screen. No pointer, no keys.
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace W -Name G -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
'@
[void][W.G]::SetProcessDPIAware()
function Shot($name) {
    $bmp = New-Object System.Drawing.Bitmap 1920, 720
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen(0, 0, 0, 0, $bmp.Size)
    $bmp.Save("$Out-$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}
$p = Start-Process -FilePath $Exe -ArgumentList (@('--test-instance') + $Extra) -PassThru
Start-Sleep -Milliseconds 2500
$h = [W.G]::FindWindowW('CrestIslandControl', 'Crest Island (test)')
if ($h -eq [IntPtr]::Zero) { Write-Output 'no test bar window'; if (!$p.HasExited) { $p.Kill() }; exit 1 }
Shot 'bar'
foreach ($page in @(@(0, 'main'), @(1, 'wifi'), @(3, 'notices'), @(5, 'sound'))) {
    [void][W.G]::PostMessageW($h, 0x8001, [IntPtr]6, [IntPtr]$page[0])
    [void][W.G]::PostMessageW($h, 0x8001, [IntPtr]1, [IntPtr]5)
    Start-Sleep -Milliseconds 1400
    Shot $page[1]
}
[void][W.G]::PostMessageW($h, 0x8001, [IntPtr]1, [IntPtr]4)
Start-Sleep -Milliseconds 1400
Shot 'media'
[void][W.G]::PostMessageW($h, 0x8001, [IntPtr]5, [IntPtr]0)
Start-Sleep -Milliseconds 800
if (!$p.HasExited) { $p.Kill(); Write-Output 'test bar had to be stopped' } else { Write-Output "test bar quit with $($p.ExitCode)" }
