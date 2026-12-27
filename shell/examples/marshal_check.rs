//! 自测：验证自定义 IMarshal 能不能把一个"设备枚举器"跨进程送出去。
//!
//! 流程和真实右键一致，只是在同一进程里跑：
//!   1. 拿顶层命令 → EnumSubCommands 得到设备枚举器（进程内，必成功）
//!   2. CoMarshalInterface 把枚举器写进流（Explorer 跨进程时做的就是这步，
//!      以前它直接返回 E_NOINTERFACE）
//!   3. CoUnmarshalInterface 按 CLSID_ENUM_CLIENT 重新造一个（等价于在
//!      Explorer 进程里反封送）
//!   4. 枚举结果，看设备还在不在

use std::ffi::c_void;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(path: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct G {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const CLSID_HISHARE: G = G {
    data1: 0x7F3A_2C1E,
    data2: 0x9B4D,
    data3: 0x4E21,
    data4: [0x8C, 0x6A, 0x5D, 0x0B, 0x1E, 0x2F, 0x3A, 0x44],
};
const IID_IEXPLORERCOMMAND: G = G {
    data1: 0xA08C_E4D0,
    data2: 0xFA25,
    data3: 0x44AB,
    data4: [0xB5, 0x7C, 0xC7, 0xB1, 0xC3, 0x23, 0xE0, 0xB9],
};
const IID_IMARSHAL: G = G {
    data1: 0x0000_0003,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const CLSID_ENUM_CLIENT: G = G {
    data1: 0x7F3A_2C1F,
    data2: 0x9B4D,
    data3: 0x4E21,
    data4: [0x8C, 0x6A, 0x5D, 0x0B, 0x1E, 0x2F, 0x3A, 0x45],
};
const IID_ICLASSFACTORY: G = G {
    data1: 0x0000_0001,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_IENUM: G = G {
    data1: 0xA888_26F8,
    data2: 0x186F,
    data3: 0x4987,
    data4: [0xAA, 0xDE, 0xEA, 0x0C, 0xEF, 0x80, 0xE8, 0xEA],
};

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CreateStreamOnHGlobal(h: *mut c_void, delete: i32, out: *mut *mut c_void) -> i32;
    fn CoMarshalInterface(
        stm: *mut c_void,
        iid: *const G,
        p: *mut c_void,
        ctx: u32,
        reserved: *mut c_void,
        flags: u32,
    ) -> i32;
    fn CoUnmarshalInterface(stm: *mut c_void, iid: *const G, out: *mut *mut c_void) -> i32;
    fn CoCreateInstance(
        clsid: *const G,
        outer: *mut c_void,
        ctx: u32,
        iid: *const G,
        out: *mut *mut c_void,
    ) -> i32;
}

type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
type NextFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32;
type TitleFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> i32;
type SeekFn = unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> i32;

unsafe fn vtbl(p: *mut c_void) -> *const *const c_void {
    *(p as *mut *const *const c_void)
}

fn main() {
    unsafe {
        let hr = CoInitializeEx(std::ptr::null_mut(), 2);
        println!("CoInitializeEx hr={hr:#x}");

        let dll = std::env::var("HISHARE_DLL")
            .unwrap_or_else(|_| "target\\release\\hishare_shell.dll".to_string());
        let wide: Vec<u16> = dll.encode_utf16().chain(std::iter::once(0)).collect();
        let module = LoadLibraryW(wide.as_ptr());
        if module.is_null() {
            println!("加载 DLL 失败: {dll}");
            return;
        }
        let proc = GetProcAddress(module, b"DllGetClassObject\0".as_ptr());
        if proc.is_null() {
            println!("找不到 DllGetClassObject");
            return;
        }
        let get_class: unsafe extern "system" fn(*const G, *const G, *mut *mut c_void) -> i32 =
            std::mem::transmute(proc);

        // DllGetClassObject 要的是"类工厂"的 IID，再用它 CreateInstance
        let mut fac: *mut c_void = std::ptr::null_mut();
        let hr = get_class(&CLSID_HISHARE, &IID_ICLASSFACTORY, &mut fac);
        if hr < 0 {
            println!("拿类工厂失败 hr={hr:#x}");
            return;
        }
        let create: unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            *const G,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*vtbl(fac).add(3));
        let mut top: *mut c_void = std::ptr::null_mut();
        let hr = create(fac, std::ptr::null_mut(), &IID_IEXPLORERCOMMAND, &mut top);
        println!("取顶层命令 hr={hr:#x}");
        if hr < 0 {
            return;
        }

        let v = vtbl(top);
        let enum_sub: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
            std::mem::transmute(*v.add(10));
        let mut en: *mut c_void = std::ptr::null_mut();
        let hr = enum_sub(top, &mut en);
        println!("EnumSubCommands hr={hr:#x}");
        if hr < 0 || en.is_null() {
            return;
        }

        // 探针：反封送时 COM 会 CoCreateInstance 这个 CLSID，先单独验证它造得出来
        let mut probe: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(&CLSID_ENUM_CLIENT, std::ptr::null_mut(), 1, &IID_IMARSHAL, &mut probe);
        println!("CoCreateInstance(反封送类) hr={hr:#x}");

        let mut stm: *mut c_void = std::ptr::null_mut();
        CreateStreamOnHGlobal(std::ptr::null_mut(), 1, &mut stm);
        let hr = CoMarshalInterface(stm, &IID_IENUM, en, 1, std::ptr::null_mut(), 0);
        println!("CoMarshalInterface hr={hr:#x}   （以前这里是 0x80004002）");

        let sv = vtbl(stm);
        let seek: SeekFn = std::mem::transmute(*sv.add(5));
        let _ = seek(stm, 0, 0, std::ptr::null_mut());

        let mut back: *mut c_void = std::ptr::null_mut();
        let hr = CoUnmarshalInterface(stm, &IID_IENUM, &mut back);
        println!("CoUnmarshalInterface hr={hr:#x}   （0 说明 Explorer 那边能重建枚举器）");
        if hr < 0 {
            return;
        }

        let qv = vtbl(back);
        let next: NextFn = std::mem::transmute(*qv.add(3));
        let release: ReleaseFn = std::mem::transmute(*qv.add(2));
        let mut count = 0;
        loop {
            let mut child: *mut c_void = std::ptr::null_mut();
            let mut fetched = 0u32;
            let hr = next(back, 1, &mut child, &mut fetched);
            if hr < 0 || fetched == 0 || child.is_null() {
                break;
            }
            let cv = vtbl(child);
            let get_title: TitleFn = std::mem::transmute(*cv.add(3));
            let child_release: ReleaseFn = std::mem::transmute(*cv.add(2));
            let mut name: *mut u16 = std::ptr::null_mut();
            if get_title(child, std::ptr::null_mut(), &mut name) >= 0 && !name.is_null() {
                let mut len = 0usize;
                while *name.add(len) != 0 {
                    len += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
                println!("  设备 {}: {text}", count + 1);
            }
            child_release(child);
            count += 1;
        }
        println!("跨进程往返后枚举到 {count} 台设备");
        release(back);
    }
}