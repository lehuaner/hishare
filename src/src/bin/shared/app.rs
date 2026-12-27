use std::io::Write;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use hishare::channel::{Channel, Listener};
use hishare::discovery::{self, Peer};
use hishare::transmit;

/// 启动引导日志：写在 exe 同目录，不受 %LOCALAPPDATA% 权限影响。
/// 托盘无图标、菜单不出现这类"静默失败"就靠它定位。
#[cfg(windows)]
pub fn boot_log(text: &str) {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("startup.log"))
    {
        let _ = writeln!(file, "[{}] {text}", std::process::id());
    }
}

#[cfg(not(windows))]
pub fn boot_log(_text: &str) {}

pub fn run_gui() -> ExitCode {
    #[cfg(windows)]
    boot_log("run_gui 进入");
    #[cfg(windows)]
    silence_stdio();

    let args: Vec<String> = std::env::args().skip(1).collect();
    hishare::trace::init_from_env();
    // 右键菜单点设备后走这里：把文件交给常驻实例，自己立刻退出
    #[cfg(windows)]
    if args.first().map(String::as_str) == Some("share") {
        boot_log("走 share 分支");
        let code = cmd_share(&args[1..]);
        hishare::trace::finish("exit");
        return code;
    }
    // 右键点「华为分享」：把文件交给常驻实例，由它弹出设备列表
    // 右键点「华为分享」：把文件交给常驻实例，由它弹出设备列表
    #[cfg(windows)]
    if args.first().map(String::as_str) == Some("pick") {
        boot_log("走 pick 分支");
        let code = cmd_pick(&args[1..]);
        hishare::trace::finish("exit");
        return code;
    }
    let code = cmd_tray(&args);
    #[cfg(windows)]
    boot_log(&format!("cmd_tray 返回 {code:?}"));
    hishare::trace::finish("exit");
    code
}

pub fn run_cli() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    hishare::trace::init_from_env();
    let code = match args.get(1).map(String::as_str) {
        Some("discover") => cmd_discover(&args[2..]),
        Some("send") => cmd_send(&args[2..]),
        Some("serve") => cmd_serve(&args[2..]),
        Some("listen") => cmd_listen(&args[2..]),
        Some("device") => cmd_device(&args[2..]),
        Some("label") => cmd_label(&args[2..]),
        Some("menu") => cmd_menu(&args[2..]),
        Some("quit") => cmd_quit(&args[2..]),
        Some("quit") => cmd_quit(&args[2..]),
        Some("autostart") => cmd_autostart(&args[2..]),
        Some("-h") | Some("--help") | Some("help") => {
            usage();
            ExitCode::SUCCESS
        }

        None | Some("tray") => {
            eprintln!("[提示] 图形界面请用 hishare.exe（双击或不带参数运行）。");
            usage();
            ExitCode::from(2)
        }
        Some(other) => {
            eprintln!("未知子命令：{other}");
            usage();
            ExitCode::from(2)
        }
    };
    hishare::trace::finish("exit");
    code
}


/// 右键菜单的落地端：`hishare.exe share --device <id> <文件...>`
///
/// 多选时资源管理器给每个文件各起一个进程，这里按合批窗口归并，
/// 保证一次分享只产生一个传输会话。
#[cfg(windows)]
fn cmd_share(args: &[String]) -> ExitCode {
    let mut device = String::new();
    let mut files: Vec<String> = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--device" | "-d" => device = iter.next().cloned().unwrap_or_default(),
            other => {
                if !other.is_empty() && !other.starts_with("--") {
                    files.push(other.to_string());
                }
            }
        }
    }
    if device.is_empty() || files.is_empty() {
        return ExitCode::from(2);
    }

    let Some(batch) = hishare::share_queue::collect(files) else {
        // 别的进程已经替这一批文件负责发送了
        return ExitCode::SUCCESS;
    };

    let request = serde_json::json!({
        "cmd": "send",
        "target": device,
        "files": batch,
    })
    .to_string();

    let reply = hishare::ipc::call(&request, 800).or_else(|| {
        // 常驻实例没起来：把它拉起来再试一次
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
        std::thread::sleep(Duration::from_millis(900));
        hishare::ipc::call(&request, 1500)
    });

    match reply {
        Some(text) if text.contains(r#""ok":true"#) => ExitCode::SUCCESS,
        Some(text) => {
            hishare::tray::alert("华为分享", &format!("发送失败：{text}"));
            ExitCode::from(1)
        }
        None => {
            hishare::tray::alert(
                "华为分享",
                "没有连上 HiShare 后台。请先双击 hishare.exe 让它在托盘里运行。",
            );
            ExitCode::from(1)
        }
    }
}

/// 右键「华为分享」的入口：`hishare.exe pick <文件...>`
///
/// 把文件清单转给常驻实例，由它（有窗口、有最新设备表）在鼠标位置弹出
/// 设备列表；用户选了哪台就直接发过去。这里自己不做菜单，避免再起进程
/// 建窗口，也保证看到的就是"此刻在线"的设备。
#[cfg(windows)]
fn cmd_pick(args: &[String]) -> ExitCode {
    let files: Vec<String> = args
        .iter()
        .filter(|a| !a.is_empty() && !a.starts_with("--"))
        .cloned()
        .collect();
    if files.is_empty() {
        return ExitCode::from(2);
    }

    let request = serde_json::json!({
        "cmd": "pick",
        "files": files,
    })
    .to_string();

    let reply = hishare::ipc::call(&request, 2500).or_else(|| {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
        std::thread::sleep(Duration::from_millis(1200));
        hishare::ipc::call(&request, 2500)
    });

    match reply {
        // 用户点了空白处取消：静默退出，别弹框
        Some(text) if text.contains("cancelled") => ExitCode::SUCCESS,
        Some(text) if text.contains(r#""ok":true"#) => ExitCode::SUCCESS,
        Some(text) => {
            hishare::tray::alert("华为分享", &format!("发送失败：{text}"));
            ExitCode::from(1)
        }
        None => {
            hishare::tray::alert(
                "华为分享",
                "没有连上 HiShare 后台，请先双击 hishare.exe 让它待在托盘里。",
            );
            ExitCode::from(1)
        }
    }
}

/// 改本机在手机上的身份（名字 / 类型 / osType）
///
/// 手机端把你显示成 "Mac"，是因为它按广播里的 type + osType 渲染图标和文字；
/// 这里把这两组数字开放出来，配标签预设，不用改代码就能试出手机认哪个。
fn cmd_device(args: &[String]) -> ExitCode {
    let mut profile = hishare::config::profile();
    if args.is_empty() {
        println!("{profile:#?}");
        println!("\n用法:");
        println!("  hishare-cli device --name 我的Windows --type 12 --os 2 --abl 8 --btype 5");
        println!("  hishare-cli device --preset windows");
        println!("\n预设: windows(12/2) mac(12/1) phone(14/0) tablet(17/0)");
        return ExitCode::SUCCESS;
    }
    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        let value = args.get(i + 1).cloned().unwrap_or_default();
        match key {
            "--name" | "-n" => profile.name = value.clone(),
            "--type" | "-t" => profile.device_type = value.parse().unwrap_or(profile.device_type),
            "--os" => profile.os_type = value.parse().unwrap_or(profile.os_type),
            "--abl" => profile.abl = value.parse().unwrap_or(profile.abl),
            "--btype" => profile.b_type = value.parse().unwrap_or(profile.b_type),
            "--preset" => match value.as_str() {
                "windows" => {
                    profile.device_type = 12;
                    profile.os_type = 2;
                    profile.abl = 8;
                }
                "mac" => {
                    profile.device_type = 12;
                    profile.os_type = 1;
                    profile.abl = 8;
                }
                "phone" => {
                    profile.device_type = 14;
                    profile.os_type = 0;
                    profile.abl = 31;
                }
                "tablet" => {
                    profile.device_type = 17;
                    profile.os_type = 0;
                    profile.abl = 31;
                }
                other => {
                    eprintln!("未知预设：{other}");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!("未知参数：{other}");
                return ExitCode::from(2);
            }
        }
        i += 2;
    }
    match hishare::config::set_profile(&profile) {
        Ok(()) => {
            println!("已保存：{profile:#?}");
            println!("重启托盘程序后广播生效。");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("保存失败：{e}");
            ExitCode::from(1)
        }
    }
}

/// 给设备起标签，替代手机自报的名字
fn cmd_label(args: &[String]) -> ExitCode {
    let Some(key) = args.first() else {
        let labels = hishare::config::labels();
        if labels.is_empty() {
            println!("还没有自定义标签。");
        } else {
            println!("已设置的标签：");
            for (k, v) in labels {
                println!("  {k} = {v}");
            }
        }
        println!("\n用法: hishare-cli label 192.168.1.23 我的手机");
        println!("      hishare-cli label 192.168.1.23        （清空）");
        return ExitCode::SUCCESS;
    };
    let label = args.get(1).cloned().unwrap_or_default();
    match hishare::config::set_label(key, &label) {
        Ok(()) => {
            if label.trim().is_empty() {
                println!("已清除 {key} 的标签");
            } else {
                println!("{key} 现在显示为「{label}」");
            }
            println!("菜单会在一秒内自动刷新。");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("保存失败：{e}");
            ExitCode::from(1)
        }
    }
}

/// 安装 / 卸载 / 立即刷新右键菜单
fn cmd_menu(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("remove") | Some("uninstall") => {
            hishare::menu::remove_all();
            println!("已从资源管理器右键菜单移除「华为分享」。");
        }
        Some("sync") | None => {
            let items = hishare::menu::items_from_peers();
            hishare::menu::sync(&items);
            println!("已写入 {} 个设备条目。", items.len());
            println!("右键任意文件 →「华为分享」→ 悬停展开设备列表。");
        }
        Some(other) => {
            eprintln!("未知动作：{other}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

/// 退出常驻实例：`hishare-cli quit`
fn cmd_quit(_args: &[String]) -> ExitCode {
    match hishare::ipc::call(r#"{"cmd":"quit"}"#, 1500) {
        Some(_) => {
            println!("已通知常驻实例退出。");
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("没有找到正在运行的 HiShare。");
            ExitCode::from(1)
        }
    }
}

/// 开机自启动开关。
///
/// 右键菜单里"一定有设备"的前提是常驻实例在跑；没起来时菜单只能列出空。
/// `hishare-cli autostart on|off|status`
fn cmd_autostart(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("on") | Some("enable") => match hishare::autostart::set_enabled(true) {
            Ok(()) => {
                println!("已开启开机自启动。");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("开启失败：{e}");
                ExitCode::from(1)
            }
        },
        Some("off") | Some("disable") => match hishare::autostart::set_enabled(false) {
            Ok(()) => {
                println!("已关闭开机自启动。");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("关闭失败：{e}");
                ExitCode::from(1)
            }
        },
        None | Some("status") => {
            println!("开机自启动：{}", hishare::autostart::menu_label(hishare::autostart::status()));
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("未知动作：{other}（可用 on / off / status）");
            ExitCode::from(2)
        }
    }
}

#[cfg(windows)]
fn silence_stdio() {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{
        SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open("NUL") {

        let handle = file.into_raw_handle();
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, handle);
            SetStdHandle(STD_ERROR_HANDLE, handle);
        }
    }
}

fn usage() {
    println!(
        r#"HiShare —— 华为分享协议实现（同时支持鸿蒙手机 / 鸿蒙 7 与 iPad / iPhone）

命令行用法（hishare-cli.exe）:
  hishare-cli discover [--seconds N]        扫描局域网设备（默认 12 秒）
  hishare-cli send --to <IP[:端口]> <文件...>
  hishare-cli send --to-all <文件...>       发给所有"现在会接收"的设备（自动跳过关了华为分享的）
  hishare-cli serve [--dest 目录] [--name 名称] [--port 5684] [--no-discovery]
  hishare-cli listen [--dest 目录] [--port 0]

图形界面请双击 hishare.exe（不带参数）；它不接收命令行子命令。

发送选项:
  --name <名称>     对端看到的本机名字（send 默认 "Windows PC"；
                    serve / 图形界面 默认取计算机名 COMPUTERNAME）

环境变量:
  HISHARE_CONFIRM=0     接收时自动接受、不弹确认框（默认弹框询问）
  HISHARE_CONFIRM_EOF_CLOSE=0  对端断开时不立即判拒绝，照旧等满 30 秒
  HISHARE_CHUNK=<字节>  分块大小（默认 65485 字节，整帧上限 65535；512~65485）
  HISHARE_IDLE_SECS=<秒> 接收端判定"对方掉线"的空闲阈值（默认 8，最小 5）
  HISHARE_TRACE=1       把会话采集写到 程序目录\sessions
  HISHARE_DEBUG=1       打印每帧级别的收发日志
"#
    );
}

fn flag_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().map(String::as_str);
        }
        if let Some(rest) = a.strip_prefix(&format!("{name}=")) {
            return Some(rest);
        }
    }
    None
}

fn foreign_peer(peer: &str) -> bool {
    match peer.parse::<Ipv4Addr>() {
        Ok(ip) => !hishare::net::allows(ip),
        Err(_) => false,
    }
}

fn long_ago(secs: u64) -> Instant {
    Instant::now()
        .checked_sub(Duration::from_secs(secs))
        .unwrap_or_else(Instant::now)
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Windows PC".to_string())
}

fn default_dest() -> PathBuf {
    hishare::config::current()
}

fn scan(seconds: u64, quiet: bool) -> std::result::Result<Vec<Peer>, String> {
    let socket = discovery::DiscoverySocket::bind().map_err(|e| {
        format!(
            "无法绑定发现端口（UDP {}）：{e}\n  \
             · 是不是已经有一个 hishare 在跑？同端口只能有一个 —— 先退出托盘再扫描；\n  \
             · 或者被防火墙 / 安全软件占用。",
            discovery::PORT
        )
    })?;
    let identity = match transmit::load_or_create_identity(None) {
        Ok(private) => hishare::crypto::public_der(&private)
            .map(|der| hishare::identity_v2(&der).unwrap_or_default())
            .unwrap_or_default(),
        Err(_) => String::new(),
    };
    let mut lans = hishare::net::lans();
    if lans.is_empty() {
        return Err("没有可用的局域网网卡，请先连上 Wi-Fi 或网线".to_string());
    }

    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut peers: Vec<Peer> = Vec::new();
    let mut sent = 0usize;
    let mut last = long_ago(10);
    while Instant::now() < deadline {
        if last.elapsed() >= Duration::from_millis(900) {
            lans = hishare::net::lans();
            let profile = hishare::config::profile();
            for nic in &lans {
                let ip = nic.ip.to_string();
                let beacon =
                    discovery::discovery_beacon(&ip, discovery::PORT, &identity, &profile, true);
                let harmony = discovery::advertisement_query_harmony(
                    &ip,
                    discovery::PORT,
                    &identity,
                    &profile,
                );
                if socket.send(nic.broadcast, &beacon).is_ok() {
                    sent += 1;
                }
                let _ = socket.send(nic.broadcast, &harmony);
            }
            last = Instant::now();
        }
        let Some((host, data)) = socket.recv() else { continue };
        if let Ok((peer, confirmable, message_id)) =
            discovery::parse_discovery_beacon(&data, &host, &lans)
        {
            if confirmable {
                let _ = socket.transmit(&host, &discovery::discovery_ack(message_id));
            }

            if peers
                .iter()
                .any(|p| p.host == peer.host || (!peer.id.is_empty() && p.id == peer.id))
            {
                continue;
            }
            if !quiet {
                let note = if peer.accepts { "" } else { "  ← 对方未允许接收" };

                let tag = if peer.id.is_empty() {
                    "  [无设备标识]".to_string()
                } else {
                    format!("  [id {}]", hishare::peers::short_id(&peer.id))
                };
                println!(
                    "发现: {} ({}, {}) @ {}:{}{}{}",
                    peer.name, peer.brand, peer.kind, peer.host, peer.port, tag, note
                );
            }
            peers.push(peer);
        }
    }
    if sent == 0 {
        return Err("广播一个包都没发出去（检查防火墙或网卡状态）".to_string());
    }
    Ok(peers)
}

fn cmd_discover(args: &[String]) -> ExitCode {
    let seconds: u64 = flag_value(args, "--seconds")
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    println!("本机地址: {}", hishare::net::text());
    println!("扫描中（{seconds} 秒）...\n");

    let peers = match scan(seconds, false) {
        Ok(peers) => peers,
        Err(e) => {
            eprintln!("[错误] {e}");
            return ExitCode::from(1);
        }
    };
    if peers.is_empty() {
        println!("\n没有发现设备。请确认对端已打开「华为分享 / 鸿蒙星河互联」且与本机同一 Wi-Fi。");
        return ExitCode::from(1);
    }
    println!("\n共发现 {} 台设备", peers.len());
    ExitCode::SUCCESS
}

fn cmd_send(args: &[String]) -> ExitCode {
    let files = match send_files(args) {
        Ok(files) => files,
        Err(code) => return code,
    };
    let display_name = flag_value(args, "--name").unwrap_or("Windows PC");

    if args.iter().any(|a| a == "--to-all") {
        return send_to_all(&files, display_name);
    }
    let (ip, port) = match send_target(args) {
        Ok(target) => target,
        Err(code) => return code,
    };
    send_to_one(&files, display_name, &ip, port)
}

fn send_files(args: &[String]) -> std::result::Result<Vec<PathBuf>, ExitCode> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut missing: Vec<&String> = Vec::new();
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }

        if matches!(a.as_str(), "--to" | "--name") {
            skip_next = true;
            continue;
        }
        if a.starts_with("--") {
            continue;
        }
        let path = PathBuf::from(a);
        if path.exists() {
            files.push(path);
        } else {
            missing.push(a);
        }
    }
    if !missing.is_empty() {
        let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        eprintln!("[错误] 文件不存在：{}", list.join("、"));
        return Err(ExitCode::from(1));
    }
    if files.is_empty() {
        eprintln!("[错误] 没有指定要发送的文件");
        return Err(ExitCode::from(1));
    }
    Ok(files)
}

fn send_target(args: &[String]) -> std::result::Result<(String, u16), ExitCode> {
    let Some(target) = flag_value(args, "--to") else {
        eprintln!("[错误] 需要 --to <IP[:端口]>，或 --to-all");
        return Err(ExitCode::from(1));
    };
    if let Some((ip, port)) = target.rsplit_once(':') {
        return match port.parse::<u16>() {
            Ok(port) => Ok((ip.to_string(), port)),
            Err(_) => {
                eprintln!("[错误] 端口无效");
                Err(ExitCode::from(1))
            }
        };
    }

    println!("未指定端口，正在向 {target} 扫描端口...");
    let found = match scan(8, true) {
        Ok(peers) => peers.into_iter().find(|p| p.host == target),
        Err(e) => {
            eprintln!("[错误] {e}");
            return Err(ExitCode::from(1));
        }
    };
    match found {
        Some(peer) if peer.port > 0 => {
            println!("对端端口: {}", peer.port);
            Ok((target.to_string(), peer.port))
        }
        _ => {
            eprintln!("[错误] 8 秒内没扫到 {target}，请确认对端已打开分享面板");
            Err(ExitCode::from(1))
        }
    }
}

fn send_to_all(files: &[PathBuf], display_name: &str) -> ExitCode {
    println!("扫描设备（10 秒）...");
    let peers = match scan(10, false) {
        Ok(peers) => peers,
        Err(e) => {
            eprintln!("[错误] {e}");
            return ExitCode::from(1);
        }
    };
    if peers.is_empty() {
        eprintln!("[错误] 没有发现任何设备");
        return ExitCode::from(1);
    }

    let found = peers.len();
    let (targets, skipped): (Vec<_>, Vec<_>) = peers.into_iter().partition(|p| p.accepts);
    for p in &skipped {
        println!(
            "[跳过] {}（{}:{}）：对方未允许接收（关了分享，或只接收已分享设备）",
            p.name, p.host, p.port
        );
    }
    if targets.is_empty() {
        eprintln!(
            "[错误] 发现 {found} 台设备，但没有一台现在会接收（都关了华为分享，或没把本机加进允许列表）"
        );
        eprintln!("       如果刚在设备上打开华为分享，等 1~2 秒再试");
        return ExitCode::from(1);
    }

    let files: Vec<PathBuf> = files.to_vec();
    let display = display_name.to_string();
    let handles: Vec<_> = targets
        .into_iter()
        .map(|peer| {
            let files = files.clone();
            let display = display.clone();
            std::thread::spawn(move || {
                hishare::progress::set_target(&peer.name);
                let tag = peer.name.clone();
                let log = move |line: &str| println!("  [{}] {line}", tag);
                let r = hishare::outbound::transmit(&peer.host, peer.port, &files, &display, &log);
                (peer, r)
            })
        })
        .collect();

    let mut failed = 0;
    for h in handles {
        match h.join() {
            Ok((peer, Ok(report))) => println!(
                "[完成] {}（{}:{}）{} 个文件，{:.1} MB",
                peer.name,
                peer.host,
                peer.port,
                report.files.len(),
                report.bytes as f64 / 1048576.0
            ),
            Ok((peer, Err(e))) => {
                failed += 1;
                println!(
                    "[失败] {}（{}:{}）{}",
                    peer.name,
                    peer.host,
                    peer.port,
                    e.user_message()
                );
            }
            Err(_) => {
                failed += 1;
                println!("[失败] 发送线程异常退出");
            }
        }
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn send_to_one(files: &[PathBuf], display_name: &str, ip: &str, port: u16) -> ExitCode {
    let total: u64 = files
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    println!(
        "待发送 {} 个文件，共 {:.1} MB → {ip}:{port}",
        files.len(),
        total as f64 / 1048576.0
    );

    let target = hishare::peers::name_for_host(ip).unwrap_or_else(|| ip.to_string());
    hishare::progress::set_target(&target);
    let log = |line: &str| println!("  {line}");
    match hishare::outbound::transmit(ip, port, files, display_name, &log) {
        Ok(report) => {
            println!(
                "\n[完成] 已发送 {} 个文件，{:.1} MB",
                report.files.len(),
                report.bytes as f64 / 1048576.0
            );
            for name in &report.files {
                println!("  {name}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("\n[失败] {}", e.user_message());
            if e.retryable() {
                eprintln!("  网络或对方状态不稳定，可以再发一次");
            }
            if hishare::env::present("HISHARE_DEBUG") {
                eprintln!("  详情：{e}");
            }
            ExitCode::from(1)
        }
    }
}

fn cmd_listen(args: &[String]) -> ExitCode {
    let port: u16 = flag_value(args, "--port")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let dest = flag_value(args, "--dest")
        .map(PathBuf::from)
        .unwrap_or_else(default_dest);
    let listener = match Listener::bind("0.0.0.0", port) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[错误] {e}");
            return ExitCode::from(1);
        }
    };
    println!("监听 0.0.0.0:{}（所有网卡），等待连接（一次）...", listener.port);

    let mut channel = match listener.accept(Duration::from_secs(300)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[错误] {e}");
            return ExitCode::from(1);
        }
    };
    if foreign_peer(channel.peer()) {
        eprintln!("[拒绝] {} 不在本机网段", channel.peer());
        return ExitCode::from(1);
    }
    println!("来自 {} 的连接", channel.peer());
    let Ok(private) = transmit::load_or_create_identity(None) else {
        eprintln!("[错误] 身份密钥加载失败");
        return ExitCode::from(1);
    };
    serve_one(&mut channel, &private, &dest, &default_device_name(), true)
}

struct ServeConfig {
    name: String,
    port: u16,
    no_discovery: bool,
    explicit_dest: Option<PathBuf>,
}

impl ServeConfig {
    fn dest(&self) -> PathBuf {
        self.explicit_dest.clone().unwrap_or_else(default_dest)
    }
}

struct ActivePermit(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl ActivePermit {
    fn acquire(counter: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> Self {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(counter.clone())
    }
}

impl Drop for ActivePermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

fn serve_config(args: &[String]) -> std::result::Result<ServeConfig, String> {
    Ok(ServeConfig {
        name: flag_value(args, "--name")
            .map(str::to_string)
            .unwrap_or_else(default_device_name),
        port: flag_value(args, "--port")
            .and_then(|s| s.parse().ok())
            .unwrap_or(discovery::PORT),
        no_discovery: args.iter().any(|a| a == "--no-discovery"),
        explicit_dest: flag_value(args, "--dest").map(PathBuf::from),
    })
}

fn run_service(cfg: ServeConfig) -> std::result::Result<(), String> {

    let initial_dest = cfg.dest();
    let private = transmit::load_or_create_identity(None)
        .map_err(|_| "身份密钥加载失败".to_string())?;
    let public_der = hishare::crypto::public_der(&private).unwrap_or_default();
    let identity = hishare::identity_v2(&public_der).unwrap_or_default();

    let listener = Listener::bind("0.0.0.0", cfg.port)
        .map_err(|e| format!("TCP 监听失败: {e}"))?;

    if let Err(e) = std::fs::create_dir_all(&initial_dest) {
        return Err(format!("创建保存目录失败: {e}"));
    }

    if !cfg.no_discovery {
        // 右键菜单跟着设备表实时同步：先写一次，再挂监听
        hishare::menu::sync(&hishare::menu::items_from_peers());
        hishare::menu::spawn_watcher();
        spawn_advertiser(identity, cfg.name.clone());
    }

    log_line(&format!(
        "[监听] 0.0.0.0:{} 就绪（所有网卡，每条连接独立处理）",
        listener.port
    ));

    let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    const MAX_CONCURRENT: usize = 16;

    loop {
        let mut channel = match listener.accept(Duration::from_secs(3600)) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let peer = channel.peer().to_string();

        if foreign_peer(&peer) {
            if should_log(&peer, "foreign", Duration::from_secs(30)) {
                log_line(&format!("[拒绝] {peer} 不在本机网段"));
            }
            continue;
        }

        if active.load(std::sync::atomic::Ordering::Relaxed) >= MAX_CONCURRENT {
            log_line(&format!("[忽略] {peer} 连接过多，本轮跳过"));
            continue;
        }

        let dest = cfg.dest();
        let name = cfg.name.clone();
        let key = private.clone();

        let permit = ActivePermit::acquire(&active);

        let spawned = std::thread::Builder::new()
            .name("hishare-serve".to_string())
            .spawn(move || {
                let _permit = permit;
                // 连接结果统一在 serve_one 里按性质记录：
                // 后台回连探测 → 「[探测]」（30 分钟最多一条）
                // 真正的会话   → 「[连接] … 会话开始」
                // 真正的错误   → 「[握手失败] …: 原因」
                let _ = serve_one(&mut channel, &key, &dest, &name, true);
            });
        if let Err(e) = spawned {

            log_line(&format!("[错误] 无法创建接收线程：{e}"));
        }
    }
}

fn should_log(peer: &str, kind: &str, window: Duration) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static MAP: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{kind}|{peer}");
    let mut guard = match map.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };

    guard.retain(|_, at| at.elapsed() < Duration::from_secs(600));
    if guard.len() > 512 {
        guard.retain(|_, at| at.elapsed() < Duration::from_secs(60));
    }
    match guard.get(&key) {
        Some(at) if at.elapsed() < window => false,
        _ => {
            guard.insert(key, Instant::now());
            true
        }
    }
}

fn log_line(text: &str) {
    eprintln!("{text}");
    #[cfg(windows)]
    hishare::tray::log_line(text);
}

#[cfg(windows)]
fn cmd_tray(args: &[String]) -> ExitCode {
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let cfg = match serve_config(args) {
        Ok(c) => c,
        Err(e) => {
            hishare::tray::alert("HiShare", &e);
            return ExitCode::from(1);
        }
    };

    let mutex_name: Vec<u16> = format!("Local\\HiShareTray.v3.{}\0", cfg.port)
        .encode_utf16()
        .collect();
    let guard = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };

    let already_running =
        unsafe { windows_sys::Win32::Foundation::GetLastError() } == 183;
    boot_log(&format!(
        "互斥体 guard_null={} already_running={already_running} port={}",
        guard.is_null(),
        cfg.port
    ));
    if !guard.is_null() && already_running {

        // 已经在跑了：不要弹带标题栏的对话框（用户明确不要多余窗口），
        // 直接把边缘设备球叫出来，然后安静退出。
        hishare::tray::poke_running_instance();
        boot_log("判定为已在运行，已唤起设备球，退出");
        return ExitCode::from(0);
    }

    hishare::tray::enable_dpi_awareness();
    boot_log("DPI 就绪");
    hishare::ipc::serve();
    boot_log("IPC 线程已起");
    let dest_text = cfg.dest().display().to_string();
    hishare::tray::set_context(&cfg.name, &dest_text, &hishare::net::text());
    boot_log("托盘上下文已设置");

    std::thread::spawn(move || {
        if let Err(e) = run_service(cfg) {
            hishare::tray::log_line(&format!("服务启动失败: {e}"));
            hishare::tray::alert("启动失败", &e);
            std::process::exit(1);
        }
    });

    // 屏幕四边的设备球感应条（拖文件到边缘才展开）
    hishare::balls::install();
    boot_log("设备球已安装");
    // 未拖拽文件时不自动弹出设备球（冷启动保持隐藏；托盘已恢复默认显示，双击托盘可手动唤起）
    boot_log("设备球待机隐藏（仅真实文件拖入边缘展开）");

    let code = hishare::tray::run_loop();
    boot_log(&format!("消息循环结束 code={code}"));
    ExitCode::from(code as u8)
}

#[cfg(not(windows))]
fn cmd_tray(_args: &[String]) -> ExitCode {
    eprintln!("[错误] 托盘只支持 Windows；请用 `serve` 子命令在终端里常驻");
    ExitCode::from(1)
}

fn cmd_serve(args: &[String]) -> ExitCode {
    let cfg = match serve_config(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[错误] {e}");
            return ExitCode::from(1);
        }
    };
    let dest = cfg.dest();
    println!("HiShare 接收服务");
    println!("  名称   : {}", cfg.name);
    println!("  保存到 : {}", dest.display());
    println!("  监听   : 0.0.0.0:{}（所有网卡）", cfg.port);
    println!("  本机   : {}", hishare::net::text());
    if let Some(p) = hishare::trace::current_path() {
        println!("  采集   : {}", p.display());
    }
    println!("  按 Ctrl+C 退出\n");

    match run_service(cfg) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[错误] {e}");
            ExitCode::from(1)
        }
    }
}

fn broadcast_text(lans: &[hishare::net::Nic]) -> String {
    if lans.is_empty() {
        return "（没有可用网卡）".to_string();
    }
    lans.iter()
        .map(|nic| nic.broadcast.to_string())
        .collect::<Vec<_>>()
        .join("、")
}

fn spawn_advertiser(identity: String, name: String) {
    let socket = match discovery::DiscoverySocket::bind() {
        Ok(socket) => socket,
        Err(e) => {
            log_line(&format!(
                "[发现] 绑定 UDP {} 失败：{e}（本次不做广播，设备可能发现不了本机）",
                discovery::PORT
            ));
            return;
        }
    };
    let rx = match socket.try_clone() {
        Ok(rx) => rx,
        Err(e) => {
            log_line(&format!("[发现] 复制 UDP 句柄失败：{e}（本次不做广播）"));
            return;
        }
    };

    let rx_identity = identity.clone();
    std::thread::spawn(move || receive_loop(rx, rx_identity));
    std::thread::spawn(move || advertise_loop(socket, identity, name));
}

/// 收包线程：只负责收、应答、登记。永远不睡在广播节拍上，
/// 手机一发广播就能被接住，从而实现"亮屏即出现"。
fn receive_loop(socket: discovery::DiscoverySocket, identity: String) {
    let mut lans = hishare::net::lans();
    let mut lans_at = Instant::now();
    let mut last_answer: Vec<(String, Instant)> = Vec::new();
    let mut seen_hosts: Vec<String> = Vec::new();

    loop {
        if lans_at.elapsed() >= Duration::from_secs(10) {
            lans = hishare::net::lans();
            lans_at = Instant::now();
        }

        let Some((host, data)) = socket.recv() else {
            continue;
        };
        let Ok(src) = host.parse::<Ipv4Addr>() else {
            continue;
        };
        if lans.iter().any(|nic| nic.ip == src) || !discovery::is_discovery_packet(&data) {
            continue;
        }
        let Ok((peer, confirmable, message_id)) =
            discovery::parse_discovery_beacon(&data, &host, &lans)
        else {
            continue;
        };
        if !peer.id.is_empty() && peer.id == identity {
            continue;
        }
        if confirmable {
            let _ = socket.transmit(&host, &discovery::discovery_ack(message_id));
        }
        hishare::peers::upsert(
            &peer.id,
            &peer.name,
            &peer.host,
            peer.port,
            &peer.kind,
            peer.accepts,
        );

        if !seen_hosts.iter().any(|h| *h == peer.host) {
            if seen_hosts.len() >= 32 {
                seen_hosts.remove(0);
            }
            seen_hosts.push(peer.host.clone());
            if peer.id.is_empty() {
                log_line(&format!(
                    "[发现] {} ({}) @ {}:{} 无设备标识",
                    peer.name, peer.kind, peer.host, peer.port
                ));
            } else {
                log_line(&format!(
                    "[发现] {} ({}) @ {}:{} id={}",
                    peer.name,
                    peer.kind,
                    peer.host,
                    peer.port,
                    hishare::peers::short_id(&peer.id)
                ));
            }
        }

        let due = last_answer
            .iter()
            .find(|(h, _)| *h == host)
            .map(|(_, at)| at.elapsed() >= Duration::from_secs(2))
            .unwrap_or(true);
        if !due {
            continue;
        }
        if let Some(slot) = last_answer.iter_mut().find(|(h, _)| *h == host) {
            slot.1 = Instant::now();
        } else {
            if last_answer.len() > 64 {
                last_answer.remove(0);
            }
            last_answer.push((host.clone(), Instant::now()));
        }
        if let Some(nic) = lans.iter().find(|nic| nic.contains(src)) {
            let me = nic.ip.to_string();
            let profile = hishare::config::profile();
            let answer =
                discovery::discovery_beacon(&me, discovery::PORT, &identity, &profile, false);
            let _ = socket.transmit(&host, &answer);
        }
    }
}

/// 广播线程：常态按节拍广播；一旦被催办（右键菜单、浮窗、托盘）
/// 立刻插播一轮广播 + 查询，并在窗口期内提速，实现"进菜单即为最新"。
fn advertise_loop(socket: discovery::DiscoverySocket, identity: String, name: String) {
    let _ = &name;
    let mut lans = hishare::net::lans();
    let mut shown = hishare::net::text();
    log_line(&format!(
        "[发现] 监听 0.0.0.0:{}，网卡 {}，广播发往 {}",
        discovery::PORT,
        shown,
        broadcast_text(&lans)
    ));

    let mut profile = hishare::config::profile();
    let mut last_broadcast = long_ago(10);
    let mut last_query = long_ago(60);
    let mut last_failures = 0usize;
    let mut boost_until: Option<Instant> = None;

    loop {
        let radar = hishare::config::radar();
        let boost = boost_until.map(|t| t > Instant::now()).unwrap_or(false);
        let beat = Duration::from_millis(if boost { 150 } else { radar.broadcast_ms });
        let query_every = Duration::from_millis(if boost { 150 } else { radar.query_ms });

        let send_broadcast = last_broadcast.elapsed() >= beat;
        let send_query = last_query.elapsed() >= query_every;

        if send_broadcast {
            lans = hishare::net::lans();
            let now = hishare::net::text();
            if now != shown {
                log_line(&format!(
                    "[发现] 网卡变为 {now}，广播发往 {}",
                    broadcast_text(&lans)
                ));
                shown = now;
            }

            let mut failures = 0usize;
            for nic in &lans {
                let be = nic.ip.to_string();
                let beacon =
                    discovery::discovery_beacon(&be, discovery::PORT, &identity, &profile, true);
                if socket.send(nic.broadcast, &beacon).is_err() {
                    failures += 1;
                }
            }
            if failures != last_failures {
                if failures > 0 {
                    log_line(&format!(
                        "[发现] {failures} 块网卡的广播发不出去（检查防火墙或网卡状态）"
                    ));
                } else {
                    log_line("[发现] 广播已恢复");
                }
                last_failures = failures;
            }
            last_broadcast = Instant::now();
        }

        if send_query {
            for nic in &lans {
                let be = nic.ip.to_string();
                let query = discovery::advertisement_query_harmony(
                    &be,
                    discovery::PORT,
                    &identity,
                    &profile,
                );
                let _ = socket.send(nic.broadcast, &query);
            }
            last_query = Instant::now();
        }

        if send_broadcast || send_query {
            continue;
        }

        let sleep_for = beat
            .saturating_sub(last_broadcast.elapsed())
            .min(query_every.saturating_sub(last_query.elapsed()))
            .max(Duration::from_millis(20));
        if let Some(nudge) = discovery::wait_nudge(sleep_for) {
            profile = hishare::config::profile();
            boost_until = Some(Instant::now() + nudge.window());
            for nic in &lans {
                let be = nic.ip.to_string();
                let query = discovery::advertisement_query_harmony(
                    &be,
                    discovery::PORT,
                    &identity,
                    &profile,
                );
                let _ = socket.send(nic.broadcast, &query);
                let beacon =
                    discovery::discovery_beacon(&be, discovery::PORT, &identity, &profile, true);
                let _ = socket.send(nic.broadcast, &beacon);
            }
            last_query = Instant::now();
            last_broadcast = Instant::now();
        }
    }
}

fn serve_one(
    channel: &mut Channel,
    private: &rsa::RsaPrivateKey,
    dest: &std::path::Path,
    name: &str,
    verbose: bool,
) -> ExitCode {
    let peer = channel.peer().to_string();
    let mut session = match hishare::receive::accept_connection(
        channel,
        private,
        true,
        Duration::from_secs(30),
    ) {
        Ok(s) => s,
        Err(e) => {
            let msg = e.to_string();
            if hishare::receive::is_idle_probe(&msg) {
                // 手机/平板的后台回连探测：不是用户点的「发送」，按探测记录并降频到 30 分钟一条
                if should_log(&peer, "probe", Duration::from_secs(1800)) {
                    log_line(&format!("[探测] {peer} {msg}（已忽略，不影响正常分享）"));
                }
            } else {
                log_line(&format!("[握手失败] {peer}: {msg}"));
            }
            if verbose {
                eprintln!("[拒绝] 握手失败: {msg}");
            }
            return ExitCode::from(1);
        }
    };
    log_line(&format!(
        "[连接] {peer} 会话开始：{} 个文件，{:.1} MB",
        session.file_count,
        session.total_bytes as f64 / 1048576.0
    ));
    println!(
        "[请求] {} 个文件，{:.1} MB（对端 {}）",
        session.file_count,
        session.total_bytes as f64 / 1048576.0,
        session.peer
    );

    let answer = hishare::confirm::ask(
        &session.peer,
        session.file_count,
        session.folders,
        session.total_bytes,
        channel.try_clone_stream().ok(),
    );
    session.accepted = answer.accepted;

    hishare::receive::record_drained(channel, &session, answer.drained);

    match hishare::receive::run_session(
        &session,
        channel,
        dest,
        name,
        Duration::from_secs(600),
    ) {
        Ok(_result) if !session.accepted => {
            println!("[拒绝] 已拒绝本次分享，未接收任何文件");
            ExitCode::SUCCESS
        }
        Ok(result) => {

            println!(
                "[完成] 收到 {} 个文件{}，{:.1} MB",
                result.saved.len(),
                if result.clip.is_some() { " + 1 段文本" } else { "" },
                result.bytes as f64 / 1048576.0
            );
            for path in &result.saved {
                println!("  {}", path.display());
            }
            if let Some(clip) = &result.clip {
                if clip.ok {
                    println!("  [剪贴板] 已复制 {} 个字符（未落盘）", clip.chars);
                } else {
                    println!("  [剪贴板] 未复制：{}", clip.reason);
                }
            }
            let _ = std::io::stdout().flush();

            announce(&session.peer, session.accepted, Some(&result), None);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("[中断] {e}");
            announce(&session.peer, session.accepted, None, Some(&e));
            ExitCode::from(1)
        }
    }
}

fn announce(
    peer: &str,
    accepted: bool,
    result: Option<&hishare::receive::ReceiveResult>,
    err: Option<&hishare::Error>,
) {
    #[cfg(windows)]
    if let Some((title, body)) = hishare::receive::toast_for(peer, accepted, result, err) {
        let saved = result.map(|r| r.saved.as_slice()).unwrap_or(&[]);
        if accepted && err.is_none() && !saved.is_empty() {
            hishare::tray::notify_saved(&title, &body, saved);
        } else {
            hishare::tray::notify(&title, &body);
        }
    }
    #[cfg(not(windows))]
    let _ = (peer, accepted, result, err);
}
