# Builds the Trispr Flow Lite icon set from one list of rectangles.
# Every shape is a union of rectangles on a 1024 grid, so the SVG and the
# PNGs come from the same source and no SVG renderer or font is needed.
# Run: pwsh -File build-icon.ps1
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$root = Split-Path -Parent $MyInvocation.MyCommand.Path

$colors = @{
  chip = '#1A1D27'; cyan = '#17BEDB'; gold = '#FFC107'; white = '#F2F5F9'
  red  = '#FF3D2E'; blue = '#6EC8FF'
}

# x, y, width, height, colour key. "accent" is gold, or the state colour in tray icons.
$full = @(
  # T
  @(220, 170, 584, 120, 'cyan'), @(432, 170, 160, 470, 'cyan'),
  # F
  @(632, 350, 88, 290, 'accent'), @(632, 350, 172, 84, 'accent'), @(632, 466, 158, 84, 'accent'),
  # L I T E
  @(220, 710, 34, 130, 'white'), @(220, 806, 110, 34, 'white'),
  @(400, 710, 34, 130, 'white'),
  @(504, 710, 120, 34, 'white'), @(547, 710, 34, 130, 'white'),
  @(694, 710, 34, 130, 'white'), @(694, 710, 110, 34, 'white'), @(694, 758, 96, 34, 'white'), @(694, 806, 110, 34, 'white')
)
# Below 64 px the LITE line is not legible, so small sizes use the monogram alone.
$small = @(
  @(220, 220, 584, 136, 'cyan'), @(432, 220, 160, 584, 'cyan'),
  @(632, 420, 88, 384, 'accent'), @(632, 420, 172, 94, 'accent'), @(632, 546, 158, 94, 'accent')
)

function Resolve-Color([string]$key, [string]$accent) {
  if ($key -eq 'accent') { $key = $accent }
  return $colors[$key]
}

function Write-Svg([object[]]$shapes, [string]$path, [string]$title) {
  $lines = @(
    '<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024" role="img">',
    "  <title>$title</title>",
    "  <rect width=`"1024`" height=`"1024`" rx=`"195`" fill=`"$($colors.chip)`"/>"
  )
  foreach ($s in $shapes) {
    $lines += "  <rect x=`"$($s[0])`" y=`"$($s[1])`" width=`"$($s[2])`" height=`"$($s[3])`" fill=`"$(Resolve-Color $s[4] 'gold')`"/>"
  }
  $lines += '</svg>'
  [IO.File]::WriteAllText($path, ($lines -join "`n") + "`n")
}

function New-Master([object[]]$shapes, [string]$accent) {
  $bmp = [Drawing.Bitmap]::new(1024, 1024, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [Drawing.Graphics]::FromImage($bmp)
  $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $g.Clear([Drawing.Color]::Transparent)
  $r = 195; $d = $r * 2
  $chipPath = [Drawing.Drawing2D.GraphicsPath]::new()
  $chipPath.AddArc(0, 0, $d, $d, 180, 90)
  $chipPath.AddArc(1024 - $d, 0, $d, $d, 270, 90)
  $chipPath.AddArc(1024 - $d, 1024 - $d, $d, $d, 0, 90)
  $chipPath.AddArc(0, 1024 - $d, $d, $d, 90, 90)
  $chipPath.CloseFigure()
  $g.FillPath([Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($colors.chip)), $chipPath)
  $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::None
  foreach ($s in $shapes) {
    $brush = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml((Resolve-Color $s[4] $accent)))
    $g.FillRectangle($brush, $s[0], $s[1], $s[2], $s[3])
  }
  $g.Dispose()
  return $bmp
}

function Save-Scaled([Drawing.Bitmap]$master, [int]$size, [string]$path) {
  $out = [Drawing.Bitmap]::new($size, $size, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [Drawing.Graphics]::FromImage($out)
  $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $attr = [Drawing.Imaging.ImageAttributes]::new()
  $attr.SetWrapMode([Drawing.Drawing2D.WrapMode]::TileFlipXY)
  $g.DrawImage($master, [Drawing.Rectangle]::new(0, 0, $size, $size), 0, 0, 1024, 1024, [Drawing.GraphicsUnit]::Pixel, $attr)
  $g.Dispose()
  $out.Save($path, [Drawing.Imaging.ImageFormat]::Png)
  $out.Dispose()
}

Write-Svg $full  (Join-Path $root 'icon.svg')       'Trispr Flow Lite'
Write-Svg $small (Join-Path $root 'icon-small.svg') 'Trispr Flow Lite, small sizes'

$fullMaster = New-Master $full 'gold'
foreach ($size in 1024, 256, 128, 64) { Save-Scaled $fullMaster $size (Join-Path $root "icon-$size.png") }
$fullMaster.Dispose()

$smallMaster = New-Master $small 'gold'
foreach ($size in 48, 32, 16) { Save-Scaled $smallMaster $size (Join-Path $root "icon-$size.png") }
Save-Scaled $smallMaster 64 (Join-Path $root 'tray-idle.png')
$smallMaster.Dispose()

foreach ($state in @(@('recording', 'red'), @('refining', 'blue'))) {
  $m = New-Master $small $state[1]
  Save-Scaled $m 64 (Join-Path $root "tray-$($state[0]).png")
  $m.Dispose()
}

# Preview sheet: every output on a dark and a light background.
$files = 'icon-256', 'icon-128', 'icon-64', 'icon-48', 'icon-32', 'icon-16', 'tray-idle', 'tray-recording', 'tray-refining'
$sheet = [Drawing.Bitmap]::new(1200, 640)
$g = [Drawing.Graphics]::FromImage($sheet)
$font = [Drawing.Font]::new('Segoe UI', 9)
for ($panel = 0; $panel -lt 2; $panel++) {
  $y0 = $panel * 320
  $bg = if ($panel -eq 0) { '#10131B' } else { '#F4F7FA' }
  $fg = if ($panel -eq 0) { '#FFFFFF' } else { '#1A1D27' }
  $g.FillRectangle([Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($bg)), 0, $y0, 1200, 320)
  $x = 24
  foreach ($f in $files) {
    $img = [Drawing.Bitmap]::FromFile((Join-Path $root "$f.png"))
    $g.DrawImage($img, $x, $y0 + 280 - $img.Height, $img.Width, $img.Height)
    $g.DrawString($f, $font, [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($fg)), $x, $y0 + 286)
    $x += [Math]::Max($img.Width, 84) + 20
    $img.Dispose()
  }
}
$g.Dispose()
$sheet.Save((Join-Path $root 'preview-sheet.png'), [Drawing.Imaging.ImageFormat]::Png)
$sheet.Dispose()
Write-Output "built $((Get-ChildItem $root -Filter *.png).Count) png, 2 svg"
