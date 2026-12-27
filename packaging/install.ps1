# HiShare 安装脚本（每用户安装，无需管理员）
#
# 为什么不在工程目录里跑：`D:\Code\...` 那棵树上的进程会被降权到 High 完整性，
# 而任务栏在更高完整性，UIPI 会拒绝 Shell_NotifyIcon（错误 5），
# 表现就是"托盘没有图标"。装到 %LOCALAPPDATA%\HiShare 下就正常。
#
# 用法：pwsh -File install.ps1 [-Uninstall]
param([switch]$Uninstall)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$install = Join-Path $env:LOCALAPPDATA 'HiShare\app'
$pkgDir = Join-Path $repo 'packaging'
$pkgName = 'HiShare.ShellMenu'

function Stop-HiShare {
    for ($i = 0; $i -lt 20; $i++) {
        $procs = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'hishare*' }
        if (-not $procs) { break }
        $procs | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Milliseconds 300
    }
    Start-Sleep -Milliseconds 500
}

# 复制会被正在运行的 exe 挡住，失败就等一会儿再试
function Copy-WithRetry($from, $to) {
    for ($i = 0; $i -lt 10; $i++) {
        try {
            Copy-Item -LiteralPath $from -Destination $to -Force -ErrorAction Stop
            return
        } catch {
            if ($i -eq 9) { throw }
            Start-Sleep -Milliseconds 400
        }
    }
}

if ($Uninstall) {
    Stop-HiShare
    Get-AppxPackage -Name $pkgName -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue
    reg delete 'HKCU\Software\Microsoft\Windows\CurrentVersion\Run' /v HiShare /f 2>$null | Out-Null
    reg delete 'HKCU\Software\HiShare' /f 2>$null | Out-Null
    $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'HiShare.lnk'
    if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force }
    $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'HiShare.lnk'
    if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force }
    if (Test-Path -LiteralPath $install) { Remove-Item -LiteralPath $install -Recurse -Force }
    "已卸载（包、自启动、程序目录）"
    return
}

# 1) 部署二进制到正常安装目录
New-Item -ItemType Directory -Force -Path $install | Out-Null
Stop-HiShare
Copy-WithRetry (Join-Path $repo 'src\target\release\hishare.exe')     (Join-Path $install 'hishare.exe')
Copy-WithRetry (Join-Path $repo 'src\target\release\hishare-cli.exe') (Join-Path $install 'hishare-cli.exe')
Copy-WithRetry (Join-Path $repo 'shell\target\release\hishare_shell.dll') (Join-Path $install 'hishare_shell.dll')
Copy-WithRetry (Join-Path $repo 'src\assets\hishare-mono.ico') (Join-Path $install 'hishare-mono.ico')
# 设备类型图标：右键子菜单与悬浮球共用
Get-ChildItem -LiteralPath (Join-Path $repo 'src\assets') -Filter 'dev-*.ico' | ForEach-Object {
    Copy-WithRetry $_.FullName (Join-Path $install $_.Name)
}
"程序目录: $install"

# 2) 装稀疏包：Win11 一级菜单里的项只能由包声明
Copy-Item -LiteralPath (Join-Path $install 'hishare.exe') -Destination (Join-Path $pkgDir 'payload\hishare.exe') -Force
Copy-Item -LiteralPath (Join-Path $install 'hishare_shell.dll') -Destination (Join-Path $pkgDir 'payload\hishare_shell.dll') -Force

# 3) 「显示更多选项」里的悬停子菜单（注册表动词 + 进程内 COM）
$clsid = '{7F3A2C1E-9B4D-4E21-8C6A-5D0B1E2F3A44}'
$iconPath = Join-Path $install 'hishare-mono.ico'
foreach ($root in @('HKCU\Software\Classes\*\shell\HiShare', 'HKCU\Software\Classes\Directory\shell\HiShare')) {
    reg add $root /ve /t REG_SZ /d '华为分享' /f | Out-Null
    reg add $root /v Icon /t REG_SZ /d $iconPath /f | Out-Null
    reg add $root /v MultiSelectModel /t REG_SZ /d Player /f | Out-Null
    reg add $root /v ExplorerCommandHandler /t REG_SZ /d $clsid /f | Out-Null
}
"已写入注册表动词（更多选项里的子菜单）"

Get-AppxPackage -Name $pkgName -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue
Add-AppxPackage -Register (Join-Path $pkgDir 'AppxManifest.xml') -ExternalLocation (Join-Path $pkgDir 'payload')
"已注册包: $pkgName"

# 4) 供 DLL 找到主程序 / 单色图标（CLSID 由包注册，这里只补 exe 路径）
$clsid = '{7F3A2C1E-9B4D-4E21-8C6A-5D0B1E2F3A44}'
$dllInstalled = Join-Path $install 'hishare_shell.dll'
$registered = $false
foreach ($hive in @('HKLM', 'HKCU')) {
    $key = "${hive}\Software\Classes\CLSID\$clsid"
    reg add $key /ve /t REG_SZ /d 'HiShare 华为分享' /f 2>$null | Out-Null
    reg add "$key\InprocServer32" /ve /t REG_SZ /d $dllInstalled /f 2>$null | Out-Null
    reg add "$key\InprocServer32" /v ThreadingModel /t REG_SZ /d Apartment /f 2>$null | Out-Null
    $probe = reg query "$key\InprocServer32" /ve 2>$null
    if ($LASTEXITCODE -eq 0 -and $probe) {
        "已注册进程内 COM（$hive）: $dllInstalled"
        $registered = $true
        break
    }
}
if (-not $registered) { "警告：进程内 COM 注册失败，子菜单可能为空" }

# 4b) 反封送用的 CLSID：Explorer 跨进程取到设备枚举器后，按这个 CLSID 在本进程重建它
$enumClsid = '{7F3A2C1F-9B4D-4E21-8C6A-5D0B1E2F3A45}'
$enumKey = "HKCU\Software\Classes\CLSID\$enumClsid"
reg add $enumKey /ve /t REG_SZ /d 'HiShare 设备枚举器（反封送用）' /f 2>$null | Out-Null
reg add "$enumKey\InprocServer32" /ve /t REG_SZ /d $dllInstalled /f 2>$null | Out-Null
reg add "$enumKey\InprocServer32" /v ThreadingModel /t REG_SZ /d Apartment /f 2>$null | Out-Null
"已注册反封送 CLSID: $dllInstalled"

# 5) 开机自启动指向安装目录
$runValue = '"' + (Join-Path $install 'hishare.exe') + '"'
reg add 'HKCU\Software\Microsoft\Windows\CurrentVersion\Run' /v HiShare /t REG_SZ /d $runValue /f | Out-Null

# 5b) 开始菜单快捷方式（每用户；不建桌面图标、不建任务栏固定项）
$shortcutPath = Join-Path ([Environment]::GetFolderPath('Programs')) 'HiShare.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = Join-Path $install 'hishare.exe'
$shortcut.WorkingDirectory = $install
$shortcut.IconLocation = (Join-Path $install 'hishare.exe') + ',0'
$shortcut.Description = 'HiShare —— 与鸿蒙手机 / iPad 互传文件'
$shortcut.Save()
"已创建开始菜单快捷方式: $shortcutPath"

# 5b) 开始菜单快捷方式（每用户；不建桌面图标、不建任务栏固定项）
$shortcutPath = Join-Path ([Environment]::GetFolderPath('Programs')) 'HiShare.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = Join-Path $install 'hishare.exe'
$shortcut.WorkingDirectory = $install
$shortcut.IconLocation = (Join-Path $install 'hishare.exe') + ',0'
$shortcut.Description = 'HiShare —— 与鸿蒙手机 / iPad 互传文件'
$shortcut.Save()
"已创建开始菜单快捷方式: $shortcutPath"

# 6) 拉起常驻实例，让它自己写 HKCU\Software\HiShare\Exe
$exePath = Join-Path $install 'hishare.exe'
Start-Process -FilePath $exePath -WorkingDirectory $install
Start-Sleep -Seconds 3

$proc = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exePath }
if ($proc) {
    "常驻实例已启动: pid=$($proc.Id) 内存=$([math]::Round($proc.WorkingSet64/1MB,1))MB"
} else {
    "警告：常驻实例没起来，看 %LOCALAPPDATA%\HiShare\hishare.log"
}
"--- 托盘日志 ---"
Get-Content (Join-Path $env:LOCALAPPDATA 'HiShare\hishare.log') -Tail 4 -ErrorAction SilentlyContinue