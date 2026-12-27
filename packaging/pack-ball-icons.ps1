# 将 assets/ball_icons/*.png 高清母图裁边重采样为 64x64 直 BGRA，并打包为 Rust 内嵌 base64 常量。
# 修改图标母图后运行：pwsh -File packaging/pack-ball-icons.ps1
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent $here
$assetDir = Join-Path $root "src\assets\ball_icons"
$outRs = Join-Path $root "src\src\ball_icons_data.rs"

function Pack-One([string]$src, [int]$fitBox) {
    $img = [System.Drawing.Image]::FromFile($src)
    try {
        $w = $img.Width
        $h = $img.Height
        $bmp32 = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $g0 = [System.Drawing.Graphics]::FromImage($bmp32)
        $g0.DrawImageUnscaled($img, 0, 0)
        $g0.Dispose()
        try {
            $rect = New-Object System.Drawing.Rectangle(0, 0, $w, $h)
            $data = $bmp32.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $stride = $data.Stride
            $bytes = New-Object byte[] ($stride * $h)
            [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
            $bmp32.UnlockBits($data)
            $minX = $w; $minY = $h; $maxX = -1; $maxY = -1
            for ($y = 0; $y -lt $h; $y++) {
                $row = $y * $stride
                for ($x = 0; $x -lt $w; $x++) {
                    $a = $bytes[$row + $x * 4 + 3]
                    if ($a -gt 16) {
                        if ($x -lt $minX) { $minX = $x }
                        if ($x -gt $maxX) { $maxX = $x }
                        if ($y -lt $minY) { $minY = $y }
                        if ($y -gt $maxY) { $maxY = $y }
                    }
                }
            }
            if ($maxX -lt $minX -or $maxY -lt $minY) { throw "Icon fully transparent: $src" }
            $bw = $maxX - $minX + 1
            $bh = $maxY - $minY + 1
            $scale = [Math]::Min($fitBox / $bw, $fitBox / $bh)
            $dw = [int][Math]::Round($bw * $scale)
            $dh = [int][Math]::Round($bh * $scale)
            $dx = [int][Math]::Floor((64 - $dw) / 2)
            $dy = [int][Math]::Floor((64 - $dh) / 2)

            $out = New-Object System.Drawing.Bitmap(64, 64, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $g = [System.Drawing.Graphics]::FromImage($out)
            $g.Clear([System.Drawing.Color]::FromArgb(0, 0, 0, 0))
            $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
            $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
            $destRect = New-Object System.Drawing.Rectangle($dx, $dy, $dw, $dh)
            $srcRect = New-Object System.Drawing.Rectangle($minX, $minY, $bw, $bh)
            $g.DrawImage($bmp32, $destRect, $srcRect, [System.Drawing.GraphicsUnit]::Pixel)
            $g.Dispose()

            $rect64 = New-Object System.Drawing.Rectangle(0, 0, 64, 64)
            $d64 = $out.LockBits($rect64, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $b64bytes = New-Object byte[] (64 * 64 * 4)
            [System.Runtime.InteropServices.Marshal]::Copy($d64.Scan0, $b64bytes, 0, $b64bytes.Length)
            $out.UnlockBits($d64)
            $out.Dispose()
            return [Convert]::ToBase64String($b64bytes)
        } finally {
            $bmp32.Dispose()
        }
    } finally {
        $img.Dispose()
    }
}

$spec = [ordered]@{
    ICON_PHONE = @("phone.png", 58)
    ICON_TABLET = @("tablet.png", 59)
    ICON_PC = @("pc.png", 60)
    ICON_MAC = @("mac.png", 60)
    ICON_DEVICE = @("device.png", 60)
    ICON_SEARCHING = @("searching.png", 60)
}
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("//! 设备球内嵌高清图标（64x64 直 alpha BGRA，base64 编码，不依赖外置 .ico 文件）。")
$lines.Add("//! 源图位于 src/assets/ball_icons/*.png，由 packaging/pack-ball-icons.ps1 生成。")
$lines.Add("")
foreach ($k in $spec.Keys) {
    $f = $spec[$k][0]
    $box = [int]$spec[$k][1]
    $b64 = Pack-One (Join-Path $assetDir $f) $box
    $lines.Add("pub const $k : &str = `"$b64`";")
    $lines.Add("")
}
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($outRs, ($lines -join "`n"), $utf8NoBom)
Write-Output "Wrote $outRs ($((Get-Item -LiteralPath $outRs).Length) bytes)"