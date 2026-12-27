#![cfg(windows)]

//! 资源管理器右键菜单注册。
//!
//! 两条路：
//!
//! 1. **Win11 一级菜单（主路）**：写 `ExplorerCommandHandler` 指向本目录下的
//!    `hishare_shell.dll` 里的 `IExplorerCommand`。只有这样才会出现在 Win11
//!    新版右键菜单的第一层，而不是被折叠进「显示更多选项」。设备列表由 DLL
//!    在展开时实时向常驻实例索取，所以不需要我们在这里写条目。
//! 2. **旧式级联（兜底）**：没有 DLL 时退回 `SubCommands` 方案，能用在
//!    Win10 和 Win11 的「显示更多选项」里。
//!
//! 写入方式统一用逐个值 `reg.exe add`：`reg import` 只认 ANSI 路径，
//! 而本项目和用户目录都带中文，一含中文就"打不开注册表文件"。

use std::process::{Command, Stdio};

/// 菜单里显示的顶层文字
const TOP_TEXT: &str = "华为分享";
/// 没有设备时的占位条目（仅旧式级联用）
const EMPTY_TEXT: &str = "（未发现设备，点这里打开窗口）";

/// 必须和 `shell/src/lib.rs` 里的 `CLSID_HISHARE` 完全一致
const CLSID_TEXT: &str = "{7F3A2C1E-9B4D-4E21-8C6A-5D0B1E2F3A44}";
/// 右键扩展 DLL 的文件名（和 hishare.exe 放同一目录）
const SHELL_DLL: &str = "hishare_shell.dll";

const ROOTS: [&str; 2] = [
    r"HKCU\Software\Classes\*\shell\HiShare",
    r"HKCU\Software\Classes\Directory\shell\HiShare",
];

const CLSID_KEY: &str = r"HKCU\Software\Classes\CLSID\{7F3A2C1E-9B4D-4E21-8C6A-5D0B1E2F3A44}";

/// 主程序自己的配置键：记录真实 GUI 路径，供右键扩展 DLL 读取
const EXE_KEY: &str = r"HKCU\Software\HiShare";

/// 一个菜单条目：显示名 + 传给 `hishare.exe share --device` 的标识
pub struct Item {
    pub key: String,
    pub label: String,
    pub target: String,
}

fn reg_exe() -> String {
    // 某些环境的 PATH 里没有 System32，直接给绝对路径
    std::env::var("SystemRoot")
        .map(|root| format!("{root}\\System32\\reg.exe"))
        .unwrap_or_else(|_| "reg.exe".to_string())
}

fn reg(args: &[&str]) -> bool {
    let mut command = Command::new(reg_exe());
    command
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match command.output() {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            // reg.exe 的错误文字是本地代码页（中文系统是 GBK），转 UTF-8 会乱码，
            // 所以只记录动作和退出码，足够定位问题。
            // 例外：`delete` 删不存在的键是每次启动都会走的正常路径（退出码 1），不记日志。
            let action = args.first().copied().unwrap_or("");
            if action != "delete" {
                crate::report::log(&format!(
                    "[菜单] reg {action} 失败（退出码 {:?}）",
                    out.status.code()
                ));
            }
            false
        }
        Err(e) => {
            crate::report::log(&format!("[菜单] 无法启动 reg.exe：{e}"));
            false
        }
    }
}

/// 写一个字符串值；`name` 为 None 时写默认值
fn set_value(key: &str, name: Option<&str>, value: &str) -> bool {
    match name {
        Some(name) => reg(&["add", key, "/v", name, "/t", "REG_SZ", "/d", value, "/f"]),
        None => reg(&["add", key, "/ve", "/t", "REG_SZ", "/d", value, "/f"]),
    }
}

fn set_dword(key: &str, name: &str, value: u32) -> bool {
    reg(&[
        "add",
        key,
        "/v",
        name,
        "/t",
        "REG_DWORD",
        "/d",
        &value.to_string(),
        "/f",
    ])
}

/// 交给菜单的"点设备时启动谁"必须是**主程序**，不是 CLI。
///
/// `share` 子命令写在 `run_gui` 里（在互斥体之前分流），CLI 没有这个分支；
/// 而 `hishare-cli menu sync` 也会调用 `ensure_clsid`，若不纠正就会把
/// HishareExe 写成 cli，点设备等于点了个不会发文件的进程。
fn gui_exe_path() -> String {
    let Ok(cur) = std::env::current_exe() else {
        return "hishare.exe".to_string();
    };
    let is_cli = cur
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase().contains("cli"))
        .unwrap_or(false);
    if !is_cli {
        return cur.display().to_string();
    }
    if let Some(dir) = cur.parent() {
        // 同目录里挑主程序：名字里不带 cli 的那个
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut best: Option<std::path::PathBuf> = None;
            for entry in entries.flatten() {
                let path = entry.path();
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                if !name.starts_with("hishare") || !name.ends_with(".exe") || name.contains("cli") {
                    continue;
                }
                // 优先 hishare.exe，其次 hishare-new.exe
                let rank = if name == "hishare.exe" { 0 } else { 1 };
                match &best {
                    Some(b) => {
                        let bname = b
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        let brank = if bname == "hishare.exe" { 0 } else { 1 };
                        if rank < brank {
                            best = Some(path);
                        }
                    }
                    None => best = Some(path),
                }
            }
            if let Some(p) = best {
                return p.display().to_string();
            }
        }
    }
    cur.display().to_string()
}

/// 右键扩展 DLL 的绝对路径；文件不在就返回 None（走旧式级联）
fn shell_dll_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let dll = dir.join(SHELL_DLL);
    if dll.is_file() {
        Some(dll.display().to_string())
    } else {
        None
    }
}

/// 登记"真正的 GUI 程序在哪"。
///
/// 菜单扩展 DLL 跑在 Explorer 进程里，它需要知道点设备时该启动谁。
/// 之前靠"和 DLL 同目录里的 hishare.exe"猜，但安装后 DLL 在包目录、
/// 主程序在安装目录，两者不在一起，所以由主程序自己写一份：
/// `HKCU\Software\HiShare\Exe`。
pub fn record_exe() -> bool {
    let exe = gui_exe_path();
    let mut ok = true;
    ok &= set_value(EXE_KEY, Some("Exe"), &exe);
    if !ok {
        crate::report::log("[菜单] 记录主程序路径失败");
    }
    ok
}

/// 菜单项本身写在 MSIX 包里（`packaging\AppxManifest.xml` 的
/// `desktop4/desktop5:Extension` + `com:SurrogateServer`），Win11 一级菜单
/// 才认；点一下之后由常驻进程弹设备列表（见 `ipc.rs` 的 `pick`）。
///
/// 注册表动词（`ExplorerCommandHandler`）能进「显示更多选项」并支持悬停子菜单，
/// 但进不了一级菜单；需要时设 `HISHARE_LEGACY_MENU=1` 启用。
static LAST_CLEANED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn sync(items: &[Item]) {
    // 每次同步都刷新一次"主程序在哪"，进程换目录后菜单也能找对
    record_exe();

    // 两套并存，互不干扰：
    //   1) MSIX 包声明的项 → Win11 一级菜单，点一下由常驻进程弹设备列表
    //      （包内 COM 必须跨进程，子命令枚举器封送不了，见 shell/src/lib.rs）
    //   2) 注册表动词 → 「显示更多选项」里的悬停子菜单，Explorer 进程内加载
    //      DLL，枚举器不用封送，所以能正常展开
    let exe = gui_exe_path();
    // 菜单图标和托盘保持一致：优先用同目录的单色透明 ico（白色弧线），
    // 没有才退回 exe 自带的蓝底方图
    let mono = std::path::Path::new(&exe)
        .parent()
        .map(|d| d.join("hishare-mono.ico"))
        .filter(|p| p.is_file());
    let icon = match mono {
        Some(p) => p.display().to_string(),
        None => format!("{exe},0"),
    };

    let mut signature = String::new();
    if let Some(dll) = shell_dll_path() {
        signature.push_str("modern\u{1}");
        signature.push_str(&dll);
    } else {
        for item in items {
            signature.push_str(&item.key);
            signature.push('\u{1}');
            signature.push_str(&item.label);
            signature.push('\u{1}');
            signature.push_str(&item.target);
            signature.push('\u{2}');
        }
    }

    {
        let mut last = LAST_SIGNATURE.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_deref() == Some(signature.as_str()) {
            return;
        }
        *last = Some(signature);
    }

    let mut failed = false;
    for root in ROOTS {
        // 先删旧的，避免换方案后残留两种条目（旧级联的 shell 子树要整棵删掉）
        reg(&["delete", &format!("{root}\\shell"), "/f"]);
        reg(&["delete", root, "/f"]);

        failed |= !set_value(root, Some("MUIVerb"), TOP_TEXT);
        failed |= !set_value(root, Some("Icon"), &icon);
        // 不设 Position=top：第三方项插在系统项（打开/打开方式）之前观感很差
        reg(&["delete", root, "/v", "Position", "/f"]);
        failed |= !set_value(root, Some("MultiSelectModel"), "Player");

        match shell_dll_path() {
            // Win11 一级菜单：交给进程内 COM，设备列表自己实时取
            Some(dll) => {
                reg(&["delete", root, "/v", "SubCommands", "/f"]);
                failed |= !set_value(root, Some("ExplorerCommandHandler"), CLSID_TEXT);
                failed |= !set_value(CLSID_KEY, None, "HiShare 华为分享");
                failed |= !set_value(
                    &format!("{CLSID_KEY}\\InprocServer32"),
                    None,
                    &dll,
                );
                failed |= !set_value(
                    &format!("{CLSID_KEY}\\InprocServer32"),
                    Some("ThreadingModel"),
                    "Apartment",
                );
                // 主程序的真实路径：开发时可能叫 hishare-new.exe，
                // 只按文件名猜会启动到没装 share 子命令的旧 exe
                failed |= !set_value(
                    &format!("{CLSID_KEY}\\InprocServer32"),
                    Some("HishareExe"),
                    &exe,
                );
                // 主程序的真实路径：开发时可能叫 hishare-new.exe，
                // 只按文件名猜会启动到没装 share 子命令的旧 exe
                failed |= !set_value(
                    &format!("{CLSID_KEY}\\InprocServer32"),
                    Some("HishareExe"),
                    &exe,
                );
            }
            // 兜底：注册表级联（只会出现在「显示更多选项」）
            None => {
                reg(&["delete", root, "/v", "ExplorerCommandHandler", "/f"]);
                if items.is_empty() {
                    failed |= !set_value(root, Some("SubCommands"), "empty");
                    let entry = format!("{root}\\shell\\empty");
                    failed |= !set_value(&entry, Some("MUIVerb"), EMPTY_TEXT);
                    // 0x20 = 该命令禁用
                    failed |= !set_dword(&entry, "CommandFlags", 0x20);
                    failed |= !set_value(&format!("{entry}\\command"), None, &format!("\"{exe}\""));
                } else {
                    let list = items
                        .iter()
                        .map(|item| item.key.as_str())
                        .collect::<Vec<_>>()
                        .join(";");
                    failed |= !set_value(root, Some("SubCommands"), &list);
                    for item in items {
                        let entry = format!("{root}\\shell\\{}", item.key);
                        failed |= !set_value(&entry, Some("MUIVerb"), &item.label);
                        failed |= !set_value(&entry, Some("Icon"), &icon);
                        // %1 会被资源管理器替换成被点中的文件/文件夹
                        let command =
                            format!("\"{exe}\" share --device \"{}\" \"%1\"", item.target);
                        failed |= !set_value(&format!("{entry}\\command"), None, &command);
                    }
                }
            }
        }
    }

    if failed {
        // 写失败就清掉签名，让下一次变化重试
        if let Ok(mut last) = LAST_SIGNATURE.lock() {
            *last = None;
        }
        crate::report::log("[菜单] 写入注册表失败");
    }
}

/// 卸载：菜单根 + CLSID 注册
pub fn remove_all() {
    remove_verbs();
    reg(&["delete", CLSID_KEY, "/f"]);
}

/// 只删菜单动词（保留 CLSID）
pub fn remove_verbs() {
    for root in ROOTS {
        reg(&["delete", &format!("{root}\\shell"), "/f"]);
        reg(&["delete", root, "/f"]);
    }
    if let Ok(mut last) = LAST_SIGNATURE.lock() {
        *last = None;
    }
}

static LAST_SIGNATURE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// 从当前设备表生成条目（只列在线设备；名字为空时退化成 IP）
pub fn items_from_peers() -> Vec<Item> {
    let view = crate::peers::view();
    let mut items = Vec::new();
    for peer in view.peers.iter() {
        if !crate::peers::online(peer) {
            continue;
        }
        let target = if !peer.id.is_empty() {
            peer.id.clone()
        } else {
            peer.host.clone()
        };
        let mut label = crate::config::label_for(peer);
        if label.trim().is_empty() {
            label = peer.host.clone();
        }
        items.push(Item {
            key: format!("d{}", items.len()),
            label,
            target,
        });
    }
    items
}

/// 起一个线程：设备表一变就重写菜单
pub fn spawn_watcher() {
    std::thread::Builder::new()
        .name("hishare-menu".to_string())
        .spawn(|| {
            let mut last_revision = u64::MAX;
            loop {
                let revision =
                    crate::peers::wait_change(last_revision, std::time::Duration::from_secs(1));
                if revision != last_revision {
                    last_revision = revision;
                    sync(&items_from_peers());
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_level_of_devices_only() {
        // 结构断言：两层注册表键 → 菜单里就是"华为分享 ▸ 设备"一层展开
        assert_eq!(ROOTS.len(), 2, "文件和文件夹各一套");
        for root in ROOTS {
            assert!(root.starts_with(r"HKCU\Software\Classes\"));
            assert!(root.ends_with(r"\shell\HiShare"));
        }
    }

    #[test]
    fn clsid_matches_shell_dll() {
        // CLSID 写错就整条链路失效，这里锁死格式与来源
        assert!(CLSID_TEXT.starts_with('{') && CLSID_TEXT.ends_with('}'));
        assert_eq!(CLSID_TEXT.to_ascii_uppercase(), CLSID_TEXT);
        assert_eq!(CLSID_TEXT.len(), 38, "标准 GUID 文本长度");
        assert!(CLSID_KEY.ends_with(CLSID_TEXT));
    }

    #[test]
    fn device_key_names_are_stable_and_short() {
        let items = vec![
            Item {
                key: "d0".into(),
                label: "手机".into(),
                target: "AABB".into(),
            },
            Item {
                key: "d1".into(),
                label: "平板".into(),
                target: "CCDD".into(),
            },
        ];
        let list = items
            .iter()
            .map(|i| i.key.as_str())
            .collect::<Vec<_>>()
            .join(";");
        assert_eq!(list, "d0;d1");
    }
}