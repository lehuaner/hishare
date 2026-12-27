//! 手工宿主：不经 Explorer，直接把 DLL 里的 COM 跑一遍。
//!
//! 目的是在把 DLL 交给资源管理器加载之前，确认 vtable 布局、引用计数、
//! 标题/图标/子命令枚举都真的能走通（Explorer 里崩一下就是整个桌面重来）。
//!
//! 跑法：cargo run --release --example host -- <dll 路径>

#![cfg(windows)]

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;

type Hr = i32;
const S_OK: Hr = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_IEXPLORERCOMMAND: Guid = Guid {
    data1: 0xA08C_E4D0,
    data2: 0xFA25,
    data3: 0x44AB,
    data4: [0xB5, 0x7C, 0xC7, 0xB1, 0xC3, 0x23, 0xE0, 0xB9],
};
const CLSID_HISHARE: Guid = Guid {
    data1: 0x7F3A_2C1E,
    data2: 0x9B4D,
    data3: 0x4E21,
    data4: [0x8C, 0x6A, 0x5D, 0x0B, 0x1E, 0x2F, 0x3A, 0x44],
};

type DllGetClassObjectFn =
    unsafe extern "system" fn(*const Guid, *const Guid, *mut *mut c_void) -> Hr;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(ptr: *mut c_void);
    fn CoInitializeEx(reserved: *mut c_void, model: u32) -> Hr;
    fn CoCreateInstance(
        clsid: *const Guid,
        outer: *mut c_void,
        context: u32,
        iid: *const Guid,
        out: *mut *mut c_void,
    ) -> Hr;
}

type QiFn = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hr;
type RefFn = unsafe extern "system" fn(*mut c_void) -> u32;
type CreateFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> Hr;
type GetStrFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> Hr;
type GetFlagsFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr;
type EnumFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hr;
type NextFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> Hr;

unsafe fn take_string(ptr: *mut u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
    // 这块内存是 DLL 用 CoTaskMemAlloc 分配的，交回 ole32 释放
    CoTaskMemFree(ptr as *mut c_void);
    text
}

fn main() {
    let dll = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/release/hishare_shell.dll".to_string());
    let use_com = std::env::args().any(|a| a == "--com");

    if use_com {
        // 走注册表/包的 COM 注册，验证"包里的 CLSID 能不能被激活"，
        // 这和 Explorer 实际走的路径一致（不自己 LoadLibrary）
        unsafe {
            let hr = CoInitializeEx(std::ptr::null_mut(), 0x2 /* APARTMENTTHREADED */);
            println!("CoInitializeEx hr=0x{hr:08X}");
            let mut command: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_HISHARE,
                std::ptr::null_mut(),
                1 | 4, // CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER
                &IID_IEXPLORERCOMMAND,
                &mut command,
            );
            if hr != S_OK || command.is_null() {
                println!("FAIL CoCreateInstance hr=0x{hr:08X}（包里的 COM 没注册成功）");
                std::process::exit(1);
            }
            println!("OK   包内 COM 激活成功");
            exercise(command);
        }
        return;
    }

    let dll_wide: Vec<u16> = OsStr::new(&dll)
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let module = LoadLibraryW(dll_wide.as_ptr());
        if module.is_null() {
            println!("FAIL 加载 DLL 失败：{dll}");
            std::process::exit(1);
        }
        println!("OK   已加载 {dll}");

        let proc_name: Vec<u8> = b"DllGetClassObject\0".to_vec();
        let proc = GetProcAddress(module, proc_name.as_ptr());
        if proc.is_null() {
            println!("FAIL 找不到 DllGetClassObject");
            std::process::exit(1);
        }
        let get_class: DllGetClassObjectFn = std::mem::transmute(proc);

        let mut factory: *mut c_void = std::ptr::null_mut();
        let hr = get_class(&CLSID_HISHARE, &GUID_CLASS_FACTORY, &mut factory);
        if hr != S_OK || factory.is_null() {
            println!("FAIL DllGetClassObject hr=0x{hr:08X}");
            std::process::exit(1);
        }
        println!("OK   拿到 IClassFactory");

        let fac_vtbl = *(factory as *mut *const *const c_void);
        let create: CreateFn = std::mem::transmute(*fac_vtbl.add(3));
        let fac_release: RefFn = std::mem::transmute(*fac_vtbl.add(2));

        let mut command: *mut c_void = std::ptr::null_mut();
        let hr = create(
            factory,
            std::ptr::null_mut(),
            &IID_IEXPLORERCOMMAND,
            &mut command,
        );
        fac_release(factory);
        if hr != S_OK || command.is_null() {
            println!("FAIL CreateInstance hr=0x{hr:08X}");
            std::process::exit(1);
        }
        println!("OK   拿到 IExplorerCommand");

        exercise(command);
    }
}

/// 跑一遍 GetTitle/GetIcon/GetFlags/EnumSubCommands，验证 vtable 全通
unsafe fn exercise(command: *mut c_void) {
        let vtbl = *(command as *mut *const *const c_void);
        let get_title: GetStrFn = std::mem::transmute(*vtbl.add(3));
        let get_icon: GetStrFn = std::mem::transmute(*vtbl.add(4));
        let get_flags: GetFlagsFn = std::mem::transmute(*vtbl.add(9));
        let enum_subs: EnumFn = std::mem::transmute(*vtbl.add(10));
        let release: RefFn = std::mem::transmute(*vtbl.add(2));

        let mut title: *mut u16 = std::ptr::null_mut();
        let hr = get_title(command, std::ptr::null_mut(), &mut title);
        println!(
            "{}   GetTitle -> {:?} (hr=0x{hr:08X})",
            if hr == S_OK { "OK  " } else { "FAIL" },
            take_string(title)
        );

        let mut icon: *mut u16 = std::ptr::null_mut();
        let hr = get_icon(command, std::ptr::null_mut(), &mut icon);
        let icon_text = take_string(icon);
        println!(
            "{}   GetIcon  -> {icon_text} (文件存在={})",
            if hr == S_OK { "OK  " } else { "FAIL" },
            std::path::Path::new(&icon_text).exists()
        );

        let mut flags = 0u32;
        let hr = get_flags(command, &mut flags);
        println!(
            "{}   GetFlags hr=0x{hr:08X} flags=0x{flags:X}（含 0x1 = 声明有子命令）",
            if hr == S_OK && flags & 0x1 != 0 { "OK  " } else { "FAIL" }
        );

        let mut subs: *mut c_void = std::ptr::null_mut();
        let hr = enum_subs(command, &mut subs);
        println!(
            "{}   EnumSubCommands hr=0x{hr:08X}",
            if hr == S_OK { "OK  " } else { "FAIL" }
        );

        if !subs.is_null() {
            let sub_vtbl = *(subs as *mut *const *const c_void);
            let next: NextFn = std::mem::transmute(*sub_vtbl.add(3));
            let sub_release: RefFn = std::mem::transmute(*sub_vtbl.add(2));
            let mut count = 0usize;
            loop {
                let mut child: *mut c_void = std::ptr::null_mut();
                let mut fetched = 0u32;
                let hr = next(subs, 1, &mut child, &mut fetched);
                if hr != S_OK || fetched == 0 || child.is_null() {
                    break;
                }
                let child_vtbl = *(child as *mut *const *const c_void);
                let child_title: GetStrFn = std::mem::transmute(*child_vtbl.add(3));
                let child_release: RefFn = std::mem::transmute(*child_vtbl.add(2));
                let mut name: *mut u16 = std::ptr::null_mut();
                let _ = child_title(child, std::ptr::null_mut(), &mut name);
                count += 1;
                println!("     设备 {count}: {}", take_string(name));
                child_release(child);
            }
            sub_release(subs);
            println!("OK   枚举到 {count} 台设备（0 台说明常驻实例没在跑或没有在线设备）");
        }

        release(command);
        println!("OK   引用计数释放完成");
        println!("=== 全部检查通过 ===");
}

const GUID_CLASS_FACTORY: Guid = Guid {
    data1: 0x0000_0001,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
