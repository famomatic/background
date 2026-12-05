<#
 Hillview accent-colour spike (PLAN §15.3). Run on Windows 10/11 in PowerShell.
 NOT VERIFIED: written without access to Windows. Its job is to find out which
 registry values really change the system accent on your build.

   .\accent-spike.ps1 -Snapshot              save the current values to accent-backup.json
   .\accent-spike.ps1 -Set "#e5a50a"         write the colour and notify the system
   .\accent-spike.ps1 -Restore               put the snapshot back

 Report back: after -Set, did (a) window borders, (b) Settings > Personalization >
 Colours, (c) Astur/RSB with palette = system change? Which of them needed the
 optional -WithPalette switch?
#>
param(
  [switch]$Snapshot,
  [string]$Set,
  [switch]$Restore,
  [switch]$WithPalette
)
$ErrorActionPreference = 'Stop'
$dwm    = 'HKCU:\Software\Microsoft\Windows\DWM'
$accent = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Accent'
$file   = Join-Path $PSScriptRoot 'accent-backup.json'

# name -> key. Values are DWORD unless noted. AccentPalette is 32 bytes (8 x RGBA).
$targets = @(
  @{ Key = $dwm;    Name = 'AccentColor' },
  @{ Key = $dwm;    Name = 'ColorizationColor' },
  @{ Key = $dwm;    Name = 'ColorizationAfterglow' },
  @{ Key = $accent; Name = 'AccentColorMenu' },
  @{ Key = $accent; Name = 'StartColorMenu' },
  @{ Key = $accent; Name = 'AccentPalette' }
)

function Read-All {
  $r = @{}
  foreach ($t in $targets) {
    $p = Get-ItemProperty -Path $t.Key -Name $t.Name -ErrorAction SilentlyContinue
    $v = if ($p) { $p.($t.Name) } else { $null }
    if ($v -is [byte[]]) { $v = @{ bytes = [Convert]::ToBase64String($v) } }
    $r["$($t.Key)|$($t.Name)"] = $v
  }
  $r
}

function Notify {
  # Tell running apps the immersive colour set changed.
  Add-Type -Namespace Hv -Name Native -MemberDefinition @'
[DllImport("user32.dll", SetLastError=true, CharSet=CharSet.Unicode)]
public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam, uint flags, uint timeout, out UIntPtr result);
'@
  $res = [UIntPtr]::Zero
  [void][Hv.Native]::SendMessageTimeout([IntPtr]0xffff, 0x001A, [UIntPtr]::Zero, 'ImmersiveColorSet', 2, 2000, [ref]$res)
}

if ($Snapshot) {
  Read-All | ConvertTo-Json -Depth 4 | Set-Content $file -Encoding UTF8
  Write-Host "Saved $file"
  Get-Content $file
  return
}

if ($Set) {
  if ($Set -notmatch '^#?([0-9a-fA-F]{2})([0-9a-fA-F]{2})([0-9a-fA-F]{2})$') { throw 'use #rrggbb' }
  $r = [Convert]::ToInt32($Matches[1], 16); $g = [Convert]::ToInt32($Matches[2], 16); $b = [Convert]::ToInt32($Matches[3], 16)
  if (-not (Test-Path $file)) { Read-All | ConvertTo-Json -Depth 4 | Set-Content $file -Encoding UTF8; Write-Host "Snapshot saved first: $file" }
  $abgr = [int](($r) -bor ($g -shl 8) -bor ($b -shl 16) -bor (0xFF -shl 24))   # 0xAABBGGRR
  $argb = [int](($b) -bor ($g -shl 8) -bor ($r -shl 16) -bor (0xFF -shl 24))   # 0xAARRGGBB
  Set-ItemProperty $dwm    -Name AccentColor           -Value $abgr -Type DWord
  Set-ItemProperty $dwm    -Name ColorizationColor     -Value $argb -Type DWord
  Set-ItemProperty $dwm    -Name ColorizationAfterglow -Value $argb -Type DWord
  Set-ItemProperty $accent -Name AccentColorMenu       -Value $abgr -Type DWord
  Set-ItemProperty $accent -Name StartColorMenu        -Value $abgr -Type DWord
  if ($WithPalette) {
    # 8 identical swatches: crude, only to see whether Windows needs the palette.
    $bytes = New-Object byte[] 32
    for ($i = 0; $i -lt 8; $i++) { $bytes[$i*4] = $r; $bytes[$i*4+1] = $g; $bytes[$i*4+2] = $b; $bytes[$i*4+3] = 0xFF }
    Set-ItemProperty $accent -Name AccentPalette -Value $bytes -Type Binary
  }
  Notify
  Write-Host "Wrote #$($Matches[1])$($Matches[2])$($Matches[3]). Check borders, Settings > Colours, Astur/RSB."
  return
}

if ($Restore) {
  if (-not (Test-Path $file)) { throw "no $file" }
  $saved = Get-Content $file -Raw | ConvertFrom-Json
  foreach ($t in $targets) {
    $id = "$($t.Key)|$($t.Name)"
    $v = $saved.$id
    if ($null -eq $v) { continue }
    if ($v -is [pscustomobject] -and $v.bytes) {
      Set-ItemProperty $t.Key -Name $t.Name -Value ([Convert]::FromBase64String($v.bytes)) -Type Binary
    } else {
      Set-ItemProperty $t.Key -Name $t.Name -Value ([int]$v) -Type DWord
    }
  }
  Notify
  Write-Host 'Restored.'
  return
}

Get-Help $MyInvocation.MyCommand.Path | Out-Null
Write-Host 'Use -Snapshot, -Set "#rrggbb" [-WithPalette], or -Restore.'
