# 生成 HiShare 图标（华为分享官方样式：蓝底 + 白色 "((•))" 雷达弧）
# 产物：src\assets\hishare.ico（多尺寸）、packaging\Assets\*.png
# 用法：pwsh -File make-icon.ps1
#       pwsh -File make-icon.ps1 -Tray    # 只生成托盘用的透明底版本 tray_icon.bin
param([switch]$Tray)
Add-Type -AssemblyName System.Drawing

$root = Split-Path -Parent $PSScriptRoot
$icoPath = Join-Path $root 'src\assets\hishare.ico'
$trayBinPath = Join-Path $root 'src\assets\tray_icon.bin'
$monoIcoPath = Join-Path $root 'src\assets\hishare-mono.ico'
$monoIcoPath = Join-Path $root 'src\assets\hishare-mono.ico'
$assetsDir = Join-Path $PSScriptRoot 'Assets'
$pngPreview = Join-Path $PSScriptRoot 'icon-1024.png'

# 托盘版本：透明背景 + 白色弧线（Win11 任务栏是深色，白色最干净）
# 小尺寸下同样画面会显得"缩在中间"，所以单色版把弧线整体放大，
# 让它填满 16/24px 的格子，视觉上和系统图标一样大。
$glyphColor = [System.Drawing.Color]::White
$glyphScale = if ($Tray) { 1.42 } else { 1.0 }

# 母版以 1024 设计，再高质量缩放到各尺寸
function New-Master([switch]$Transparent) {
    $size = 1024
    $bmp = New-Object System.Drawing.Bitmap($size, $size)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::Transparent)

    # 圆角方形蓝底（华为蓝渐变），圆角半径与官方比例一致
    $radius = 230
    $rect = New-Object System.Drawing.RectangleF(0, 0, $size, $size)
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $radius * 2
    $path.AddArc($rect.X, $rect.Y, $d, $d, 180, 90)
    $path.AddArc($rect.Right - $d, $rect.Y, $d, $d, 270, 90)
    $path.AddArc($rect.Right - $d, $rect.Bottom - $d, $d, $d, 0, 90)
    $path.AddArc($rect.X, $rect.Bottom - $d, $d, $d, 90, 90)
    $path.CloseFigure()

    if (-not $Transparent) {
        $from = [System.Drawing.Color]::FromArgb(255, 0x0A, 0x59, 0xF7)
        $to = [System.Drawing.Color]::FromArgb(255, 0x2E, 0x86, 0xFF)
        $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
            (New-Object System.Drawing.PointF(0, 0)),
            (New-Object System.Drawing.PointF($size, $size)), $from, $to)
        $g.FillPath($brush, $path)
        $brush.Dispose()
    }
    # 弧线不越出圆角底
    $g.SetClip($path)

    $cx = $size / 2.0
    $cy = $size / 2.0
    # 中心点
    $dotR = 46 * $glyphScale
    $white = New-Object System.Drawing.SolidBrush($glyphColor)
    $g.FillEllipse($white, ($cx - $dotR), ($cy - $dotR), (2 * $dotR), (2 * $dotR))
    # 左右各两段弧（跨度 100°，端点圆头）
    $penW = New-Object System.Drawing.Pen($glyphColor, (52 * $glyphScale))
    $penW.StartCap = 'Round'
    $penW.EndCap = 'Round'
    $radii = @((148 * $glyphScale), (246 * $glyphScale))
    foreach ($r in $radii) {
        $box = New-Object System.Drawing.RectangleF(($cx - $r), ($cy - $r), (2 * $r), (2 * $r))
        $g.DrawArc($penW, $box, 180 - 50, 100)   # 左
        $g.DrawArc($penW, $box, -50, 100)        # 右
    }
    $penW.Dispose()
    $white.Dispose()
    $g.ResetClip()
    $g.Dispose()
    $path.Dispose()
    return $bmp
}

function New-IconBitmap([int]$size, [switch]$Transparent) {
    $master = New-Master -Transparent:$Transparent
    $bmp = New-Object System.Drawing.Bitmap($size, $size)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    $g.SmoothingMode = 'AntiAlias'
    $g.Clear([System.Drawing.Color]::Transparent)
    $g.DrawImage($master, 0, 0, $size, $size)
    $g.Dispose()
    $master.Dispose()
    return $bmp
}

$sizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)

if ($Tray) {
    # 托盘 / 右键菜单共用一套单色图标：透明底 + 白色弧线
    # tray_icon.bin 格式（tray.rs::load_icon）：u32 帧数，每帧 u32 宽 + u32 长度 + PNG
    $frames = @()
    foreach ($sz in $sizes) {
        $bmp = New-IconBitmap $sz -Transparent
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
        $frames += , @{ w = $sz; data = $ms.ToArray() }
        $ms.Dispose()
    }
    $ms2 = New-Object System.IO.MemoryStream
    $bw2 = New-Object System.IO.BinaryWriter($ms2)
    $bw2.Write([UInt32]$frames.Count)
    foreach ($f in $frames) {
        $bw2.Write([UInt32]$f.w)
        $bw2.Write([UInt32]$f.data.Length)
        $bw2.Write($f.data)
    }
    $bw2.Flush()
    [IO.File]::WriteAllBytes($trayBinPath, $ms2.ToArray())
    $bw2.Dispose(); $ms2.Dispose()
    "tray_icon.bin -> $trayBinPath ($((Get-Item $trayBinPath).Length) B, $($frames.Count) 帧, 透明底)"

    # 同一套图像再出个 .ico，给右键菜单用（GetIcon 返回这个文件路径）
    $out = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter($out)
    $bw.Write([UInt16]0); $bw.Write([UInt16]1); $bw.Write([UInt16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $sz = $sizes[$i]
        $bw.Write([Byte]($(if ($sz -ge 256) { 0 } else { $sz })))
        $bw.Write([Byte]($(if ($sz -ge 256) { 0 } else { $sz })))
        $bw.Write([Byte]0); $bw.Write([Byte]0)
        $bw.Write([UInt16]1); $bw.Write([UInt16]32)
        $bw.Write([UInt32]$frames[$i].data.Length)
        $bw.Write([UInt32]$offset)
        $offset += $frames[$i].data.Length
    }
    foreach ($f in $frames) { $bw.Write($f.data) }
    $bw.Flush()
    [IO.File]::WriteAllBytes($monoIcoPath, $out.ToArray())
    $bw.Dispose(); $out.Dispose()
    "hishare-mono.ico -> $monoIcoPath ($((Get-Item $monoIcoPath).Length) B)"
    return
}

New-Master | ForEach-Object {
    $_.Save($pngPreview, [System.Drawing.Imaging.ImageFormat]::Png)
    $_.Dispose()
}
$logoMap = @{
    'StoreLogo.png'         = 50
    'Square44x44Logo.png'   = 44
    'Square150x150Logo.png' = 150
}
foreach ($kv in $logoMap.GetEnumerator()) {
    New-IconBitmap $kv.Value | ForEach-Object {
        $_.Save((Join-Path $assetsDir $kv.Key), [System.Drawing.Imaging.ImageFormat]::Png)
        $_.Dispose()
    }
}

# 多尺寸 ICO（每帧 PNG 压缩，Win7+ 都认）
$frames = @()
foreach ($sz in $sizes) {
    $bmp = New-IconBitmap $sz
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    $frames += , $ms.ToArray()
    $ms.Dispose()
}

$out = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter($out)
$bw.Write([UInt16]0)                 # reserved
$bw.Write([UInt16]1)                 # type = icon
$bw.Write([UInt16]$sizes.Count)      # count
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $sz = $sizes[$i]
    $bw.Write([Byte]($(if ($sz -ge 256) { 0 } else { $sz })))  # width（0 表示 256）
    $bw.Write([Byte]($(if ($sz -ge 256) { 0 } else { $sz })))  # height
    $bw.Write([Byte]0)               # palette
    $bw.Write([Byte]0)               # reserved
    $bw.Write([UInt16]1)             # color planes
    $bw.Write([UInt16]32)            # bpp
    $bw.Write([UInt32]$frames[$i].Length)
    $bw.Write([UInt32]$offset)
    $offset += $frames[$i].Length
}
foreach ($f in $frames) { $bw.Write($f) }
$bw.Flush()
[System.IO.File]::WriteAllBytes($icoPath, $out.ToArray())
$bw.Dispose(); $out.Dispose()

"icon -> $icoPath ($((Get-Item $icoPath).Length) B)"
"preview -> $pngPreview"