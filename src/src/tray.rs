#![cfg(windows)]

use crate::ui::text::wide;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, Ordering};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

mod dialogs;
mod menu;

use dialogs::*;
use menu::*;

pub use dialogs::{open_or_pick_dest, send_clipboard_now};

const WM_APP: u32 = 0x8000;
const WM_TRAY: u32 = WM_APP + 1;
const WM_NOTICE: u32 = WM_APP + 2;

const WM_DUP_START: u32 = WM_APP + 3;

/// 右键「华为分享」把文件清单送过来，让 UI 线程弹设备菜单
const WM_PICK: u32 = WM_APP + 4;

/// 自检消息（外部脚本 PostMessageW 到 HiShareTrayWindow 触发真实通知链路截图核对，不经 OLE、不发文件）
pub const WM_TRAY_SIM_TOAST: u32 = WM_APP + 90;

const WM_SYSTHEME_SETTINGCHANGE: u32 = 0x001A;
const NIN_BALLOONTIMEOUT: u32 = 0x0400 + 2;
const NIN_BALLOONHIDE: u32 = 0x0400 + 3;
const NIN_BALLOONCLICK: u32 = 0x0400 + 4;
const NIN_BALLOONUSERCLICK: u32 = 0x0400 + 5;

type NoticeItem = (String, String, Option<std::path::PathBuf>);

const TRAY_UID: u32 = 1;

static HWND_SLOT: AtomicIsize = AtomicIsize::new(0);

/// 常驻实例的隐藏窗口句柄；右键"点一下华为分享"要借它弹设备菜单
pub fn window() -> isize {
    HWND_SLOT.load(Ordering::Relaxed)
}

/// 在光标处弹一层设备列表供选择（右键菜单「华为分享」被点击时调用）
pub fn pick_device() -> Option<String> {
    menu::show_pick_menu()
}

/// 异步版：把文件清单丢给托盘窗口所在的线程，由它自己弹菜单。
///
/// 菜单必须在窗口所属的 UI 线程里弹（`TrackPopupMenu` 依赖前台焦点，
/// 在 IPC 线程里调会立刻返回 0，等于"点了没反应"）。
pub fn request_pick(files: Vec<std::path::PathBuf>) -> bool {
    let hwnd = HWND_SLOT.load(Ordering::Relaxed) as HWND;
    if hwnd.is_null() {
        return false;
    }
    let payload = Box::into_raw(Box::new(files));
    unsafe { PostMessageW(hwnd, WM_PICK, 0, payload as isize) != 0 }
}
static ICON_SLOT: AtomicIsize = AtomicIsize::new(0);
/// Explorer 重建任务栏时广播的消息号，用来把图标重新挂回去
static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

static CONTEXT: Mutex<Option<Context>> = Mutex::new(None);
static NOTICES: Mutex<Vec<NoticeItem>> = Mutex::new(Vec::new());
static LAST_BALLOON_REVEAL: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

static ALERT_BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct Context {
    name: String,
    dest: String,
    local: String,
}

pub fn log_line(text: &str) {
    use std::io::Write;

    // 单元测试跑在开发机上，不该往用户的真实日志里写测试设备名
    if cfg!(test) {
        return;
    }

    static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = crate::store::home();
    let path = dir.join("hishare.log");

    const MAX_LOG: u64 = 512 * 1024;
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_LOG {
            let old = dir.join("hishare.log.1");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&path, &old);
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{stamp}] pid={} {text}", std::process::id());
        return;
    }
    // 日志目录不可写时（受限环境/权限异常）退回 exe 同目录，否则静默失败会完全查不到原因
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("startup.log"))
        {
            let _ = writeln!(file, "[{stamp}] pid={} {text}", std::process::id());
        }
    }
}

fn context_text() -> Context {
    CONTEXT
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| Context {
            name: "Windows PC".into(),
            dest: String::new(),
            local: String::new(),
        })
}

pub fn device_name() -> String {
    context_text().name
}

pub fn set_context(name: &str, dest: &str, local: &str) {
    if let Ok(mut slot) = CONTEXT.lock() {
        *slot = Some(Context {
            name: name.to_string(),
            dest: dest.to_string(),
            local: local.to_string(),
        });
    }
}

pub fn set_dest(dest: &str) {
    if let Ok(mut slot) = CONTEXT.lock() {
        if let Some(ctx) = slot.as_mut() {
            ctx.dest = dest.to_string();
        }
    }
}

pub fn notify(title: &str, body: &str) {

    if crate::toast::push(title, body) {
        return;
    }
    enqueue_notice(title, body, None);
}

/// 接收并自动保存落盘后调用：自绘通知带“打开位置”按钮；若退回系统气泡，点击气泡同样定位文件。
pub fn notify_saved(title: &str, body: &str, saved: &[std::path::PathBuf]) {
    let reveal = pick_reveal_target(saved);
    if let Some(path) = reveal.clone() {
        if crate::toast::push_files(title, body, path, saved.to_vec()) {
            return;
        }
    } else if crate::toast::push(title, body) {
        return;
    }
    enqueue_notice(title, body, reveal);
}

fn enqueue_notice(title: &str, body: &str, reveal: Option<std::path::PathBuf>) {
    if let Ok(mut q) = NOTICES.lock() {
        q.push((title.to_string(), body.to_string(), reveal));
        if q.len() > 16 {
            q.remove(0);
        }
    }
    let hwnd = HWND_SLOT.load(Ordering::Relaxed);
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_NOTICE, 0, 0);
        }
    }
}

fn pick_reveal_target(saved: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    saved
        .iter()
        .find(|p| p.exists())
        .cloned()
        .or_else(|| saved.first().cloned())
}

/// explorer.exe 的 lpParameters（经 ShellExecuteW 原样传递，不经二次转义）：
/// 文件在则 /select,"完整路径" 精确选中；文件已被移走但目录还在则直接打开所在目录。
fn explorer_params_for(file: &std::path::Path, file_exists: bool, parent_exists: bool) -> Option<String> {
    if file_exists {
        Some(format!("/select,\"{}\"", file.display()))
    } else if parent_exists {
        file.parent().map(|p| format!("\"{}\"", p.display()))
    } else {
        None
    }
}

pub fn reveal_in_explorer(path: &std::path::Path) {
    let parent_exists = path.parent().is_some_and(|p| p.is_dir());
    let params = if path.is_dir() {
        Some(format!("\"{}\"", path.display()))
    } else {
        explorer_params_for(path, path.is_file(), parent_exists)
    };
    let Some(params) = params else {
        log_line(&format!("[提示] 文件与所在目录均已不存在，无法定位 {}", path.display()));
        return;
    };
    let exe = wide("explorer.exe");
    let verb = wide("open");
    let mut params_w: Vec<u16> = params.encode_utf16().collect();
    params_w.push(0);
    unsafe {
        let r = ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            exe.as_ptr(),
            params_w.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
        if (r as isize) <= 32 {
            log_line(&format!("[提示] 资源管理器定位失败（ret={}）：{}", r as isize, params));
        } else {
            log_line(&format!("[提示] 已在文件资源管理器中显示位置：{}", path.display()));
        }
    }
}

unsafe fn load_icon(blob: &[u8], want: i32) -> *mut c_void {
    if blob.len() < 4 {
        return std::ptr::null_mut();
    }
    let count = u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
    let mut offset = 4usize;
    let mut candidates: Vec<(i64, usize, usize)> = Vec::new();
    for _ in 0..count {
        if offset + 8 > blob.len() {
            break;
        }
        let width = u32::from_le_bytes([
            blob[offset],
            blob[offset + 1],
            blob[offset + 2],
            blob[offset + 3],
        ]) as i64;
        let size = u32::from_le_bytes([
            blob[offset + 4],
            blob[offset + 5],
            blob[offset + 6],
            blob[offset + 7],
        ]) as usize;
        offset += 8;
        if offset + size > blob.len() || size == 0 {
            break;
        }
        candidates.push(((width - want as i64).abs(), offset, size));
        offset += size;
    }
    candidates.sort();
    for (_, start, size) in candidates {
        let icon = CreateIconFromResourceEx(
            blob[start..].as_ptr(),
            size as u32,
            1,
            0x0003_0000,
            want,
            want,
            0,
        );
        if !icon.is_null() {
            return icon;
        }
    }
    std::ptr::null_mut()
}

fn copy_wide<const N: usize>(dst: &mut [u16; N], text: &str) {
    for (i, ch) in wide(text).iter().take(N - 1).enumerate() {
        dst[i] = *ch;
    }
}

pub(super) fn message_box(owner: HWND, text: &str, flags: u32) {
    unsafe {
        MessageBoxW(
            owner,
            wide(text).as_ptr(),
            wide("HiShare").as_ptr(),
            flags,
        );
    }
}

unsafe fn balloon(hwnd: HWND, title: &str, body: &str) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, body);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

pub fn refresh_tooltip() {
    let raw = HWND_SLOT.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    let ctx = context_text();
    let targets = crate::peers::selected();
    let offline = crate::peers::wanted().len().saturating_sub(targets.len());
    let target = if targets.is_empty() {
        if offline > 0 {
            format!("未选发送目标（{offline} 台离线）")
        } else {
            "未选发送目标".to_string()
        }
    } else if offline > 0 {
        format!("{}（{offline} 台离线）", target_summary(&targets, "发送给 "))
    } else {
        target_summary(&targets, "发送给 ")
    };
    let text = format!("HiShare · {} · {}", ctx.name, target);
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = raw as HWND;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_TIP;
        copy_wide(&mut nid.szTip, &text);
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

pub fn enable_dpi_awareness() {
    unsafe {
        let lib = windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide("user32.dll").as_ptr());
        if lib.is_null() {
            return;
        }
        let get = |name: &[u8]| -> Option<usize> {
            let addr = windows_sys::Win32::System::LibraryLoader::GetProcAddress(lib, name.as_ptr());
            addr.map(|f| f as usize)
        };

        if let Some(addr) = get(b"SetProcessDpiAwarenessContext\0") {
            let f: unsafe extern "system" fn(isize) -> i32 = std::mem::transmute(addr);
            if f(-4) != 0 {
                return;
            }
        }
        if let Some(addr) = get(b"SetProcessDPIAware\0") {
            let f: unsafe extern "system" fn() -> i32 = std::mem::transmute(addr);
            f();
        }
    }
}

/// 组装一条 NIM_ADD / NIM_MODIFY 用的结构，避免多处手写字段
fn make_nid(hwnd: HWND, icon: *mut std::ffi::c_void, tip: &str) -> NOTIFYICONDATAW {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = icon;
        copy_wide(&mut nid.szTip, tip);
        nid
    }
}

/// 任务栏迟迟不接收图标时的后台补挂：每 3 秒试一次，直到成功。
/// 只做一个 NIM_ADD，开销可以忽略，所以能一直跑着等 Explorer 恢复。
fn spawn_tray_watchdog(hwnd: isize, icon: isize, tip: String) {
    std::thread::Builder::new()
        .name("hishare-tray".to_string())
        .spawn(move || {
            let hwnd = hwnd as HWND;
            let icon = icon as *mut std::ffi::c_void;
            let mut attempts = 0u32;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3));
                attempts += 1;
                if hwnd.is_null() {
                    return;
                }
                let nid = make_nid(hwnd, icon, &tip);
                if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0 {
                    log_line(&format!("托盘图标补挂成功（第 {attempts} 次）"));
                    refresh_tooltip();
                    return;
                }
                if attempts % 20 == 0 {
                    let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                    log_line(&format!(
                        "托盘图标仍未挂上（已重试 {attempts} 次，GetLastError={err}）"
                    ));
                }
            }
        })
        .ok();
}

pub fn run_loop() -> i32 {
    crate::report::install(log_line, |_| {}, || {});

    unsafe {
        let _ = windows_sys::Win32::System::Com::CoInitializeEx(
            std::ptr::null(),
            windows_sys::Win32::System::Com::COINIT_APARTMENTTHREADED as u32,
        );
    }
    log_line("run 开始：建窗口");
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("HiShareTrayWindow");

        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            wide("HiShare").as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            log_line("失败：CreateWindowExW 返回空");
            return 1;
        }
        HWND_SLOT.store(hwnd as isize, Ordering::Relaxed);
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            Ordering::Relaxed,
        );

        let want = {
            let metric = GetSystemMetrics(SM_CXSMICON);
            if metric > 0 {
                metric
            } else {
                16
            }
        };
        let blob = include_bytes!("../assets/tray_icon.bin");
        let mut icon = load_icon(blob, want);
        let custom = !icon.is_null();
        if icon.is_null() {
            icon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        }

        if crate::env::present("HISHARE_DEBUG") {
            let note = if custom {
                format!("自定义图标已加载（{want}px）")
            } else {
                format!("警告：自定义图标创建失败，已退回系统默认（{want}px）")
            };
            let _ = std::fs::write(std::env::temp_dir().join("hishare-tray.log"), note);
        }
        ICON_SLOT.store(icon as isize, Ordering::Relaxed);
        // 默认挂托盘图标（用户需要托盘入口与双击唤起）；显式设 HISHARE_TRAY=0 才不挂
        let want_tray = crate::env::unless_zero("HISHARE_TRAY");

        let ctx = context_text();
        let tip = format!("HiShare · {}", ctx.name);
        let mut nid = make_nid(hwnd, icon, &tip);

        // 图标句柄为空时 NIM_ADD 一定失败，先兜一层（有些环境取不到系统图标）
        if nid.hIcon.is_null() {
            log_line(&format!("警告：图标句柄为空（{want}px），改用 IDI_INFORMATION"));
            nid.hIcon = LoadIconW(std::ptr::null_mut(), IDI_INFORMATION);
        }

        // Explorer 刚重启/刚登录时 NIM_ADD 会短暂失败，重试几次再放弃
        let mut added = false;
        let mut last_error = 0u32;
        for attempt in 1..=if want_tray { 8 } else { 0 } {
            if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                added = true;
                break;
            }
            last_error = windows_sys::Win32::Foundation::GetLastError();
            if attempt == 1 {
                // 清掉可能残留的同 ID 旧图标再试，避免"槽位被占"导致的失败
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            log_line(&format!(
                "Shell_NotifyIcon(NIM_ADD) 第 {attempt} 次失败，GetLastError={last_error}（{}），hwnd={}，icon_null={}，300ms 后重试",
                match last_error {
                    5 => "拒绝访问：当前进程权限低于任务栏",
                    1400 => "窗口句柄无效",
                    1460 => "操作超时",
                    _ => "未知",
                },
                nid.hWnd as isize,
                nid.hIcon.is_null()
            ));
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if want_tray && !added {
            // 不退出：右键菜单、发现雷达、窗口都还能用，只是暂时没有托盘图标
            log_line("失败：Shell_NotifyIcon(NIM_ADD) 始终返回 0（任务栏不接收图标，程序继续运行）");
            if last_error == 5 {
                log_line(
                    "提示：错误 5=拒绝访问。常见原因：exe 所在目录被标记为「低完整性」\
                     （用 icacls \"<目录>\" /setintegritylevel Medium 修复），\
                     或任务栏所在进程权限高于本程序",
                );
            }
            if last_error == 5 {
                log_line(
                    "提示：错误 5=拒绝访问。常见原因：exe 所在目录被标记为「低完整性」\
                     （用 icacls \"<目录>\" /setintegritylevel Medium 修复），\
                     或任务栏所在进程权限高于本程序",
                );
            }
            crate::notice::show(
                "托盘图标没有挂上",
                "任务栏没有接收 HiShare 的图标（可能是 Explorer 刚重启）。程序仍在运行，正在后台继续补挂。",
            );
            // 交给后台慢速重试：Explorer 恢复/任务栏重建后会自己补上
            spawn_tray_watchdog(hwnd as isize, nid.hIcon as isize, tip.clone());
        } else if want_tray {
            log_line(if custom {
                "托盘图标已挂载（华为分享图标）"
            } else {
                "托盘图标已挂载（退化为系统默认图标）"
            });
        } else {
            log_line("已按设置不挂通知区域图标（HISHARE_TRAY=0）");
        }

        let _ = crate::peers::view();
        refresh_tooltip();
        // 启动时不再弹投递窗：用户要的是"拖到屏幕边缘才浮出设备"，
        // 平时只留托盘。需要时从托盘菜单/双击图标打开。

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        Shell_NotifyIconW(NIM_DELETE, &nid);
        if !icon.is_null() {
            DestroyIcon(icon);
        }
        log_line("消息循环结束，已注销图标");
        0
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = (lparam & 0xFFFF) as u32;
            if event == WM_LBUTTONDBLCLK as u32 {
                // 双击托盘：在离光标最近的边缘展开设备球（显式手动入口）
                crate::balls::toggle();
            } else if event == WM_RBUTTONUP as u32 || event == WM_CONTEXTMENU as u32 {
                // 菜单一开就催一次扫描：手机刚亮屏也能出现在这一屏里
                crate::discovery::request_nudge(crate::discovery::Nudge::Menu);
                show_menu(hwnd);
            } else if event == NIN_BALLOONUSERCLICK || event == NIN_BALLOONCLICK {
                let reveal = LAST_BALLOON_REVEAL.lock().ok().and_then(|mut s| s.take());
                if let Some(path) = reveal {
                    reveal_in_explorer(&path);
                }
            } else if event == NIN_BALLOONTIMEOUT || event == NIN_BALLOONHIDE {
                if let Ok(mut s) = LAST_BALLOON_REVEAL.lock() {
                    *s = None;
                }
            }
            0
        }
        WM_NOTICE => {
            let pending: Vec<NoticeItem> = NOTICES
                .lock()
                .map(|mut q| q.drain(..).collect())
                .unwrap_or_default();
            for (title, body, reveal) in pending {
                balloon(hwnd, &title, &body);
                if let Ok(mut s) = LAST_BALLOON_REVEAL.lock() {
                    *s = reveal;
                }
            }
            0
        }
        WM_SYSTHEME_SETTINGCHANGE => {
            crate::toast::refresh_theme_all();
            0
        }
        WM_TRAY_SIM_TOAST => {
            let mode = wparam as u32;
            crate::toast::sim_clear();
            let demo = || {
                let list = std::env::temp_dir().join("hishare_sim_paths.txt");
                if let Ok(s) = std::fs::read_to_string(&list) {
                    let v: Vec<std::path::PathBuf> = s
                        .lines()
                        .map(|l| l.trim().trim_start_matches('\u{FEFF}').trim())
                        .filter(|l| !l.is_empty())
                        .map(std::path::PathBuf::from)
                        .collect();
                    if !v.is_empty() {
                        return v;
                    }
                }
                vec![std::path::PathBuf::from(r"C:\Users\Public\Downloads\演示文件.zip")]
            };
            match mode {
                1 => {
                    crate::ui::theme::set_test_dark_override(Some(false));
                    let v = demo();
                    notify_saved("接收完成", &format!("收到 {} 个文件 · 自动保存到下载目录", v.len()), &v);
                }
                2 => {
                    crate::ui::theme::set_test_dark_override(Some(true));
                    let v = demo();
                    notify_saved("接收完成", &format!("收到 {} 个文件 · 自动保存到下载目录", v.len()), &v);
                }
                3 => {
                    crate::ui::theme::set_test_dark_override(None);
                    let v = demo();
                    notify_saved("接收完成", &format!("收到 {} 个文件 · 来自 HUAWEI P60", v.len()), &v);
                }
                5 => {
                    crate::ui::theme::set_test_dark_override(None);
                    notify("发送完成", "1 个文件 · 来自 HiShare");
                    let v = demo();
                    notify_saved("接收完成", &format!("收到 {} 个文件 · 自动保存到下载目录", v.len()), &v);
                }
                7 => {
                    match lparam as i32 {
                        1 => crate::ui::theme::set_test_dark_override(Some(false)),
                        2 => crate::ui::theme::set_test_dark_override(Some(true)),
                        _ => crate::ui::theme::set_test_dark_override(None),
                    }
                    let v = demo();
                    notify_saved("接收完成", &format!("收到 {} 个文件 · 来自 HUAWEI P60", v.len()), &v);
                }
                _ => {
                    crate::ui::theme::set_test_dark_override(None);
                }
            }
            0
        }
        WM_DUP_START => {

            crate::balls::toggle();
            refresh_tooltip();
            log_line("[启动] 又开了一次，已把设备球叫回屏幕边缘");
            0
        }
        WM_COMMAND => {
            run_command(hwnd, (wparam & 0xFFFF) as usize);
            0
        }
        WM_PICK => {
            // 右键里点的「华为分享」：在这条 UI 线程上弹菜单，前台焦点才拿得住
            let files = unsafe { Box::from_raw(lparam as *mut Vec<std::path::PathBuf>) };
            match menu::show_pick_menu() {
                Some(target) => {
                    let peer = crate::peers::view()
                        .peers
                        .into_iter()
                        .find(|p| p.id == target || p.host == target);
                    match peer {
                        Some(peer) => {
                            log_line(&format!(
                                "[菜单] 选中 {}，开始发送 {} 个文件",
                                menu::peer_name(&peer),
                                files.len()
                            ));
                            if let Err(e) =
                                crate::dispatch::send_to(peer, *files, device_name())
                            {
                                message_box(hwnd, &e, MB_OK | MB_ICONWARNING);
                            }
                        }
                        None => log_line("[菜单] 选中的设备已经掉线了"),
                    }
                }
                None => log_line("[菜单] 设备列表被取消"),
            }
            0
        }
        WM_PICK => {
            // 右键里点的「华为分享」：在这条 UI 线程上弹菜单，前台焦点才拿得住
            let files = unsafe { Box::from_raw(lparam as *mut Vec<std::path::PathBuf>) };
            match menu::show_pick_menu() {
                Some(target) => {
                    let peer = crate::peers::view()
                        .peers
                        .into_iter()
                        .find(|p| p.id == target || p.host == target);
                    match peer {
                        Some(peer) => {
                            log_line(&format!(
                                "[菜单] 选中 {}，开始发送 {} 个文件",
                                menu::peer_name(&peer),
                                files.len()
                            ));
                            if let Err(e) =
                                crate::dispatch::send_to(peer, *files, device_name())
                            {
                                message_box(hwnd, &e, MB_OK | MB_ICONWARNING);
                            }
                        }
                        None => log_line("[菜单] 选中的设备已经掉线了"),
                    }
                }
                None => log_line("[菜单] 设备列表被取消"),
            }
            0
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => {
            let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
            if taskbar_created != 0 && msg == taskbar_created {
                // Explorer 重启后图标会丢，这里补挂一次
                let icon = ICON_SLOT.load(Ordering::Relaxed) as *mut c_void;
                let nid = make_nid(hwnd, icon, &format!("HiShare · {}", context_text().name));
                if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0 {
                    log_line("任务栏重建，托盘图标已重新挂上");
                    refresh_tooltip();
                } else {
                    let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                    log_line(&format!("任务栏重建，补挂图标失败（GetLastError={err}）"));
                }
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn run_command(hwnd: HWND, id: usize) {
    unsafe {
        match id {
            ID_OPEN => open_folder(&context_text().dest),
            ID_PICK_DIR => choose_dir(hwnd),
            ID_AUTOSTART => toggle_autostart(hwnd),
            ID_AUTO_ACCEPT => toggle_auto_accept(hwnd),
            ID_HISTORY_FILE => {
                let path = crate::history::log_file();
                if path.exists() {
                    open_file(&path.to_string_lossy());
                } else {
                    notify(
                        "还没有传输记录",
                        "收发过一次文件后，这里会有完整日志（几点、发给谁、几个文件、多大）",
                    );
                }
            }
            ID_ABOUT => show_about(hwnd),
            ID_QUIT => PostQuitMessage(0),
            id if (ID_TARGET_BASE..ID_TARGET_BASE + MENU_PEER_CAP).contains(&id) => {
                if let Some(peer) = peer_at(id - ID_TARGET_BASE) {
                    let on = crate::peers::toggle_target(&peer);
                    log_line(&format!(
                        "[目标] {} {}",
                        if on { "勾选" } else { "取消" },
                        peer_name(&peer)
                    ));
                    refresh_tooltip();
                }
            }
            ID_TARGET_RESCAN => {

                let devices = crate::peers::prune_offline();
                crate::discovery::request_scan();
                log_line(&format!("[目标] 重新扫描：清除 {devices} 台离线设备"));
                let body = if devices == 0 {
                    "所有设备都在线，没有要清的".to_string()
                } else {
                    format!("已清除 {devices} 台离线设备；正在重新广播，1~2 秒后刷新菜单。已选的发送目标不受影响")
                };
                notify("正在扫描", &body);
                refresh_tooltip();
            }
            ID_TARGET_CLEAR => {
                crate::peers::clear_targets();
                log_line("[目标] 已清空");
                notify("已清除发送目标", "拖文件进投递窗时会提示先挑一台");
                refresh_tooltip();
            }
            id if (ID_SEND_BASE..ID_SEND_BASE + MENU_PEER_CAP).contains(&id) => {
                let peer = peer_at(id - ID_SEND_BASE);
                if let Some(peer) = peer {
                    let files = pick_files(hwnd);
                    if !files.is_empty() {
                        if let Err(e) = crate::dispatch::send_to(peer, files, device_name()) {
                            message_box(hwnd, &e, MB_OK | MB_ICONWARNING);
                        }
                    }
                }
            }
            id if (ID_CLIP_BASE..ID_CLIP_BASE + MENU_PEER_CAP).contains(&id) => {
                if let Some(peer) = peer_at(id - ID_CLIP_BASE) {
                    send_clipboard(hwnd, peer);
                }
            }
            _ => {}
        }
    }
}

fn peer_at(index: usize) -> Option<crate::peers::PeerInfo> {
    MENU_PEERS
        .lock()
        .ok()
        .and_then(|slot| slot.get(index).cloned())
}

pub fn alert(title: &str, body: &str) {
    if ALERT_BUSY.swap(true, Ordering::SeqCst) {

        return;
    }
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::notice::show(&title, &body);
        }));
        ALERT_BUSY.store(false, Ordering::SeqCst);
    });
}

pub fn alert_blocking(title: &str, body: &str) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::notice::show(title, body);
    }));
}

pub fn poke_running_instance() -> bool {
    unsafe {
        let class = wide("HiShareTrayWindow");
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        if hwnd.is_null() {
            return false;
        }
        PostMessageW(hwnd, WM_DUP_START, 0, 0) != 0
    }
}

pub fn active() -> bool {
    HWND_SLOT.load(Ordering::Relaxed) != 0
}

#[allow(dead_code)]
fn _assert_send_sync() {

    fn assert<T: Send + Sync>() {}
    assert::<AtomicI64>();
}

#[cfg(test)]
mod menu_text_tests {
    use super::*;
    use crate::peers::PeerInfo;
    use std::time::{Duration, Instant};

    #[test]
    fn explorer_params_select_quotes_spaced_paths() {
        let p = std::path::PathBuf::from(r"C:\Users\Public\Downloads\收 件 (1).zip");
        let params = explorer_params_for(&p, true, true).unwrap();
        assert_eq!(params, r#"/select,"C:\Users\Public\Downloads\收 件 (1).zip""#);
        let missing = explorer_params_for(&p, false, true).unwrap();
        assert_eq!(missing, r#""C:\Users\Public\Downloads""#);
        assert!(explorer_params_for(&p, false, false).is_none());
    }

    #[test]
    fn pick_reveal_prefers_existing_saved_file() {
        let dir = std::env::temp_dir().join(format!("hishare_reveal_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.bin");
        std::fs::write(&real, b"x").unwrap();
        let ghost = dir.join("ghost.bin");
        let saved = vec![ghost, real.clone()];
        assert_eq!(pick_reveal_target(&saved), Some(real.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn peer(name: &str, kind: &str, age: Duration) -> PeerInfo {
        PeerInfo {
            id: String::new(),
            name: name.to_string(),
            host: "192.168.1.9".to_string(),
            port: 1234,
            kind: kind.to_string(),
            seen: Instant::now().checked_sub(age).unwrap_or_else(Instant::now),
            gap: Duration::ZERO,
            accepts: true,
        }
    }

    #[test]
    fn peer_line_shows_kind_without_dot() {
        let line = peer_line(&peer("HUAWEI Mate 60", "phone", Duration::from_secs(5)));
        assert_eq!(line, "HUAWEI Mate 60（手机）");
        assert!(!line.contains('●'), "{line}");
        assert!(!line.contains('○'), "{line}");
    }

    #[test]
    fn share_off_peer_is_offline_without_dot() {
        let mut p = peer("nova 14 Ultra", "phone", Duration::from_secs(5));
        p.accepts = false;
        let line = peer_line(&p);
        assert!(line.contains("离线"), "{line}");
        assert!(!line.contains("关了"), "不再单独提示「关了分享」，统一算离线：{line}");
        assert!(line.contains("手机"), "{line}");
        assert!(!line.contains('●') && !line.contains('○'), "{line}");
    }

    #[test]
    fn offline_peer_says_offline_without_dot() {
        let line = peer_line(&peer("HUAWEI MatePad", "tablet", Duration::from_secs(300)));
        assert!(line.starts_with("HUAWEI MatePad"), "{line}");
        assert!(line.contains("平板"), "{line}");
        assert!(line.contains("离线"), "{line}");
        assert!(!line.contains("分钟前"), "离线只写「离线」，不写多久以前：{line}");
        assert!(!line.contains('○'), "{line}");
        assert!(!line.contains('●'), "{line}");
    }

    #[test]
    fn unknown_kind_does_not_add_empty_brackets() {
        let line = peer_line(&peer("某设备", "", Duration::from_secs(5)));
        assert_eq!(line, "某设备");
        assert!(!line.contains("（）"), "{line}");
    }

    #[test]
    fn target_summary_counts_multiple_picks() {
        let a = peer("nova 14 Ultra", "phone", Duration::from_secs(1));
        let b = peer("MatePad", "tablet", Duration::from_secs(1));
        assert_eq!(target_summary(&[], "发送目标："), "发送目标：未选择");
        assert_eq!(target_summary(&[a.clone()], "发送目标："), "发送目标：nova 14 Ultra");
        assert_eq!(
            target_summary(&[a.clone(), b], "发送目标："),
            "发送目标：nova 14 Ultra 等 2 台"
        );
        let offline = peer("息屏手机", "phone", Duration::from_secs(60));
        assert_eq!(
            target_summary(&[offline], "发送目标："),
            "发送目标：息屏手机（离线）"
        );
    }

    #[test]
    fn ampersand_in_name_is_escaped_for_menus() {

        let line = peer_line(&peer("R&D-PC", "computer", Duration::from_secs(3)));
        assert!(line.contains("R&&D-PC"), "{line}");
        assert!(!line.contains('\t'));
    }

    unsafe fn menu_labels(menu: HMENU) -> Vec<String> {
        let mut out = Vec::new();
        let count = GetMenuItemCount(menu);
        for index in 0..count.max(0) {
            let mut buf = [0u16; 256];
            let n = GetMenuStringW(
                menu,
                index as u32,
                buf.as_mut_ptr(),
                buf.len() as i32,
                MF_BYPOSITION,
            );
            if n > 0 {
                out.push(String::from_utf16_lossy(&buf[..n as usize]));
            }
            let sub = GetSubMenu(menu, index);
            if !sub.is_null() {
                out.extend(menu_labels(sub));
            }
        }
        out
    }

    unsafe fn item_state(menu: HMENU, needle: &str) -> Option<u32> {
        for index in 0..GetMenuItemCount(menu).max(0) {
            let mut buf = [0u16; 256];
            let n = GetMenuStringW(
                menu,
                index as u32,
                buf.as_mut_ptr(),
                buf.len() as i32,
                MF_BYPOSITION,
            );
            if n > 0 && String::from_utf16_lossy(&buf[..n as usize]).contains(needle) {
                return Some(GetMenuState(menu, index as u32, MF_BYPOSITION));
            }
            let sub = GetSubMenu(menu, index);
            if !sub.is_null() {
                if let Some(state) = item_state(sub, needle) {
                    return Some(state);
                }
            }
        }
        None
    }

    #[test]
    fn menu_lists_peers_with_state_and_actions() {

        let _g = crate::peers::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::peers::reset_for_test();

        crate::peers::upsert("", "测试机甲", "10.77.0.1", 4321, "phone", true);
        crate::peers::upsert("", "测试平板乙", "10.77.0.2", 4322, "tablet", true);

        unsafe {
            let menu = build_menu();
            assert!(!menu.is_null(), "菜单没建出来");
            let labels = menu_labels(menu);
            DestroyMenu(menu);

            for label in &labels {
                println!("  [菜单] {label}");
            }

            let text = labels.join(" | ");

            assert!(
                labels.iter().any(|l| l.contains("测试机甲（手机）")),
                "{text}"
            );
            assert!(
                labels
                    .iter()
                    .any(|l| l.contains("测试平板乙（平板）")),
                "{text}"
            );
            assert!(
                !labels.iter().any(|l| l.contains('●') || l.contains('○')),
                "菜单里不该再有圆点标记：{text}"
            );
            assert!(
                !text.contains("同时发给"),
                "群发开关已经换成「发送目标」多选：{text}"
            );
            assert!(
                text.contains("发送目标：未选择"),
                "没勾设备时标题该是「未选择」：{text}"
            );
            assert!(
                text.contains("重新扫描局域网"),
                "「重新扫描」应该在发送目标二级菜单里：{text}"
            );

            assert!(
                labels.iter().any(|l| l.contains("打开接收文件夹")),
                "{text}"
            );

            assert!(
                labels.iter().any(|l| l.contains("开机自启动")),
                "{text}"
            );

            let pos_tab = labels.iter().position(|l| l.contains("测试平板乙")).unwrap();
            let pos_ph = labels.iter().position(|l| l.contains("测试机甲")).unwrap();
            assert!(pos_tab < pos_ph, "菜单顺序不稳定: {text}");

            assert!(text.contains("发送文件到手机"), "{text}");
            assert!(text.contains("发送剪贴板文本"), "{text}");
        }
    }

    #[test]
    fn target_menu_is_multi_select_and_greys_offline() {
        let _g = crate::peers::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::peers::reset_for_test();

        crate::peers::upsert("", "在线甲", "10.78.0.1", 4001, "phone", true);
        crate::peers::upsert("", "在线乙", "10.78.0.2", 4002, "tablet", true);
        crate::peers::upsert_aged("", "熄屏丙", "10.78.0.3", 4003, "phone", Duration::from_secs(30));

        crate::peers::upsert_aged("", "很久以前", "10.78.0.4", 4004, "phone", Duration::from_secs(3600));

        let picked = crate::peers::snapshot()
            .into_iter()
            .find(|p| p.host == "10.78.0.1")
            .expect("在线甲 应该在表里");
        crate::peers::toggle_target(&picked);

        unsafe {
            let menu = build_menu();
            assert!(!menu.is_null());
            let labels = menu_labels(menu);
            let checked = item_state(menu, "在线甲（手机）");
            let offline = item_state(menu, "熄屏丙（手机");
            let old = item_state(menu, "很久以前");
            let single = item_state(menu, "在线乙（平板）");
            DestroyMenu(menu);

            let text = labels.join(" | ");
            assert!(checked.expect("在线甲 不见了") & MF_CHECKED != 0, "{text}");
            assert!(single.expect("在线乙 不见了") & MF_CHECKED == 0, "{text}");
            assert!(
                single.expect("在线乙 不见了") & MF_GRAYED == 0,
                "在线的要能点：{text}"
            );
            assert!(
                offline.expect("熄屏丙 不见了") & MF_GRAYED != 0,
                "离线的必须灰掉：{text}"
            );
            assert!(
                old.expect("离线设备不该从菜单消失") & MF_GRAYED != 0,
                "离线一小时也只是灰着，不许消失：{text}"
            );
            assert!(text.contains("重新扫描局域网"), "{text}");
            assert!(text.contains("清除选择"), "已经勾了设备，要给清除入口：{text}");
        }

        crate::peers::upsert_aged("", "在线甲", "10.78.0.1", 4001, "phone", Duration::from_secs(30));
        unsafe {
            let menu = build_menu();
            let labels = menu_labels(menu);
            let state = item_state(menu, "在线甲（手机");
            DestroyMenu(menu);
            let text = labels.join(" | ");
            let state = state.expect("在线甲 还在列表里");
            assert!(state & MF_CHECKED == 0, "离线即掉勾：{text}");
            assert!(state & MF_GRAYED != 0, "离线即灰：{text}");
            assert!(text.contains("发送目标：未选择"), "{text}");
            assert!(text.contains("1 台离线"), "离线台数要在标题上：{text}");
            assert!(text.contains("清除选择"), "全离线时也得能清：{text}");
        }

        let second = crate::peers::snapshot()
            .into_iter()
            .find(|p| p.host == "10.78.0.2")
            .expect("在线乙 应该在表里");
        crate::peers::toggle_target(&second);

        unsafe {
            let menu = build_menu();
            let labels = menu_labels(menu);
            DestroyMenu(menu);
            let text = labels.join(" | ");
            assert!(text.contains("在线乙"), "{text}");
            assert!(text.contains("1 台离线"), "{text}");
        }
        crate::peers::reset_for_test();
    }

    #[test]
    fn autostart_item_follows_registry_state() {
        let _g = crate::peers::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe {
            let menu = build_menu();
            assert!(!menu.is_null(), "菜单没建出来");
            let state = GetMenuState(menu, ID_AUTOSTART as u32, MF_BYCOMMAND);
            DestroyMenu(menu);
            assert_ne!(state, u32::MAX, "菜单里找不到开机自启动项");
            assert_eq!(
                state & MF_CHECKED != 0,
                crate::autostart::is_enabled(),
                "勾选状态没跟注册表同步"
            );
        }
    }

    #[test]
    fn peer_name_omits_unknown_kind() {
        assert_eq!(peer_name(&peer("手机", "phone", Duration::ZERO)), "手机（手机）");
        assert_eq!(peer_name(&peer("怪东西", "", Duration::ZERO)), "怪东西");
    }
}
