# Generates assets/rustfence.ico (multi-size, PNG-compressed frames).
Add-Type -AssemblyName System.Drawing
$out = Join-Path $PSScriptRoot "..\assets\rustfence.ico"
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$frames = @()

function New-RoundedPath([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
  $p = New-Object System.Drawing.Drawing2D.GraphicsPath
  $d = 2 * $r
  $p.AddArc($x, $y, $d, $d, 180, 90)
  $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
  $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
  $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
  $p.CloseFigure()
  return $p
}

foreach ($s in $sizes) {
  $bmp = New-Object System.Drawing.Bitmap($s, $s, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.Clear([System.Drawing.Color]::Transparent)

  $m = $s * 0.035
  $tile = New-RoundedPath $m $m ($s - 2 * $m) ($s - 2 * $m) ($s * 0.235)
  $grad = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
    (New-Object System.Drawing.PointF(0, 0)), (New-Object System.Drawing.PointF($s, $s)),
    [System.Drawing.Color]::FromArgb(255, 66, 112, 255), [System.Drawing.Color]::FromArgb(255, 130, 72, 244))
  $g.FillPath($grad, $tile)
  $rim = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(46, 255, 255, 255), [Math]::Max(1.0, $s * 0.028))
  $g.DrawPath($rim, $tile)

  # White picket fence: three pickets with pointed tops, then two rails.
  $white = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::White)
  $pw = 0.095
  $centers = 0.325, 0.5, 0.675
  foreach ($cx in $centers) {
    $pts = @(
      (New-Object System.Drawing.PointF(($s * $cx), ($s * 0.265))),
      (New-Object System.Drawing.PointF(($s * ($cx + $pw / 2)), ($s * 0.345))),
      (New-Object System.Drawing.PointF(($s * ($cx + $pw / 2)), ($s * 0.725))),
      (New-Object System.Drawing.PointF(($s * ($cx - $pw / 2)), ($s * 0.725))),
      (New-Object System.Drawing.PointF(($s * ($cx - $pw / 2)), ($s * 0.345)))
    )
    $g.FillPolygon($white, $pts)
  }
  foreach ($ry in 0.415, 0.575) {
    $rail = New-RoundedPath ($s * 0.175) ($s * $ry) ($s * 0.65) ($s * 0.085) ($s * 0.042)
    $g.FillPath($white, $rail)
    $rail.Dispose()
  }

  $ms = New-Object System.IO.MemoryStream
  $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
  $frames += , ($ms.ToArray())
  $ms.Dispose(); $grad.Dispose(); $rim.Dispose(); $white.Dispose(); $tile.Dispose(); $g.Dispose(); $bmp.Dispose()
}

$fs = [System.IO.File]::Create($out)
$bw = New-Object System.IO.BinaryWriter($fs)
$bw.Write([UInt16]0); $bw.Write([UInt16]1); $bw.Write([UInt16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
  $dim = if ($sizes[$i] -ge 256) { 0 } else { $sizes[$i] }
  $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
  $bw.Write([UInt16]1); $bw.Write([UInt16]32)
  $bw.Write([UInt32]$frames[$i].Length); $bw.Write([UInt32]$offset)
  $offset += $frames[$i].Length
}
foreach ($f in $frames) { $bw.Write($f) }
$bw.Dispose(); $fs.Dispose()
Write-Output "Wrote $out ($((Get-Item $out).Length) bytes)"
