# A small ordinary window for e2e.mjs to click, drag, scroll and type in.
# Writes what it received to the given file.
param([string]$Out)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Name D -Namespace W -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][W.D]::SetProcessDPIAware()
$log = { param($s) [IO.File]::AppendAllText($Out, "$s`n") }
$f = New-Object Windows.Forms.Form -Property @{ Text = 'MLV Share test'; StartPosition = 'Manual'; Left = 10; Top = 200; Width = 290; Height = 420; TopMost = $true; AutoScaleMode = 'None' }
$b = New-Object Windows.Forms.Button -Property @{ Text = 'Button'; Left = 10; Top = 10; Width = 250; Height = 40 }
$t = New-Object Windows.Forms.TextBox -Property @{ Left = 10; Top = 60; Width = 250; Height = 30 }
$p = New-Object Windows.Forms.Panel -Property @{ Left = 10; Top = 100; Width = 250; Height = 260; BackColor = 'LightGray' }
$b.Add_Click({ & $log 'click' })
$t.Add_TextChanged({ & $log "text $($t.Text)" })
$p.Add_MouseDown({ & $log "down $($_.Button) $($_.X),$($_.Y)"; $p.Focus() })
$p.Add_MouseUp({ & $log "up $($_.Button) $($_.X),$($_.Y)" })
$p.Add_MouseDoubleClick({ & $log "double $($_.Button)" })
$p.Add_MouseWheel({ & $log "wheel $($_.Delta)" })
$f.Controls.AddRange(@($b, $t, $p))
$f.Add_Shown({ $o = $b.PointToScreen([Drawing.Point]::Empty); $s = [Windows.Forms.Screen]::PrimaryScreen.Bounds; & $log "ready $($o.X) $($o.Y) $($s.Width) $($s.Height)" })
$k = New-Object Windows.Forms.Timer -Property @{ Interval = 60000 }; $k.Add_Tick({ $f.Close() }); $k.Start()
[Windows.Forms.Application]::Run($f)
