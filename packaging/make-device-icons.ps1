# 生成"设备类型"图标（白色描边 + 透明底），供右键菜单与悬浮球共用
#
# 输出到 src\assets：
#   dev-phone.ico  dev-tablet.ico  dev-pc.ico  dev-mac.ico  dev-device.ico
#
# 用法：pwsh -File packaging\make-device-icons.ps1

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$assets = Join-Path (Split-Path -Parent $PSScriptRoot) 'src\assets'
New-Item -ItemType Directory -Force -Path $assets | Out-Null

$sizes = 16, 20, 24, 32, 40, 48, 64

# 描边颜色：深色主题用白色（dev-*.ico），浅色主题用近黑色（dev-dark-*.ico）。
# 悬浮球的球底是主题背景色，浅色主题下白图标压在白底上什么都看不见，所以必须两套。
$script:Ink = [System.Drawing.Color]::White

# 描边颜色：深色主题用白色（dev-*.ico），浅色主题用近黑色（dev-dark-*.ico）。
# 悬浮球的球底是主题背景色，浅色主题下白图标压在白底上什么都看不见，所以必须两套。
$script:Ink = [System.Drawing.Color]::White

function New-Bitmap([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.Clear([System.Drawing.Color]::Transparent)
    return @($bmp, $g)
}

function New-Pen($size) {
    $w = [Math]::Max(1.6, $size / 7.0)
    $pen = New-Object System.Drawing.Pen($script:Ink, [single]$w)
    $pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    return $pen
}

function Rounded-Rect-Ф($g, $pen, $x, $y, $w, $h, $r) {
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $r * 2
    $path.AddArc($x, $y, $d, $d, 180, 90)
    $path.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $path.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $path.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    $g.DrawPath($pen, $path)
    $path.Dispose()
}

function Draw-Glyph($g, $size, [string]$kind) {
    $pen = New-Pen $size
    $s = [single]$size
    switch ($kind) {
        'phone' {
            $w = $s * 0.54; $h = $s * 0.84
            $x = ($s - $w) / 2; $y = ($s - $h) / 2
            Rounded-Rect-Ф $g $pen $x $y $w $h ($s * 0.15)
            # 听筒横线
            $g.DrawLine($pen, $x + $w * 0.34, $y + $h * 0.11, $x + $w * 0.66, $y + $h * 0.11)
        }
        'tablet' {
            $w = $s * 0.76; $h = $s * 0.88
            $x = ($s - $w) / 2; $y = ($s - $h) / 2
            Rounded-Rect-Ф $g $pen $x $y $w $h ($s * 0.12)
            $g.DrawEllipse($pen, $x + $w / 2 - $s * 0.035, $y + $h - $s * 0.10, $s * 0.07, $s * 0.07)
        }
        'pc' {
            $w = $s * 0.82; $h = $s * 0.56
            $x = ($s - $w) / 2; $y = $s * 0.13
            Rounded-Rect-Ф $g $pen $x $y $w $h ($s * 0.06)
            $g.DrawLine($pen, $s * 0.5, $y + $h, $s * 0.5, $s * 0.80)
            $g.DrawLine($pen, $s * 0.32, $s * 0.82, $s * 0.68, $s * 0.82)
        }
        'mac' {
            # 笔记本：屏幕 + 底座
            $w = $s * 0.66; $h = $s * 0.44
            $x = ($s - $w) / 2; $y = $s * 0.18
            Rounded-Rect-Ф $g $pen $x $y $w $h ($s * 0.05)
            $g.DrawLine($pen, $s * 0.10, $s * 0.74, $s * 0.90, $s * 0.74)
        }


        'searching' {
            # 旋转中的圆环：三段缺口弧，暗示"还在搜"
            $radius = [single]$size * 0.30
            $half = [single]$size / 2
            $rect = New-Object System.Drawing.RectangleF -ArgumentList ($half - $radius), ($half - $radius), ($radius * 2), ($radius * 2)
            $pen.Width = [single]([Math]::Max(1.6, $size / 8.0))
            $g.DrawArc($pen, $rect, 20, 100)
            $g.DrawArc($pen, $rect, 150, 100)
            $g.DrawArc($pen, $rect, 280, 60)
        }
        default {
            # 通用设备：圆环 + 中心点（类似"设备"占位）
            $g.DrawEllipse($pen, $s * 0.16, $s * 0.16, $s * 0.68, $s * 0.68)
            $g.DrawEllipse($pen, $s * 0.42, $s * 0.42, $s * 0.16, $s * 0.16)
        }
    }
    $pen.Dispose()
}

function Save-Ico($bitmaps, [string]$path) {
    # 手写 ICO 容器：每个尺寸一张 PNG 帧（Vista 以上支持）
    $frames = @()
    foreach ($bmp in $bitmaps) {
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        $frames += ,@($bmp.Width, $ms.ToArray())
        $ms.Dispose()
    }
    $fs = [System.IO.File]::Create($path)
    $bw = New-Object System.IO.BinaryWriter($fs)
    $bw.Write([UInt16]0)                 # reserved
    $bw.Write([UInt16]1)                 # type = icon
    $bw.Write([UInt16]$frames.Count)
    $offset = 6 + 16 * $frames.Count
    foreach ($f in $frames) {
        $w = $f[0]; $data = $f[1]
        $bw.Write([Byte]($(if ($w -ge 256) { 0 } else { $w })))
        $bw.Write([Byte]($(if ($w -ge 256) { 0 } else { $w })))
        $bw.Write([Byte]0); $bw.Write([Byte]0)
        $bw.Write([UInt16]1); $bw.Write([UInt16]32)
        $bw.Write([UInt32]$data.Length)
        $bw.Write([UInt32]$offset)
        $offset += $data.Length
    }
    foreach ($f in $frames) { $bw.Write($f[1]) }
    $bw.Flush(); $fs.Close()
}

$kinds = 'phone', 'tablet', 'pc', 'mac', 'device', 'searching'
# 两套：深色主题白色描边，浅色主题近黑描边
$palettes = @(
    @{ ink = [System.Drawing.Color]::White; prefix = 'dev-' },
    @{ ink = [System.Drawing.Color]::FromArgb(255, 26, 26, 26); prefix = 'dev-dark-' }
)
foreach ($palette in $palettes) {
    $script:Ink = $palette.ink
    foreach ($kind in $kinds) {
        $bitmaps = @()
        foreach ($size in $sizes) {
            $pair = New-Bitmap $size
            $bmp = $pair[0]; $g = $pair[1]
            Draw-Glyph $g $size $kind
            $g.Dispose()
            $bitmaps += $bmp
        }
        $out = Join-Path $assets "$($palette.prefix)$kind.ico"
        Save-Ico $bitmaps $out
        foreach ($b in $bitmaps) { $b.Dispose() }
        "已生成 $out"
    }
}