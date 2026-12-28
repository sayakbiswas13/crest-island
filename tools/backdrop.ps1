param([int]$Seconds = 14, [string]$Kind = 'light')
# A plain picture window under the right-hand drop-down, to judge the glass
# over a light or a coloured background. Takes no focus, closes itself.
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -Namespace W -Name B -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][W.B]::SetProcessDPIAware()
$f = New-Object System.Windows.Forms.Form
$f.FormBorderStyle = 'None'; $f.StartPosition = 'Manual'; $f.ShowInTaskbar = $false; $f.TopMost = $true
$f.Location = New-Object System.Drawing.Point 1200, 64
$f.Size = New-Object System.Drawing.Size 720, 660
$bmp = New-Object System.Drawing.Bitmap 720, 660
$g = [System.Drawing.Graphics]::FromImage($bmp); $g.SmoothingMode = 'AntiAlias'
if ($Kind -eq 'light') { $g.Clear([System.Drawing.Color]::FromArgb(246, 246, 248)) } else { $g.Clear([System.Drawing.Color]::FromArgb(88, 28, 180)) }
$cols = @(@(255, 90, 90), @(70, 200, 120), @(70, 130, 255), @(255, 190, 60), @(230, 80, 200))
for ($i = 0; $i -lt 10; $i++) {
    $c = $cols[$i % 5]
    $br = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb($c[0], $c[1], $c[2]))
    $g.FillEllipse($br, 60 + ($i % 4) * 160, 40 + [int][math]::Floor($i / 4) * 200, 110, 110)
}
$pb = New-Object System.Windows.Forms.PictureBox; $pb.Dock = 'Fill'; $pb.Image = $bmp; $f.Controls.Add($pb)
$t = New-Object System.Windows.Forms.Timer; $t.Interval = $Seconds * 1000; $t.Add_Tick({ $f.Close() }); $t.Start()
$f.Add_Shown({ }) ; [void]$f.ShowDialog()
