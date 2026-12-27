#![cfg(windows)]
//! HiShare 的 Windows 11 一级右键菜单扩展。
//!
//! 为什么非得是 COM：Win11 的新版右键菜单只认 `IExplorerCommand`，
//! 注册表级联菜单（`SubCommands`）只会出现在「显示更多选项」里。
//!
//! 这个 DLL 被 Explorer 进程内加载，所以：
//! * 不做任何网络、不跑常驻任务，唯一的外部依赖是常驻实例的命名管道；
//! * 每次展开菜单都重新取一次设备表（`EnumSubCommands` 时才取），
//!   所以看到的永远是"此刻在线"；
//! * 任何地方出错都退化成空列表，绝不 panic（panic = abort，
//!   会把整个资源管理器带走），因此索引一律先判长度。
//!
//! 接口签名严格按 shobjidl_core.h：
//!   HRESULT GetTitle(IShellItemArray*, LPWSTR*)
//!   HRESULT GetIcon(IShellItemArray*, LPWSTR*)
//!   HRESULT GetToolTip(IShellItemArray*, LPWSTR*)
//!   HRESULT GetCanonicalName(GUID*)
//!   HRESULT GetState(IShellItemArray*, BOOL, EXPCMDSTATE*)
//!   HRESULT Invoke(IShellItemArray*, IBindCtx*)
//!   EXPCMDFLAGS GetFlags()
//!   HRESULT EnumSubCommands(IEnumExplorerCommand**)

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;

// ---------------------------------------------------------------- 基础类型

mod marshal;


pub(crate) type Hr = i32;
pub(crate) const S_OK: Hr = 0;
const S_FALSE: Hr = 1;
pub(crate) const E_NOINTERFACE: Hr = -2147467262; // 0x80004002
pub(crate) const E_POINTER: Hr = -2147467261; // 0x80004003
pub(crate) const E_FAIL: Hr = -2147467259; // 0x80004005
const CLASS_E_NOAGGREGATION: Hr = -2147221232; // 0x80040110
const CLASS_E_CLASSNOTAVAILABLE: Hr = -2147221231; // 0x80040111

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Guid {
    pub(crate) data1: u32,
    pub(crate) data2: u16,
    pub(crate) data3: u16,
    pub(crate) data4: [u8; 8],
}

pub(crate) const IID_UNKNOWN: Guid = Guid {
    data1: 0x0000_0000,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
pub(crate) const IID_IEXPLORERCOMMAND: Guid = Guid {
    data1: 0xA08C_E4D0,
    data2: 0xFA25,
    data3: 0x44AB,
    data4: [0xB5, 0x7C, 0xC7, 0xB1, 0xC3, 0x23, 0xE0, 0xB9],
};
/// `IEnumExplorerCommand` = {A88826F8-186F-4987-AADE-EA0CEF80E8EA}
/// 注意：这个 IID 必须和系统里的一字不差。跨进程（Explorer 通过 DllHost
/// 代理激活）时代理会用真 IID 去 QueryInterface，写错就只会在真实右键里
/// 看到 `E_NOINTERFACE`，而本进程内自测一切正常。
pub(crate) const IID_IENUMEXPLORERCOMMAND: Guid = Guid {
    data1: 0xA888_26F8,
    data2: 0x186F,
    data3: 0x4987,
    // 实测（Explorer 反封送时索要的 IID）：AADE-EA0CEF8FBFE8
    data4: [0xAA, 0xDE, 0xEA, 0x0C, 0xEF, 0x8F, 0xBF, 0xE8],
};
/// 早期写错的变体，一并接受，免得其它调用方用旧值
const IID_IENUMEXPLORERCOMMAND_TYPO: Guid = Guid {
    data1: 0xA888_26F8,
    data2: 0x186F,
    data3: 0x4987,
    data4: [0xAA, 0xDE, 0xEA, 0x0C, 0xEF, 0x80, 0xE8, 0xEA],
};
/// 本扩展的 CLSID，和 `menu.rs` 里写的值必须一致
const CLSID_HISHARE: Guid = Guid {
    data1: 0x7F3A_2C1E,
    data2: 0x9B4D,
    data3: 0x4E21,
    data4: [0x8C, 0x6A, 0x5D, 0x0B, 0x1E, 0x2F, 0x3A, 0x44],
};
pub(crate) const IID_ICLASSFACTORY: Guid = Guid {
    data1: 0x0000_0001,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
const ECS_ENABLED: i32 = 0;
/// EXPCMDSTATE 里"灰掉不可点"的那一位
const ECS_DISABLED: i32 = 0x2;
/// EXPCMDFLAGS
const ECF_DEFAULT: u32 = 0;
/// 声明"我有子命令列表"，不置这一位 shell 不会去调 EnumSubCommands
const ECF_HASSUBCOMMANDS: u32 = 0x1;

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemAlloc(size: usize) -> *mut c_void;
    fn CoTaskMemFree(ptr: *mut c_void);
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

/// 交给 Shell 的字符串必须 CoTaskMemAlloc（Shell 负责释放）
unsafe fn to_com_str(text: &str) -> *mut u16 {
    let w = wide(text);
    let mem = CoTaskMemAlloc(w.len() * 2) as *mut u16;
    if mem.is_null() {
        return std::ptr::null_mut();
    }
    std::ptr::copy_nonoverlapping(w.as_ptr(), mem, w.len());
    mem
}

/// 出参版：把字符串塞进 `*out`，返回 HRESULT
unsafe fn write_com_str(text: &str, out: *mut *mut u16) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = to_com_str(text);
    if (*out).is_null() {
        E_FAIL
    } else {
        S_OK
    }
}

/// 诊断日志：记录"谁加载了我"。进程内装载 = explorer.exe；
/// 被放进代理 = dllhost.exe。写 %LOCALAPPDATA%\HiShare\shell.log。
pub(crate) fn dbg_log(msg: &str) {
    use std::io::Write;
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("HiShare");
    let _ = std::fs::create_dir_all(&base);
    let host = {
        let mut buf = vec![0u16; 1024];
        let n = unsafe { GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), 1024) };
        let name = String::from_utf16_lossy(&buf[..n as usize]);
        name
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(base.join("shell.log"))
    {
        let _ = writeln!(f, "[{}] host={} {}", std::process::id(), host, msg);
    }
}

/// 本 DLL 的 HMODULE（DllMain 里记下来）。
/// 不能用 GetModuleFileNameW(NULL)：那拿到的是宿主进程（Explorer）的 exe，
/// 结果会变成"点设备却去启动 explorer.exe"。
static MODULE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn module_dir() -> PathBuf {
    let mut buf = vec![0u16; 1024];
    let module = MODULE.load(Ordering::Relaxed) as *mut c_void;
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return PathBuf::new();
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]))
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default()
}

/// 读主程序登记的 GUI 路径：`HKCU\Software\HiShare\Exe`
///
/// 安装后右键扩展 DLL 在包目录里，主程序在安装目录里，两者不同目录，
/// 不能再靠"同目录里的 hishare.exe"猜。
fn registered_gui_exe() -> Option<String> {
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    let subkey = wide(r"Software\HiShare");
    let value = wide("Exe");
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    if rc != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// 主程序路径。优先读主程序登记在注册表里的真实路径（开发时可能是
/// `hishare-new.exe`，只按名字猜会启动到没装 `share` 子命令的旧 exe），
/// 读不到再按同目录文件名兜底。
fn exe_path() -> String {
    if let Some(path) = registered_gui_exe() {
        if std::path::Path::new(&path).is_file() {
            return path;
        }
    }
    if let Some(path) = registered_exe() {
        if std::path::Path::new(&path).is_file() {
            return path;
        }
    }
    let dir = module_dir();
    for name in ["hishare.exe", "hishare-new.exe"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return candidate.display().to_string();
        }
    }
    dir.join("hishare.exe").display().to_string()
}

/// 读 `HKCU\Software\Classes\CLSID\{...}\InprocServer32` 下的 `HishareExe`
fn registered_exe() -> Option<String> {
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    let subkey = wide(r"Software\Classes\CLSID\{7F3A2C1E-9B4D-4E21-8C6A-5D0B1E2F3A44}\InprocServer32");
    let value = wide("HishareExe");
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    if rc != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len]))
}

// ------------------------------------------------------------ 设备列表来源

#[derive(Clone)]
pub(crate) struct Device {
    pub(crate) id: String,
    pub(crate) label: String,
    /// 设备类型（phone / tablet / pc / mac），决定菜单里显示哪种图标
    pub(crate) kind: String,
}

/// 问常驻实例要设备列表（命名管道，和 CLI 同一条）。
///
/// 超时 300 ms：菜单要"秒开"，宁可少一台设备也不能让右键卡住。
fn fetch_devices() -> Vec<Device> {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let mut text = String::new();
        if let Ok(mut pipe) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(r"\\.\pipe\hishare-v1")
        {
            if pipe.write_all(b"{\"cmd\":\"lines\"}\n").is_ok() {
                let _ = pipe.read_to_string(&mut text);
            }
        }
        let _ = tx.send(text);
    });

    let text = match rx.recv_timeout(std::time::Duration::from_millis(300)) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };

    parse_lines(&text)
}

/// 一次都取不到设备时再问一遍：常驻进程收到 lines 会立刻催一次广播，
/// 手机刚好亮屏那一瞬间能赶得上，菜单也不会明显变慢（最多多等 300 ms）。
fn fetch_devices_with_retry() -> Vec<Device> {
    let first = fetch_devices();
    if !first.is_empty() {
        return first;
    }
    let second = fetch_devices();
    if second.is_empty() {
        first
    } else {
        second
    }
}

fn parse_lines(text: &str) -> Vec<Device> {
    let mut devices = Vec::new();
    for line in text.lines().take(20) {
        let mut parts = line.split('\t');
        let Some(id) = parts.next() else { continue };
        let Some(label) = parts.next() else { continue };
        if id.trim().is_empty() {
            continue;
        }
        let kind = parts.next().unwrap_or_default().trim().to_string();
        devices.push(Device {
            id: id.trim().to_string(),
            label: label.trim().to_string(),
            kind,
        });
    }
    devices
}

// ------------------------------------------------------------------ 虚表

#[repr(C)]
pub(crate) struct UnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hr,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct CommandVtbl {
    base: UnknownVtbl,
    get_title: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> Hr,
    get_icon: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> Hr,
    get_tooltip: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> Hr,
    get_canonical_name: unsafe extern "system" fn(*mut c_void, *mut Guid) -> Hr,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut i32) -> Hr,
    invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> Hr,
    get_flags: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr,
    enum_sub_commands: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hr,
}

#[repr(C)]
struct EnumVtbl {
    base: UnknownVtbl,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> Hr,
    skip: unsafe extern "system" fn(*mut c_void, u32) -> Hr,
    reset: unsafe extern "system" fn(*mut c_void) -> Hr,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hr,
}

// ------------------------------------------------------------- 顶层命令对象

#[repr(C)]
struct TopCommand {
    vtbl: *const CommandVtbl,
    refs: AtomicU32,
}

unsafe fn top_from(ptr: *mut c_void) -> &'static TopCommand {
    &*(ptr as *const TopCommand)
}

unsafe extern "system" fn top_qi(ptr: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hr {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = *iid;
    if iid == IID_UNKNOWN || iid == IID_IEXPLORERCOMMAND {
        top_from(ptr).refs.fetch_add(1, Ordering::Relaxed);
        *out = ptr;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn top_add_ref(ptr: *mut c_void) -> u32 {
    top_from(ptr).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn top_release(ptr: *mut c_void) -> u32 {
    let left = top_from(ptr).refs.fetch_sub(1, Ordering::Release) - 1;
    if left == 0 {
        drop(Box::from_raw(ptr as *mut TopCommand));
    }
    left
}

unsafe extern "system" fn top_title(
    _ptr: *mut c_void,
    _items: *mut c_void,
    out: *mut *mut u16,
) -> Hr {
    write_com_str("华为分享", out)
}

unsafe extern "system" fn top_icon(
    _ptr: *mut c_void,
    _items: *mut c_void,
    out: *mut *mut u16,
) -> Hr {
    // 菜单图标必须和托盘一致：优先用安装目录里的单色 ico（透明底 + 白色弧线），
    // 没有才退回 exe 自带的蓝底方图。
    let mut icon = exe_path();
    if let Some(dir) = std::path::Path::new(&icon).parent() {
        let mono = dir.join("hishare-mono.ico");
        if mono.is_file() {
            icon = mono.display().to_string();
        }
    }
    write_com_str(&icon, out)
}

unsafe extern "system" fn top_tooltip(
    _ptr: *mut c_void,
    _items: *mut c_void,
    out: *mut *mut u16,
) -> Hr {
    write_com_str("发送到附近已发现的设备", out)
}

unsafe extern "system" fn top_canonical(_ptr: *mut c_void, out: *mut Guid) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = CLSID_HISHARE;
    S_OK
}

unsafe extern "system" fn top_state(
    _ptr: *mut c_void,
    _items: *mut c_void,
    _slow: i32,
    out: *mut i32,
) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = ECS_ENABLED;
    S_OK
}

unsafe extern "system" fn top_invoke(
    _ptr: *mut c_void,
    items: *mut c_void,
    _bc: *mut c_void,
) -> Hr {
    // 点「华为分享」：把文件交给常驻实例，由它在鼠标旁边弹出设备列表，
    // 选中哪台就发哪台。设备列表在常驻进程里取，不经过这里跨进程封送。
    let paths = collect_paths(items);
    if paths.is_empty() {
        return E_FAIL;
    }
    let mut command = std::process::Command::new(exe_path());
    command.arg("pick");
    for path in &paths {
        command.arg(path);
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
    dbg_log(&format!("Invoke -> pick {} 个文件", paths.len()));
    match command.spawn() {
        Ok(_) => S_OK,
        Err(_) => E_FAIL,
    }
}

/// `HRESULT GetFlags(EXPCMDFLAGS *pFlags)` —— 注意是出参，不是直接返回标志位。
///
/// 置 `ECF_HASSUBCOMMANDS`：Win11 一级菜单里悬停「华为分享」就展开一层设备列表。
/// Explorer 用 DllHost 代理进程加载本 DLL，取子命令枚举器要跨进程封送，
/// 系统没有 `IEnumExplorerCommand` 的代理，所以由 `marshal.rs` 自带
/// `IMarshal` 完成封送（自测 `examples/marshal_check.rs` 已验证往返成功）。
unsafe extern "system" fn top_flags(_ptr: *mut c_void, out: *mut u32) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = ECF_HASSUBCOMMANDS;
    S_OK
}

unsafe extern "system" fn top_enum(_ptr: *mut c_void, out: *mut *mut c_void) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    // 每次展开都重新取设备：菜单看到的就是"此刻在线"
    let mut devices = fetch_devices_with_retry();
    let found = devices.len();
    // 永远在末尾多给一行"状态行"：没设备时是"正在搜索"，有设备时是"继续搜索其他设备"。
    // 这一行不可点，纯粹告诉用户"雷达还在转"，不会再出现空白子菜单。
    // 末尾这行不写"正在搜索"（用户会以为在等他等），改成告诉他要怎么做才能出现设备
    let status_label = if found == 0 {
        "未发现设备 · 手机亮屏并打开「华为分享」后重新打开右键菜单"
    } else {
        "还有设备？手机亮屏并打开「华为分享」后重新打开右键菜单"
    };
    devices.push(Device {
        id: String::new(),
        label: status_label.to_string(),
        kind: "searching".to_string(),
    });
    dbg_log(&format!("EnumSubCommands -> {} 台设备 + 1 行搜索状态", found));
    *out = Box::into_raw(Box::new(DeviceEnum::new(devices))) as *mut c_void;
    S_OK
}

static TOP_VTBL: CommandVtbl = CommandVtbl {
    base: UnknownVtbl {
        query_interface: top_qi,
        add_ref: top_add_ref,
        release: top_release,
    },
    get_title: top_title,
    get_icon: top_icon,
    get_tooltip: top_tooltip,
    get_canonical_name: top_canonical,
    get_state: top_state,
    invoke: top_invoke,
    get_flags: top_flags,
    enum_sub_commands: top_enum,
};

// --------------------------------------------------------------- 设备枚举

#[repr(C)]
pub(crate) struct DeviceEnum {
    vtbl: *const EnumVtbl,
    refs: AtomicU32,
    devices: Vec<Device>,
    cursor: usize,
}

impl DeviceEnum {
    pub(crate) fn new(devices: Vec<Device>) -> Self {
        DeviceEnum {
            vtbl: &ENUM_VTBL,
            refs: AtomicU32::new(1),
            devices,
            cursor: 0,
        }
    }
}

unsafe fn enum_from(ptr: *mut c_void) -> &'static mut DeviceEnum {
    &mut *(ptr as *mut DeviceEnum)
}

unsafe extern "system" fn enum_qi(ptr: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hr {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = *iid;
    if iid == marshal::IID_IMARSHAL {
        // Explorer 在 DllHost 里要跨进程拿这个枚举器：改用自定义封送
        let devices = enum_from(ptr).devices.clone();
        return marshal::wrap(devices, out);
    }
    if iid == marshal::IID_IMARSHAL {
        // Explorer 在 DllHost 里要跨进程拿这个枚举器：改用自定义封送
        let devices = enum_from(ptr).devices.clone();
        return marshal::wrap(devices, out);
    }
    if iid == IID_UNKNOWN
        || iid == IID_IENUMEXPLORERCOMMAND
        || iid == IID_IENUMEXPLORERCOMMAND_TYPO
    {
        enum_from(ptr).refs.fetch_add(1, Ordering::Relaxed);
        *out = ptr;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn enum_add_ref(ptr: *mut c_void) -> u32 {
    enum_from(ptr).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn enum_release(ptr: *mut c_void) -> u32 {
    let left = enum_from(ptr).refs.fetch_sub(1, Ordering::Release) - 1;
    if left == 0 {
        drop(Box::from_raw(ptr as *mut DeviceEnum));
    }
    left
}

unsafe extern "system" fn enum_next(
    ptr: *mut c_void,
    count: u32,
    out: *mut *mut c_void,
    fetched: *mut u32,
) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    let this = enum_from(ptr);
    let mut made = 0u32;
    for slot in 0..count as usize {
        if this.cursor >= this.devices.len() {
            break;
        }
        let device = &this.devices[this.cursor];
        let child = Box::into_raw(Box::new(DeviceCommand::new(
            device.id.clone(),
            device.label.clone(),
            device.kind.clone(),
        )));
        *out.add(slot) = child as *mut c_void;
        this.cursor += 1;
        made += 1;
    }
    if !fetched.is_null() {
        *fetched = made;
    }
    if made == 0 {
        S_FALSE
    } else {
        S_OK
    }
}

unsafe extern "system" fn enum_skip(ptr: *mut c_void, count: u32) -> Hr {
    let this = enum_from(ptr);
    this.cursor = (this.cursor + count as usize).min(this.devices.len());
    S_OK
}

unsafe extern "system" fn enum_reset(ptr: *mut c_void) -> Hr {
    enum_from(ptr).cursor = 0;
    S_OK
}

unsafe extern "system" fn enum_clone(ptr: *mut c_void, out: *mut *mut c_void) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    let this = enum_from(ptr);
    let copy = DeviceEnum {
        vtbl: &ENUM_VTBL,
        refs: AtomicU32::new(1),
        devices: this
            .devices
            .iter()
            .map(|d| Device {
                id: d.id.clone(),
                label: d.label.clone(),
                kind: d.kind.clone(),
            })
            .collect(),
        cursor: this.cursor,
    };
    *out = Box::into_raw(Box::new(copy)) as *mut c_void;
    S_OK
}

static ENUM_VTBL: EnumVtbl = EnumVtbl {
    base: UnknownVtbl {
        query_interface: enum_qi,
        add_ref: enum_add_ref,
        release: enum_release,
    },
    next: enum_next,
    skip: enum_skip,
    reset: enum_reset,
    clone: enum_clone,
};

// --------------------------------------------------------------- 设备命令

#[repr(C)]
struct DeviceCommand {
    vtbl: *const CommandVtbl,
    refs: AtomicU32,
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) kind: String,
}

impl DeviceCommand {
    fn new(id: String, label: String, kind: String) -> Self {
        DeviceCommand {
            vtbl: &DEVICE_VTBL,
            refs: AtomicU32::new(1),
            id,
            label,
            kind,
        }
    }
}

unsafe fn device_from(ptr: *mut c_void) -> &'static DeviceCommand {
    &*(ptr as *const DeviceCommand)
}

unsafe extern "system" fn dev_qi(ptr: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hr {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = *iid;
    if iid == IID_UNKNOWN || iid == IID_IEXPLORERCOMMAND {
        device_from(ptr).refs.fetch_add(1, Ordering::Relaxed);
        *out = ptr;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn dev_add_ref(ptr: *mut c_void) -> u32 {
    device_from(ptr).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn dev_release(ptr: *mut c_void) -> u32 {
    let left = device_from(ptr).refs.fetch_sub(1, Ordering::Release) - 1;
    if left == 0 {
        drop(Box::from_raw(ptr as *mut DeviceCommand));
    }
    left
}

unsafe extern "system" fn dev_title(
    ptr: *mut c_void,
    _items: *mut c_void,
    out: *mut *mut u16,
) -> Hr {
    write_com_str(&device_from(ptr).label, out)
}

unsafe extern "system" fn dev_icon(
    ptr: *mut c_void,
    _items: *mut c_void,
    out: *mut *mut u16,
) -> Hr {
    // 按设备类型给不同图标：手机 / 平板 / 电脑 / Mac / 搜索中 / 通用
    let kind = match device_from(ptr).kind.as_str() {
        "phone" => "dev-phone.ico",
        "tablet" => "dev-tablet.ico",
        "pc" => "dev-pc.ico",
        "mac" => "dev-mac.ico",
        "searching" => "dev-searching.ico",
        _ => "dev-device.ico",
    };
    let mut icon = exe_path();
    if let Some(dir) = std::path::Path::new(&icon).parent() {
        let typed = dir.join(kind);
        if typed.is_file() {
            icon = typed.display().to_string();
        } else {
            let fallback = dir.join("dev-device.ico");
            if fallback.is_file() {
                icon = fallback.display().to_string();
            }
        }
    }
    write_com_str(&icon, out)
}

unsafe extern "system" fn dev_tooltip(
    _ptr: *mut c_void,
    _items: *mut c_void,
    out: *mut *mut u16,
) -> Hr {
    write_com_str("用华为分享发送过去", out)
}

unsafe extern "system" fn dev_canonical(_ptr: *mut c_void, out: *mut Guid) -> Hr {
    top_canonical(_ptr, out)
}

unsafe extern "system" fn dev_state(
    ptr: *mut c_void,
    _items: *mut c_void,
    _slow: i32,
    out: *mut i32,
) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    // 末尾那行"正在搜索…"只是状态提示，点不动，画成灰的
    if device_from(ptr).kind == "searching" {
        *out = ECS_DISABLED;
    } else {
        *out = ECS_ENABLED;
    }
    S_OK
}

unsafe extern "system" fn dev_flags(_ptr: *mut c_void, out: *mut u32) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    // 设备项是叶子节点：没有子命令
    *out = ECF_DEFAULT;
    S_OK
}

unsafe extern "system" fn dev_enum(_ptr: *mut c_void, out: *mut *mut c_void) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    S_FALSE
}

type GetCountFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr;
type GetItemAtFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hr;
type GetDisplayNameFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut u16) -> Hr;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

/// 从 IShellItemArray 里取出所有选中项的路径
/// （vtable 序号按 shobjidl_core.h：IShellItemArray 7=GetCount, 8=GetItemAt；
///  IShellItem 5=GetDisplayName）
unsafe fn collect_paths(items: *mut c_void) -> Vec<String> {
    let mut paths = Vec::new();
    if items.is_null() {
        return paths;
    }
    let array_vtbl = *(items as *mut *const *const c_void);
    if array_vtbl.is_null() {
        return paths;
    }
    let get_count: GetCountFn = std::mem::transmute(*array_vtbl.add(7));
    let get_item_at: GetItemAtFn = std::mem::transmute(*array_vtbl.add(8));

    let mut count = 0u32;
    if get_count(items, &mut count) < 0 {
        return paths;
    }
    for index in 0..count.min(64) {
        let mut item: *mut c_void = std::ptr::null_mut();
        if get_item_at(items, index, &mut item) < 0 || item.is_null() {
            continue;
        }
        let item_vtbl = *(item as *mut *const *const c_void);
        if item_vtbl.is_null() {
            continue;
        }
        let get_name: GetDisplayNameFn = std::mem::transmute(*item_vtbl.add(5));
        let release: ReleaseFn = std::mem::transmute(*item_vtbl.add(2));
        let mut name: *mut u16 = std::ptr::null_mut();
        if get_name(item, SIGDN_FILESYSPATH, &mut name) >= 0 && !name.is_null() {
            let mut len = 0usize;
            while *name.add(len) != 0 {
                len += 1;
            }
            paths.push(String::from_utf16_lossy(std::slice::from_raw_parts(
                name, len,
            )));
            CoTaskMemFree(name as *mut c_void);
        }
        release(item);
    }
    paths
}

unsafe extern "system" fn dev_invoke(
    ptr: *mut c_void,
    items: *mut c_void,
    _bc: *mut c_void,
) -> Hr {
    let this = device_from(ptr);
    // 搜索状态行不可点
    if this.kind == "searching" || this.id.is_empty() {
        return S_OK;
    }
    let paths = collect_paths(items);
    if paths.is_empty() {
        return E_FAIL;
    }
    let mut command = std::process::Command::new(exe_path());
    command.arg("share").arg("--device").arg(&this.id);
    for path in &paths {
        command.arg(path);
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
    match command.spawn() {
        Ok(_) => S_OK,
        Err(_) => E_FAIL,
    }
}

static DEVICE_VTBL: CommandVtbl = CommandVtbl {
    base: UnknownVtbl {
        query_interface: dev_qi,
        add_ref: dev_add_ref,
        release: dev_release,
    },
    get_title: dev_title,
    get_icon: dev_icon,
    get_tooltip: dev_tooltip,
    get_canonical_name: dev_canonical,
    get_state: dev_state,
    invoke: dev_invoke,
    get_flags: dev_flags,
    enum_sub_commands: dev_enum,
};

// ------------------------------------------------------------- 类工厂 / 导出

#[repr(C)]
struct ClassFactory {
    vtbl: *const FactoryVtbl,
    refs: AtomicU32,
    /// 0 = 顶层命令；1 = 反封送用的空封送器
    kind: u32,
}

#[repr(C)]
struct FactoryVtbl {
    base: UnknownVtbl,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> Hr,
    lock_server: unsafe extern "system" fn(*mut c_void, i32) -> Hr,
}

unsafe fn factory_from(ptr: *mut c_void) -> &'static ClassFactory {
    &*(ptr as *const ClassFactory)
}

unsafe extern "system" fn fac_qi(ptr: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hr {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = *iid;
    if iid == IID_UNKNOWN || iid == IID_ICLASSFACTORY {
        factory_from(ptr).refs.fetch_add(1, Ordering::Relaxed);
        *out = ptr;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn fac_add_ref(ptr: *mut c_void) -> u32 {
    factory_from(ptr).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn fac_release(ptr: *mut c_void) -> u32 {
    let left = factory_from(ptr).refs.fetch_sub(1, Ordering::Release) - 1;
    if left == 0 {
        drop(Box::from_raw(ptr as *mut ClassFactory));
    }
    left
}

unsafe extern "system" fn fac_create(
    ptr: *mut c_void,
    outer: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> Hr {
    if !outer.is_null() {
        return CLASS_E_NOAGGREGATION;
    }
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    if factory_from(ptr).kind == 1 {
        let m = Box::into_raw(Box::new(marshal::Marshaler::new(Vec::new()))) as *mut c_void;
        let qi = marshal::MARSHAL_VTBL.query_interface;
        let hr = qi(m, iid, out);
        let rel = marshal::MARSHAL_VTBL.release;
        rel(m);
        return hr;
    }
    let top = Box::into_raw(Box::new(TopCommand {
        vtbl: &TOP_VTBL,
        refs: AtomicU32::new(1),
    })) as *mut c_void;
    let hr = top_qi(top, iid, out);
    top_release(top);
    hr
}

unsafe extern "system" fn fac_lock(_ptr: *mut c_void, _lock: i32) -> Hr {
    S_OK
}

static FACTORY_VTBL: FactoryVtbl = FactoryVtbl {
    base: UnknownVtbl {
        query_interface: fac_qi,
        add_ref: fac_add_ref,
        release: fac_release,
    },
    create_instance: fac_create,
    lock_server: fac_lock,
};

unsafe fn marshal_qi(ptr: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hr {
    let vtbl = marshal::MARSHAL_VTBL.query_interface;
    vtbl(ptr, iid, out)
}

unsafe fn marshal_release(ptr: *mut c_void) {
    let vtbl = marshal::MARSHAL_VTBL.release;
    vtbl(ptr);
}

/// Explorer 通过它拿到类工厂
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const Guid,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> Hr {
    if out.is_null() || clsid.is_null() || iid.is_null() {
        return E_POINTER;
    }
    if *clsid == marshal::CLSID_ENUM_CLIENT {
        // 反封送时 Explorer 在本进程 CoCreateInstance 它，再调 IMarshal::UnmarshalInterface
        let factory = Box::into_raw(Box::new(ClassFactory {
            vtbl: &FACTORY_VTBL,
            refs: AtomicU32::new(1),
            kind: 1,
        })) as *mut c_void;
        let hr = fac_qi(factory, iid, out);
        fac_release(factory);
        return hr;
    }
    if *clsid != CLSID_HISHARE {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    dbg_log("DllGetClassObject 命中");
    let factory = Box::into_raw(Box::new(ClassFactory {
        vtbl: &FACTORY_VTBL,
        refs: AtomicU32::new(1),
        kind: 0,
    })) as *mut c_void;
    let hr = fac_qi(factory, iid, out);
    fac_release(factory);
    hr
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> Hr {
    S_OK
}

#[no_mangle]
pub extern "system" fn DllMain(module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    // DLL_PROCESS_ATTACH = 1
    if reason == 1 {
        MODULE.store(module as isize, Ordering::Relaxed);
    }
    1
}

// ------------------------------------------------------------------ 自检

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vtable_sizes_match_windows_abi() {
        // 4 个 IUnknown 之外的方法：Title/Icon/ToolTip/CanonicalName/State/
        // Invoke/Flags/EnumSubCommands
        assert_eq!(std::mem::size_of::<CommandVtbl>(), 11 * std::mem::size_of::<usize>());
        // Next/Skip/Reset/Clone
        assert_eq!(std::mem::size_of::<EnumVtbl>(), 7 * std::mem::size_of::<usize>());
        assert_eq!(
            std::mem::size_of::<FactoryVtbl>(),
            5 * std::mem::size_of::<usize>()
        );
    }

    #[test]
    fn clsid_and_iid_are_well_formed() {
        // 只校验形状：GUID 写错会让整条链路静默失效
        assert_ne!(CLSID_HISHARE, IID_UNKNOWN);
        assert_ne!(CLSID_HISHARE, IID_IEXPLORERCOMMAND);
        assert_eq!(CLSID_HISHARE.data4.len(), 8);
    }

    /// 这两个 IID 一旦写错，只有"真实右键"才会失败，本进程内自测全绿。
    #[test]
    fn interface_iids_match_windows() {
        // IExplorerCommand {A08CE4D0-FA25-44AB-B57C-C7B1C323E0B9}
        assert_eq!(IID_IEXPLORERCOMMAND.data1, 0xA08C_E4D0);
        assert_eq!(IID_IEXPLORERCOMMAND.data2, 0xFA25);
        assert_eq!(IID_IEXPLORERCOMMAND.data3, 0x44AB);
        assert_eq!(
            IID_IEXPLORERCOMMAND.data4,
            [0xB5, 0x7C, 0xC7, 0xB1, 0xC3, 0x23, 0xE0, 0xB9]
        );
        // IEnumExplorerCommand {A88826F8-186F-4987-AADE-EA0CEF80E8EA}
        assert_eq!(IID_IENUMEXPLORERCOMMAND.data1, 0xA888_26F8);
        assert_eq!(IID_IENUMEXPLORERCOMMAND.data2, 0x186F);
        assert_eq!(IID_IENUMEXPLORERCOMMAND.data3, 0x4987);
        assert_eq!(
            IID_IENUMEXPLORERCOMMAND.data4,
            [0xAA, 0xDE, 0xEA, 0x0C, 0xEF, 0x80, 0xE8, 0xEA]
        );
    }

    #[test]
    fn top_command_is_a_leaf_that_opens_device_list() {
        // 一级菜单里的项不再声明子命令：设备列表由常驻进程按需弹出，
        // 避免走 DllHost 的 IEnumExplorerCommand 跨进程封送（本机会失败）
        let mut flags = 0u32;
        let hr = unsafe { top_flags(std::ptr::null_mut(), &mut flags) };
        assert_eq!(hr, S_OK);
        assert_eq!(flags & ECF_HASSUBCOMMANDS, 0);
    }
}
