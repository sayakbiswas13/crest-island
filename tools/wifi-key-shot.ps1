param([string]$Out = 'shots\key', [string]$Exe = "$env:USERPROFILE\.cargo-target\crest-island\release\crest-island.exe", [int]$FieldX = 300, [int]$FieldY = 138)
# Starts a test copy of the bar, opens its Wi-Fi list, then the password page
# for the first network that would ask for one, types into it by test
# command and saves captures. No pointer, no keys, and nothing is joined:
# "Connect" is never pressed.
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace W -Name K -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, System.Text.StringBuilder s, int n);
'@
[void][W.K]::SetProcessDPIAware()
function Front() { $s = New-Object System.Text.StringBuilder 128; [void][W.K]::GetClassNameW([W.K]::GetForegroundWindow(), $s, 128); $s.ToString() }
function Shot($name) {
    $bmp = New-Object System.Drawing.Bitmap 1920, 720
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen(0, 0, 0, 0, $bmp.Size)
    $bmp.Save("$Out-$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}
function Cmd($c, $v) { [void][W.K]::PostMessageW($script:h, 0x8001, [IntPtr]$c, [IntPtr]$v) }
$before = Front
$p = Start-Process -FilePath $Exe -ArgumentList @('--test-instance') -PassThru
Start-Sleep -Milliseconds 2500
$h = [W.K]::FindWindowW('CrestIslandControl', 'Crest Island (test)')
if ($h -eq [IntPtr]::Zero) { Write-Output 'no test bar window'; if (!$p.HasExited) { $p.Kill() }; exit 1 }
Cmd 6 1; Cmd 1 5
Start-Sleep -Milliseconds 6500
Shot 'list'
Cmd 12 0
Start-Sleep -Milliseconds 1200
Write-Output "in front with the page open: $(Front)"
Shot 'empty'
foreach ($c in 'abc'.ToCharArray()) { Cmd 13 ([int]$c) }
Start-Sleep -Milliseconds 700
Shot 'short'
Cmd 7 (($FieldY -shl 16) -bor 150)
foreach ($c in 'de12345'.ToCharArray()) { Cmd 13 ([int]$c) }
Start-Sleep -Milliseconds 700
Shot 'dots'
Cmd 7 (($FieldY -shl 16) -bor $FieldX)
Start-Sleep -Milliseconds 700
Shot 'shown'
Cmd 13 27
Start-Sleep -Milliseconds 1200
Write-Output "in front after Escape: $(Front) (before the test: $before)"
Shot 'back'
Cmd 5 0
Start-Sleep -Milliseconds 800
if (!$p.HasExited) { $p.Kill(); Write-Output 'test bar had to be stopped' } else { Write-Output "test bar quit with $($p.ExitCode)" }
