# 绘制 6 枚「官方同款」风格设备图标（实测自华为分享官方胶囊参考图）：
#   近纯白圆角外框描边 (alpha≈248, RGB=255) + 48% 半透白内屏填充 (alpha=122) + 中间透底边框缝，零彩色、零投影。
#   统一设计坐标单位 u（以图形中心为原点），全套共享同一缩放比例，保持官方手机与平板的相对高宽比。
# 1024x1024 超采样绘制 -> Format32bppPArgb 高质量预乘缩小到 64x64 -> 反预乘为直 alpha BGRA -> base64。
# 重新生成：pwsh -File packaging/draw-ball-flat-icons.ps1
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent $here
$assetDir = Join-Path $root "src\assets\ball_icons_official"
$outRs = Join-Path $root "src\src\ball_icons_data.rs"
New-Item -ItemType Directory -Path $assetDir -Force | Out-Null

# 1024 母图画布上 1u = 34.4 像素 -> 缩到 64x64 后 1u = 2.15px
$S = 34.4
$CX = 512.0
$CY = 512.0

function U([float]$v) { return [float]($CX + $v * $S) }
function UW([float]$v) { return [float]($v * $S) }

function New-RoundPath([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
  $p = [System.Drawing.Drawing2D.GraphicsPath]::new()
  $d = $r * 2
  if ($d -gt $w) { $d = $w }
  if ($d -gt $h) { $d = $h }
  if ($d -le 0.5) {
    $p.AddRectangle([System.Drawing.RectangleF]::new($x, $y, $w, $h))
    $p.CloseFigure()
    return $p
  }
  $p.AddArc($x, $y, $d, $d, 180, 90)
  $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
  $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
  $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
  $p.CloseFigure()
  return $p
}

$strokeColor = [System.Drawing.Color]::FromArgb(248, 255, 255, 255)
$fillColor   = [System.Drawing.Color]::FromArgb(122, 255, 255, 255)  # 48% 半透白内屏，实测官方约 0.48~0.50
$solidColor  = [System.Drawing.Color]::FromArgb(245, 255, 255, 255)

# 中心线圆角矩形描边（x,y,w,h 单位均为 u）
function Stroke-RR($g, [float]$x, [float]$y, [float]$w, [float]$h, [float]$r, [float]$sw) {
  $path = New-RoundPath (U $x) (U $y) (UW $w) (UW $h) (UW $r)
  $pen = [System.Drawing.Pen]::new($strokeColor, (UW $sw))
  $pen.Alignment = [System.Drawing.Drawing2D.PenAlignment]::Center
  $g.DrawPath($pen, $path)
  $pen.Dispose()
  $path.Dispose()
}
# 半透内屏填充（圆角矩形）
function Fill-RR($g, [float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
  $path = New-RoundPath (U $x) (U $y) (UW $w) (UW $h) (UW $r)
  $br = [System.Drawing.SolidBrush]::new($fillColor)
  $g.FillPath($br, $path)
  $br.Dispose()
  $path.Dispose()
}
# 纯白色小实体（支架、底座等）
function Solid-RR($g, [float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
  $path = New-RoundPath (U $x) (U $y) (UW $w) (UW $h) (UW $r)
  $br = [System.Drawing.SolidBrush]::new($solidColor)
  $g.FillPath($br, $path)
  $br.Dispose()
  $path.Dispose()
}

function Draw-Master([string]$name, [string]$path) {
  $bmp = [System.Drawing.Bitmap]::new(1024, 1024, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.Clear([System.Drawing.Color]::FromArgb(0, 0, 0, 0))

  switch ($name) {
    "phone" {
      # 实测官方手机：中心线 9.2 x 17.4u，线宽 1.45u，圆角 2.2u；内屏内缩 1.6u，填 48% 白
      Fill-RR $g -3.0 -7.1 6.0 14.2 0.9
      Stroke-RR $g -4.6 -8.7 9.2 17.4 2.2 1.45
    }
    "tablet" {
      # 实测官方平板：中心线 24.5 x 17.6u（与手机等高、宽约 2.4 倍），线宽 1.65u；内屏内缩 2.6u，填 48% 白
      Fill-RR $g -9.65 -6.2 19.3 12.4 1.0
      Stroke-RR $g -12.25 -8.8 24.5 17.6 2.4 1.65
    }
    "pc" {
      # 仿官方电脑显示器：横向外框 + 48% 半透内屏 + 支架颈与圆角底座（与平板宽度接近、总高约 20.6u）
      Fill-RR $g -9.95 -6.9 19.9 10.2 1.0
      Solid-RR $g -0.85 5.6 1.7 3.8 0.3
      Solid-RR $g -5.4 9.0 10.8 1.6 0.8
      Stroke-RR $g -12.25 -9.2 24.5 14.8 2.3 1.6
    }
    "mac" {
      # 仿官方笔记本：屏幕外框 + 48% 半透内屏 + 略宽底座条（总高约 19.3u，与官方平板等高）
      Fill-RR $g -9.7 -7.5 19.4 11.0 0.9
      Solid-RR $g -14.3 7.2 28.6 1.7 0.85
      Stroke-RR $g -11.8 -9.6 23.6 15.2 2.0 1.6
    }
    "device" {
      # 其他/未知设备：圆角方盒外框 + 48% 半透内芯，同款线宽与边框缝
      Fill-RR $g -6.15 -6.15 12.3 12.3 1.3
      Stroke-RR $g -8.75 -8.75 17.5 17.5 3.0 1.6
    }
    "searching" {
      # 放大镜：圆头白描边圆环 + 镜片 48% 半透填充 + 圆头手柄
      $lensBr = [System.Drawing.SolidBrush]::new($fillColor)
      $g.FillEllipse($lensBr, (U -6.5), (U -6.5), (UW 10.0), (UW 10.0))
      $lensBr.Dispose()
      $ringPen = [System.Drawing.Pen]::new($strokeColor, (UW 1.65))
      $ringPen.Alignment = [System.Drawing.Drawing2D.PenAlignment]::Center
      $g.DrawEllipse($ringPen, (U -8.1), (U -8.1), (UW 13.2), (UW 13.2))
      $ringPen.Dispose()
      $hPen = [System.Drawing.Pen]::new($strokeColor, (UW 1.85))
      $hPen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
      $hPen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
      $g.DrawLine($hPen, (U 3.6), (U 3.6), (U 9.0), (U 9.0))
      $hPen.Dispose()
    }
  }
  $g.Dispose()
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  return $bmp
}

# 1024 -> 64 预乘缩小后反预乘为直 alpha BGRA（保留原生 alpha：描边 ~248、内屏 ~122），Rust GdipCreateBitmapFromScan0 直接吃
function Pack-64($bmp1024) {
  $out = [System.Drawing.Bitmap]::new(64, 64, [System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $g = [System.Drawing.Graphics]::FromImage($out)
  $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
  $g.Clear([System.Drawing.Color]::FromArgb(0, 0, 0, 0))
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $dst = [System.Drawing.Rectangle]::new(0, 0, 64, 64)
  $src = [System.Drawing.Rectangle]::new(0, 0, 1024, 1024)
  $g.DrawImage($bmp1024, $dst, $src, [System.Drawing.GraphicsUnit]::Pixel)
  $g.Dispose()

  $r64 = [System.Drawing.Rectangle]::new(0, 0, 64, 64)
  $d64 = $out.LockBits($r64, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $pre = New-Object byte[] (64 * 64 * 4)
  [System.Runtime.InteropServices.Marshal]::Copy($d64.Scan0, $pre, 0, $pre.Length)
  $out.UnlockBits($d64)

  $straight = New-Object byte[] (64 * 64 * 4)
  for ($i = 0; $i -lt $straight.Length; $i += 4) {
    $a = [int]$pre[$i + 3]
    if ($a -le 0) { continue }
    for ($c = 0; $c -lt 3; $c++) {
      $cs = [Math]::Min(255, [int][Math]::Round(([double]$pre[$i + $c] * 255.0) / $a))
      $straight[$i + $c] = [byte]$cs
    }
    $straight[$i + 3] = [byte]$a
  }
  return @{ B64 = [Convert]::ToBase64String($straight); Bitmap = $out; StraightBytes = $straight }
}

$spec = [ordered]@{
  ICON_PHONE     = "phone"
  ICON_TABLET    = "tablet"
  ICON_PC        = "pc"
  ICON_MAC       = "mac"
  ICON_DEVICE    = "device"
  ICON_SEARCHING = "searching"
}

$b64Map = [ordered]@{}
$bmpMap = [ordered]@{}
$strMap = [ordered]@{}
foreach ($k in $spec.Keys) {
  $name = $spec[$k]
  $pngPath = Join-Path $assetDir "$name.png"
  $m = Draw-Master $name $pngPath
  try {
    $p = Pack-64 $m
    $b64Map[$k] = $p.B64
    $bmpMap[$k] = $p.Bitmap
    $strMap[$k] = $p.StraightBytes
  } finally { $m.Dispose() }
}

$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("//! 设备球内嵌官方风图标（64x64 直 alpha BGRA：近纯白描边 + 48% 半透内屏，base64 编码）。")
$lines.Add("//! 由 packaging/draw-ball-flat-icons.ps1 超采样生成，勿手改。")
$lines.Add("")
foreach ($k in $b64Map.Keys) {
  $lines.Add("pub const $k : &str = `"$($b64Map[$k])`";")
}
[System.IO.File]::WriteAllText($outRs, (($lines -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding($false)))
Write-Output "Wrote official-style ball_icons_data.rs"

# ---- 生成预览图：模拟深色磨砂球/浅色磨砂球上的真实合成效果 + 与官方参考对比 ----
function New-BallPreviewBmp($straightBgra, [bool]$dark, [float]$alphaScale = 1.0) {
  # 将直 BGRA 字节乘上可选缩放后转成 System.Drawing 可直接绘制的 Format32bppPArgb 位图
  $out = [System.Drawing.Bitmap]::new(64, 64, [System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $rect = [System.Drawing.Rectangle]::new(0, 0, 64, 64)
  $d = $out.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::WriteOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $buf = New-Object byte[] (64 * 64 * 4)
  for ($i = 0; $i -lt $buf.Length; $i += 4) {
    $a = [double]$straightBgra[$i + 3] / 255.0 * $alphaScale
    if ($a -le 0) { continue }
    for ($c = 0; $c -lt 3; $c++) {
      $col = [double]$straightBgra[$i + $c]
      if (-not $dark) { $col = @(30, 36, 48)[$c] }
      $buf[$i + $c] = [byte][Math]::Min(255, [int][Math]::Round($col * $a))
    }
    $buf[$i + 3] = [byte][Math]::Min(255, [int][Math]::Round($a * 255))
  }
  [System.Runtime.InteropServices.Marshal]::Copy($buf, 0, $d.Scan0, $buf.Length)
  $out.UnlockBits($d)
  return $out
}

$sheet = [System.Drawing.Bitmap]::new(1180, 620, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$gs = [System.Drawing.Graphics]::FromImage($sheet)
$gs.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
$gs.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::ClearTypeGridFit
$gs.Clear([System.Drawing.Color]::FromArgb(245, 244, 248, 252))

$titleFont = [System.Drawing.Font]::new("Microsoft YaHei UI", 12, [System.Drawing.FontStyle]::Bold)
$lblFont = [System.Drawing.Font]::new("Microsoft YaHei UI", 10, [System.Drawing.FontStyle]::Regular)
$ink = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(255, 40, 48, 62))
$gs.DrawString("官方风图标预览（深色半透球：白描边 alpha 248 + 48% 白内屏；浅色半透球自动切深石板色）", $titleFont, $ink, 20, 14)

# 模拟桌面壁纸（红紫渐变块）
$wall = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
  [System.Drawing.Point]::new(0, 50), [System.Drawing.Point]::new(1180, 580),
  [System.Drawing.Color]::FromArgb(255, 120, 32, 48), [System.Drawing.Color]::FromArgb(255, 52, 48, 96))
$gs.FillRectangle($wall, 0, 50, 1180, 570)

$order = @("ICON_PHONE", "ICON_TABLET", "ICON_PC", "ICON_MAC", "ICON_DEVICE", "ICON_SEARCHING")
$labels = @("手机 phone", "平板 tablet", "电脑 pc/computer", "笔记本 mac", "其他 device", "搜索 searching")

# Row 1: dark translucent balls (48px ball rendered at 2x = 96px circle so details visible, icon drawn at 42/48 ratio)
for ($i = 0; $i -lt 6; $i++) {
  $cx = 110 + $i * 190
  $cy = 145
  $R = 56.0  # preview ball radius scaled slightly for inspection (icon drawn proportionally 42/48 * 2R)
  $ballBr = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
    [System.Drawing.Point]::new(($cx - $R), ($cy - $R)), [System.Drawing.Point]::new(($cx - $R), ($cy + $R)),
    [System.Drawing.Color]::FromArgb(132, 62, 74, 100), [System.Drawing.Color]::FromArgb(122, 36, 44, 64))
  $gs.FillEllipse($ballBr, ($cx - $R), ($cy - $R), (2 * $R), (2 * $R))
  $ballBr.Dispose()
  $rimPen = [System.Drawing.Pen]::new([System.Drawing.Color]::FromArgb(150, 255, 255, 255), 1.4)
  $gs.DrawEllipse($rimPen, ($cx - $R + 0.7), ($cy - $R + 0.7), (2 * $R - 1.4), (2 * $R - 1.4))
  $rimPen.Dispose()

  $sz = (2 * $R) * (42.0 / 48.0)
  $ico = New-BallPreviewBmp $strMap[$order[$i]] $true
  $gs.DrawImage($ico, [single]($cx - $sz / 2), [single]($cy - $sz / 2), [single]$sz, [single]$sz)
  $ico.Dispose()
}
# draw labels on light strip below balls for readability
$lightStripBr = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(235, 244, 246, 252))
$gs.FillRectangle($lightStripBr, 0, 216, 1180, 44)
for ($i = 0; $i -lt 6; $i++) {
  $cx = 110 + $i * 190
  $gs.DrawString($labels[$i], $lblFont, $ink, ($cx - 52), 226)
}

# Row 2: light theme translucent balls (dark slate icons)
for ($i = 0; $i -lt 6; $i++) {
  $cx = 110 + $i * 190
  $cy = 335
  $R = 44.0
  # bright backdrop patch under light ball so light glass shows
  $bgW = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(255, 236, 240, 250))
  $gs.FillEllipse($bgW, ($cx - $R - 8), ($cy - $R - 8), (2 * ($R + 8)), (2 * ($R + 8)))
  $bgW.Dispose()
  $ballBr = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
    [System.Drawing.Point]::new(($cx - $R), ($cy - $R)), [System.Drawing.Point]::new(($cx - $R), ($cy + $R)),
    [System.Drawing.Color]::FromArgb(150, 255, 255, 255), [System.Drawing.Color]::FromArgb(136, 234, 241, 252))
  $gs.FillEllipse($ballBr, ($cx - $R), ($cy - $R), (2 * $R), (2 * $R))
  $ballBr.Dispose()
  $rimPen = [System.Drawing.Pen]::new([System.Drawing.Color]::FromArgb(220, 255, 255, 255), 1.4)
  $gs.DrawEllipse($rimPen, ($cx - $R + 0.7), ($cy - $R + 0.7), (2 * $R - 1.4), (2 * $R - 1.4))
  $rimPen.Dispose()

  $sz = (2 * $R) * (42.0 / 48.0)
  $ico = New-BallPreviewBmp $strMap[$order[$i]] $false
  $gs.DrawImage($ico, [single]($cx - $sz / 2), [single]($cy - $sz / 2), [single]$sz, [single]$sz)
  $ico.Dispose()
}
$gs.DrawString("浅色磨砂球（深石板色描边 + 半透内芯，避免白压白）", $lblFont, $ink, 20, 392)

# Row 3: 1:1 native scale verification strip (48px actual ball, 42px actual icon draw box) over dark frosted strip
$gs.FillRectangle($wall, 0, 420, 1180, 200)
$gs.DrawString("1:1 实机尺寸（48px 球 + 42px 图标框，100% 缩放）", $lblFont, $ink, 20, 428)
for ($i = 0; $i -lt 6; $i++) {
  $cx = 110 + $i * 190
  $cy = 505
  $R = 24.0
  $ballBr = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
    [System.Drawing.Point]::new(($cx - $R), ($cy - $R)), [System.Drawing.Point]::new(($cx - $R), ($cy + $R)),
    [System.Drawing.Color]::FromArgb(132, 62, 74, 100), [System.Drawing.Color]::FromArgb(122, 36, 44, 64))
  $gs.FillEllipse($ballBr, ($cx - $R), ($cy - $R), (2 * $R), (2 * $R))
  $ballBr.Dispose()
  $ico = New-BallPreviewBmp $strMap[$order[$i]] $true
  $gs.DrawImage($ico, ($cx - 21), ($cy - 21), 42, 42)
  $ico.Dispose()

  # Official reference pill icon crop placed next to first two for side-by-side check
  if ($i -eq 0) {
    $ref = [System.Drawing.Bitmap]::FromFile("C:\Users\乐幻\AppData\Local\Doubao\User Data\ClipboardTemp\7978c16d-3168-4f7a-9857-9bc2b1cac32a.png")
    # crop phone icon from official screenshot x=14..35, y=14..38 (22x25) and draw at 2x beside ours
    $dstR = [System.Drawing.Rectangle]::new(($cx + 42), ($cy - 22), 44, 46)
    $srcR = [System.Drawing.Rectangle]::new(13, 13, 22, 25)
    $gs.DrawImage($ref, $dstR, $srcR, [System.Drawing.GraphicsUnit]::Pixel)
    $ref.Dispose()
  }
  if ($i -eq 1) {
    $ref = [System.Drawing.Bitmap]::FromFile("C:\Users\乐幻\AppData\Local\Doubao\User Data\ClipboardTemp\61ab7b1b-4f5a-432d-b019-d3be6311f46c.png")
    $dstR = [System.Drawing.Rectangle]::new(($cx + 34), ($cy - 20), 60, 44)
    $srcR = [System.Drawing.Rectangle]::new(4, 15, 36, 28)
    $gs.DrawImage($ref, $dstR, $srcR, [System.Drawing.GraphicsUnit]::Pixel)
    $ref.Dispose()
  }
}
$gs.DrawString("右邻为官方参考原图（1:1 像素块对照）", $lblFont, $ink, 980, 428)

$prevPath = Join-Path $env:TEMP "official_icon_preview.png"
$sheet.Save($prevPath, [System.Drawing.Imaging.ImageFormat]::Png)
$gs.Dispose()
$sheet.Dispose()
$titleFont.Dispose(); $lblFont.Dispose(); $ink.Dispose(); $wall.Dispose(); $lightStripBr.Dispose()
Write-Output "Saved preview: $prevPath"
