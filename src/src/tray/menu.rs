use crate::ui::text::wide;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::{context_text, log_line, message_box, notify, refresh_tooltip};

pub(super) const ID_OPEN: usize = 1001;
pub(super) const ID_ABOUT: usize = 1004;
pub(super) const ID_PICK_DIR: usize = 1008;

pub(super) const ID_AUTOSTART: usize = 1010;
pub(super) const ID_HISTORY_FILE: usize = 1011;
pub(super) const ID_AUTO_ACCEPT: usize = 1012;

pub(super) const ID_SEND_BASE: usize = 1200;

pub(super) const ID_TARGET_BASE: usize = 1400;

pub(super) const MENU_PEER_CAP: usize = 64;

pub(super) const ID_TARGET_RESCAN: usize = 1464;
pub(super) const ID_TARGET_CLEAR: usize = 1465;

pub(super) const ID_TARGET_HINT: usize = 1466;

pub(super) const ID_SEND_NONE: usize = 1299;

pub(super) const ID_CLIP_BASE: usize = 1300;
pub(super) const ID_CLIP_NONE: usize = 1399;

/// 右键「华为分享」弹出的设备列表（和托盘的菜单 ID 段错开）
pub(super) const ID_PICK_BASE: usize = 1500;

/// 设备列表是否正开着（防止连点弹出两层菜单）
pub(super) const ID_QUIT: usize = 1099;
static MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) static MENU_PEERS: Mutex<Vec<crate::peers::PeerInfo>> = Mutex::new(Vec::new());

pub(super) fn kind_text(kind: &str) -> &'static str {
    match kind {
        "phone" => "手机",
        "tablet" => "平板",
        "computer" => "电脑",
        _ => "",
    }
}

pub(super) fn peer_name(p: &crate::peers::PeerInfo) -> String {
    let kind = kind_text(&p.kind);
    if kind.is_empty() {
        p.name.clone()
    } else {
        format!("{}（{}）", p.name, kind)
    }
}

pub(super) fn peer_line(p: &crate::peers::PeerInfo) -> String {
    let online = crate::peers::online(p);
    let kind = kind_text(&p.kind);
    let mut detail: Vec<String> = Vec::new();
    if !kind.is_empty() {
        detail.push(kind.to_string());
    }
    if !online {
        detail.push("离线".to_string());
    } else if crate::peers::verdict(&p.host) == Some(crate::peers::Verdict::Closed) {
        detail.push("上次被拒".to_string());
    }
    let line = if detail.is_empty() {
        p.name.clone()
    } else {
        format!("{}（{}）", p.name, detail.join(" · "))
    };
    menu_text(&line)
}

pub(super) fn menu_text(s: &str) -> String {
    s.replace('&', "&&")
        .replace('\t', " ")
        .replace('\n', " ")
        .replace('\r', " ")
}

pub(super) fn target_summary(selected: &[crate::peers::PeerInfo], prefix: &str) -> String {
    match selected {
        [] => format!("{prefix}未选择"),
        [one] => {
            if crate::peers::online(one) {
                format!("{prefix}{}", one.name)
            } else {
                format!("{prefix}{}（离线）", one.name)
            }
        }
        [first, rest @ ..] => format!("{prefix}{} 等 {} 台", first.name, rest.len() + 1),
    }
}

pub(super) unsafe fn build_menu() -> HMENU {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return menu;
    }

    let view = crate::peers::view();
    let peers = view.peers;
    let chosen = view.selected;

    let offline_picks = crate::peers::wanted().len().saturating_sub(chosen.len());

    if let Ok(mut slot) = MENU_PEERS.lock() {
        *slot = peers.clone();
    }

    let target_menu = CreatePopupMenu();
    if peers.is_empty() {
        AppendMenuW(
            target_menu,
            MF_STRING | MF_GRAYED,
            ID_TARGET_HINT,
            wide("未发现设备").as_ptr(),
        );
        AppendMenuW(
            target_menu,
            MF_STRING | MF_GRAYED,
            ID_TARGET_HINT,
            wide("① 手机/平板打开「华为分享」").as_ptr(),
        );
        AppendMenuW(
            target_menu,
            MF_STRING | MF_GRAYED,
            ID_TARGET_HINT,
            wide("② 保持亮屏，与本机同一 Wi-Fi").as_ptr(),
        );
    } else {
        for (index, peer) in peers.iter().enumerate() {
            let checked = chosen.iter().any(|c| c.host == peer.host);
            let offline = !crate::peers::online(peer);

            let flags = MF_STRING
                | if checked { MF_CHECKED } else { 0 }
                | if offline { MF_GRAYED } else { 0 };
            AppendMenuW(
                target_menu,
                flags,
                ID_TARGET_BASE + index,
                wide(&peer_line(peer)).as_ptr(),
            );
        }
    }
    AppendMenuW(target_menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(
        target_menu,
        MF_STRING,
        ID_TARGET_RESCAN,
        wide("重新扫描局域网").as_ptr(),
    );

    if !crate::peers::wanted().is_empty() {
        AppendMenuW(
            target_menu,
            MF_STRING,
            ID_TARGET_CLEAR,
            wide("清除选择（不指定目标）").as_ptr(),
        );
    }

    let mut label = target_summary(&chosen, "发送目标：");
    if offline_picks > 0 {
        label.push_str(&format!("（{offline_picks} 台离线）"));
    }

    if !chosen.is_empty() && crate::peers::auto_picked() {
        label.push_str("（自动）");
    }
    AppendMenuW(
        menu,
        MF_POPUP | MF_STRING,
        target_menu as usize,
        wide(&label).as_ptr(),
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, ID_OPEN, wide("打开接收文件夹").as_ptr());
    AppendMenuW(menu, MF_STRING, ID_PICK_DIR, wide("选择接收文件夹…").as_ptr());

    let submenu = CreatePopupMenu();
    if peers.is_empty() {
        AppendMenuW(
            submenu,
            MF_STRING | MF_GRAYED,
            ID_SEND_NONE,
            wide("未发现设备 · 先打开手机分享").as_ptr(),
        );
    } else {
        for (index, peer) in peers.iter().enumerate() {
            let flags = MF_STRING
                | if crate::peers::online(peer) {
                    0
                } else {
                    MF_GRAYED
                };
            AppendMenuW(
                submenu,
                flags,
                ID_SEND_BASE + index,
                wide(&peer_line(peer)).as_ptr(),
            );
        }
    }
    AppendMenuW(
        menu,
        MF_POPUP | MF_STRING,
        submenu as usize,
        wide("发送文件到手机").as_ptr(),
    );

    let clip_menu = CreatePopupMenu();
    if peers.is_empty() {
        AppendMenuW(
            clip_menu,
            MF_STRING | MF_GRAYED,
            ID_CLIP_NONE,
            wide("未发现设备 · 先打开手机分享").as_ptr(),
        );
    } else {
        for (index, peer) in peers.iter().enumerate() {
            let flags = MF_STRING
                | if crate::peers::online(peer) {
                    0
                } else {
                    MF_GRAYED
                };
            AppendMenuW(
                clip_menu,
                flags,
                ID_CLIP_BASE + index,
                wide(&peer_line(peer)).as_ptr(),
            );
        }
    }
    let clip_flags = MF_POPUP | MF_STRING | if peers.is_empty() { MF_GRAYED } else { 0 };
    AppendMenuW(
        menu,
        clip_flags,
        clip_menu as usize,
        wide("发送剪贴板文本").as_ptr(),
    );

    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

    let accept = crate::config::auto_accept();
    let accept_flags = MF_STRING | if accept { MF_CHECKED } else { 0 };
    AppendMenuW(
        menu,
        accept_flags,
        ID_AUTO_ACCEPT,
        wide(&auto_accept_label(accept)).as_ptr(),
    );

    let startup = crate::autostart::status();
    let startup_flags = MF_STRING | if startup.on() { MF_CHECKED } else { 0 };
    AppendMenuW(
        menu,
        startup_flags,
        ID_AUTOSTART,
        wide(&crate::autostart::menu_label(startup)).as_ptr(),
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

    AppendMenuW(
        menu,
        MF_STRING,
        ID_HISTORY_FILE,
        wide("打开传输日志").as_ptr(),
    );

    AppendMenuW(menu, MF_STRING, ID_ABOUT, wide("关于").as_ptr());
    AppendMenuW(menu, MF_STRING, ID_QUIT, wide("退出").as_ptr());

    menu
}

/// 让托盘的隐藏窗口拿到前台：`TrackPopupMenu` 要求 owner 在前台，否则菜单会一闪就没。
///
/// 不能为了让窗口拿前台就 `ShowWindow(hwnd, SW_SHOWNORMAL)`——那会把这个本该永远
/// 隐藏的消息窗口显示成屏幕左上角一小块空白窗口（看起来就像"点托盘图标弹出了软件窗口"）。
/// 这里改用 `AttachThreadInput` 把本线程输入挂到当前前台线程上，再 `SetForegroundWindow`，
/// 窗口始终保持隐藏。
pub(super) unsafe fn claim_foreground(hwnd: HWND) {
    let fg = GetForegroundWindow();
    let tid_cur = GetCurrentThreadId();
    let tid_fg = if fg.is_null() {
        0
    } else {
        GetWindowThreadProcessId(fg, std::ptr::null_mut())
    };
    let attached = tid_fg != 0 && tid_fg != tid_cur && AttachThreadInput(tid_cur, tid_fg, 1) != 0;
    SetForegroundWindow(hwnd);
    if attached {
        AttachThreadInput(tid_cur, tid_fg, 0);
    }
}

pub(super) unsafe fn show_menu(hwnd: HWND) {
    refresh_tooltip();
    let menu = build_menu();
    if menu.is_null() {
        return;
    }
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);

    claim_foreground(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    DestroyMenu(menu);
    // 关掉菜单要回一个空消息，否则前台焦点会留在别的窗口上
    PostMessageW(hwnd, WM_NULL, 0, 0);

    if cmd != 0 {
        super::run_command(hwnd, cmd as usize);
    }
}

/// 右键「华为分享」被点击时调用：在光标处弹一层设备列表，返回选中的设备 id。
///
/// 为什么是"点一下弹菜单"而不是资源管理器里的悬停子菜单：Win11 一级菜单里
/// 的第三方项必须由 MSIX 包声明，包内 COM 一律由 DllHost 代理进程加载；
/// 而把子命令对象交回 Explorer 需要 `IEnumExplorerCommand` 的跨进程代理，
/// 本机系统没有（手动补注册实测仍 0x80004002）。所以改为点击后由常驻进程
/// 弹自己的菜单，位置就在鼠标旁边，视觉上等价于展开一层。
pub fn show_pick_menu() -> Option<String> {
    let hwnd = super::window() as HWND;
    if hwnd.is_null() {
        log_line("[菜单] 常驻窗口还没建好，弹不出设备列表");
        return None;
    }
    // 同一时刻只允许一层菜单：连点右键时后面的请求直接忽略
    if MENU_OPEN.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            MENU_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let _guard = Guard;

    // 菜单要打开的这一刻再催一次扫描：手机刚亮屏也要立刻出现
    crate::discovery::request_nudge(crate::discovery::Nudge::Menu);

    let peers: Vec<crate::peers::PeerInfo> = crate::peers::view()
        .peers
        .into_iter()
        .filter(|p| crate::peers::online(p))
        .take(MENU_PEER_CAP)
        .collect();

    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let header = wide("发送到");
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, header.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

        if peers.is_empty() {
            let none = wide("（正在发现设备…）");
            AppendMenuW(menu, MF_STRING | MF_GRAYED, ID_SEND_NONE, none.as_ptr());
        } else {
            for (index, peer) in peers.iter().enumerate() {
                let text = menu_text(&peer_line(peer));
                let utf16 = wide(&text);
                AppendMenuW(menu, MF_STRING, ID_PICK_BASE + index, utf16.as_ptr());
            }
        }

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        log_line(&format!(
            "[菜单] 在 ({}, {}) 弹出设备列表：{} 台",
            pt.x,
            pt.y,
            peers.len()
        ));
        claim_foreground(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTBUTTON | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        // 关掉菜单要回一个空消息，否则前台焦点会留在别的窗口上
        PostMessageW(hwnd, WM_NULL, 0, 0);

        let index = cmd - ID_PICK_BASE as i32;
        if index < 0 {
            return None;
        }
        peers.get(index as usize).map(|peer| {
            if peer.id.is_empty() {
                peer.host.clone()
            } else {
                peer.id.clone()
            }
        })
    }
}
pub(super) fn auto_accept_label(on: bool) -> String {
    if on {
        "自动接收文件（同网段免确认）".to_string()
    } else {
        "自动接收文件".to_string()
    }
}

pub(super) unsafe fn toggle_auto_accept(hwnd: HWND) {
    let next = !crate::config::auto_accept();
    match crate::config::set_auto_accept(next) {
        Ok(()) => {
            log_line(&format!(
                "[接收] 自动接收{}",
                if next { "开启" } else { "关闭" }
            ));
            if next {
                let dest = crate::config::current();
                notify(
                    "自动接收已开启",
                    &format!(
                        "同网段的任何设备发来的文件都会直接存到\n{}\n不再弹确认框。公共 Wi-Fi 下建议关掉。",
                        dest.display()
                    ),
                );
            } else {
                notify("自动接收已关闭", "以后收到文件会重新弹出确认框");
            }
        }
        Err(e) => {
            log_line(&format!("[接收] 自动接收切换失败：{e}"));
            message_box(
                hwnd,
                &format!("保存自动接收设置失败：\n{e}"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
    refresh_tooltip();
}

pub(super) unsafe fn toggle_autostart(hwnd: HWND) {
    let next = !crate::autostart::is_enabled();
    match crate::autostart::set_enabled(next) {
        Ok(()) => {
            log_line(&format!(
                "[自启] 开机自启{}",
                if next { "开启" } else { "关闭" }
            ));
            if next {
                notify("已加入开机自启", "下次开机后会自动待在托盘里");
            } else {
                notify("已取消开机自启", "下次开机不会自动运行");
            }
        }
        Err(e) => {
            log_line(&format!("[自启] 设置失败：{e}"));
            message_box(
                hwnd,
                &format!("设置开机自启失败：\n{e}"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
    refresh_tooltip();
}

pub(super) unsafe fn show_about(hwnd: HWND) {
    let text = format!(
        "HiShare · 华为分享（Windows 端）\n版本 {}\n\n本机名称：{}\n接收目录：{}",
        env!("CARGO_PKG_VERSION"),
        context_text().name,
        context_text().dest
    );
    message_box(hwnd, &text, MB_OK | MB_ICONINFORMATION);
}

