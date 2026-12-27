//! 自定义封送（IMarshal）：让"设备枚举器"能穿过进程边界。
//!
//! 背景：Win11 一级菜单里的第三方项只能由 MSIX 包声明，包内 COM 一律由
//! `DllHost.exe` 代理进程加载。Explorer 要展开子菜单，就得拿到
//! `IEnumExplorerCommand` 对象 —— 这一步是跨进程传递对象，需要该接口的
//! 代理/存根（proxy/stub）。本机 HKCR 里没有它的 ProxyStubClsid32，于是
//! `CoMarshalInterface` 直接 `E_NOINTERFACE`（手动挂系统里 IExplorerCommand
//! 的代理也一样失败，因为那个代理不认这个接口）。
//!
//! 解决办法不用 MIDL：只要对象自己实现 `IMarshal`，COM 就会优先走我们的
//! 封送逻辑 —— 我们只把"设备名 + 设备 id 列表"序列化进流，Explorer 那边
//! 再按 `CLSID_ENUM_CLIENT` 把我们的 DLL 加载**进自己进程**，用同样的数据
//! 就地造一个新的枚举器。这样真正跨进程的只有字节，没有对象。
//!
//! 子命令对象（每台设备一个 IExplorerCommand）因此也不必封送：它们是
//! 在 Explorer 进程里新建的本地对象。

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::{
    dbg_log, Device, DeviceEnum, Guid, Hr, E_FAIL, E_NOINTERFACE, E_POINTER, IID_IEXPLORERCOMMAND,
    IID_IENUMEXPLORERCOMMAND, IID_UNKNOWN, S_OK,
};

/// `IMarshal` = {00000003-0000-0000-C000-000000000046}
pub const IID_IMARSHAL: Guid = Guid {
    data1: 0x0000_0003,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

/// 反封送时 Explorer 要 CoCreateInstance 的 CLSID（我们的 DLL，进程内）
pub const CLSID_ENUM_CLIENT: Guid = Guid {
    data1: 0x7F3A_2C1F,
    data2: 0x9B4D,
    data3: 0x4E21,
    data4: [0x8C, 0x6A, 0x5D, 0x0B, 0x1E, 0x2F, 0x3A, 0x45],
};

const MSHCTX_LOCAL: u32 = 1;

#[repr(C)]
pub struct MarshalVtbl {
    pub query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hr,
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub get_unmarshal_class: unsafe extern "system" fn(
        *mut c_void,
        *const Guid,
        *mut c_void,
        u32,
        *mut c_void,
        u32,
        *mut Guid,
    ) -> Hr,
    pub get_marshal_size_max: unsafe extern "system" fn(
        *mut c_void,
        *const Guid,
        *mut c_void,
        u32,
        *mut c_void,
        u32,
        *mut u32,
    ) -> Hr,
    pub marshal_interface: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const Guid,
        *mut c_void,
        u32,
        *mut c_void,
        u32,
    ) -> Hr,
    pub unmarshal_interface:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> Hr,
    pub release_marshal_data: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hr,
    pub disconnect_object: unsafe extern "system" fn(*mut c_void, u32) -> Hr,
}

#[repr(C)]
pub struct Marshaler {
    vtbl: *const MarshalVtbl,
    refs: AtomicU32,
    devices: Vec<Device>,
}

impl Marshaler {
    pub fn new(devices: Vec<Device>) -> Self {
        Marshaler {
            vtbl: &MARSHAL_VTBL,
            refs: AtomicU32::new(1),
            devices,
        }
    }

    /// 取到设备表（封送时用）
    fn devices(&self) -> &[Device] {
        &self.devices
    }
}

unsafe fn marshaler_from(ptr: *mut c_void) -> &'static mut Marshaler {
    &mut *(ptr as *mut Marshaler)
}

/// 把一个枚举器包装成"带自定义封送的副本"，QI(IID_IMarshal) 时回给 COM
pub unsafe fn wrap(devices: Vec<Device>, out: *mut *mut c_void) -> Hr {
    let boxed = Box::into_raw(Box::new(Marshaler::new(devices))) as *mut c_void;
    *out = boxed;
    dbg_log("QI(IMarshal) 命中：改用自定义封送");
    S_OK
}

unsafe extern "system" fn m_qi(ptr: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hr {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = *iid;
    if iid == IID_UNKNOWN || iid == IID_IMARSHAL {
        marshaler_from(ptr).refs.fetch_add(1, Ordering::Relaxed);
        *out = ptr;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn m_add_ref(ptr: *mut c_void) -> u32 {
    marshaler_from(ptr).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn m_release(ptr: *mut c_void) -> u32 {
    let left = marshaler_from(ptr).refs.fetch_sub(1, Ordering::Release) - 1;
    if left == 0 {
        drop(Box::from_raw(ptr as *mut Marshaler));
    }
    left
}

unsafe extern "system" fn m_unmarshal_class(
    _ptr: *mut c_void,
    _riid: *const Guid,
    _pv: *mut c_void,
    _ctx: u32,
    _reserved: *mut c_void,
    _flags: u32,
    out: *mut Guid,
) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = CLSID_ENUM_CLIENT;
    S_OK
}

fn device_blob_len(devices: &[Device]) -> usize {
    4 + devices
        .iter()
        .map(|d| 4 + d.label.len() * 4 + 4 + d.id.len() * 4)
        .sum::<usize>()
}

unsafe extern "system" fn m_size_max(
    ptr: *mut c_void,
    _riid: *const Guid,
    _pv: *mut c_void,
    _ctx: u32,
    _reserved: *mut c_void,
    _flags: u32,
    out: *mut u32,
) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = device_blob_len(marshaler_from(ptr).devices()) as u32;
    S_OK
}

type StreamWriteFn = unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut u32) -> Hr;
type StreamReadFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> Hr;

unsafe fn stream_write(stream: *mut c_void, bytes: &[u8]) -> bool {
    let vtbl = *(stream as *mut *const *const c_void);
    let write: StreamWriteFn = std::mem::transmute(*vtbl.add(4));
    let mut written = 0u32;
    let hr = write(stream, bytes.as_ptr() as *const c_void, bytes.len() as u32, &mut written);
    hr >= 0 && written as usize == bytes.len()
}

unsafe fn stream_read(stream: *mut c_void, want: usize) -> Option<Vec<u8>> {
    let vtbl = *(stream as *mut *const *const c_void);
    let read: StreamReadFn = std::mem::transmute(*vtbl.add(3));
    let mut buf = vec![0u8; want];
    let mut got = 0u32;
    let hr = read(stream, buf.as_mut_ptr() as *mut c_void, want as u32, &mut got);
    if hr < 0 || got as usize != want {
        return None;
    }
    Some(buf)
}

unsafe extern "system" fn m_marshal(
    ptr: *mut c_void,
    stream: *mut c_void,
    _riid: *const Guid,
    _pv: *mut c_void,
    _ctx: u32,
    _reserved: *mut c_void,
    _flags: u32,
) -> Hr {
    if stream.is_null() {
        return E_POINTER;
    }
    let devices = marshaler_from(ptr).devices();
    let mut blob: Vec<u8> = Vec::with_capacity(device_blob_len(devices));
    blob.extend_from_slice(&(devices.len() as u32).to_le_bytes());
    for device in devices {
        for text in [&device.label, &device.id, &device.kind] {
            let utf16: Vec<u16> = text.encode_utf16().collect();
            blob.extend_from_slice(&(utf16.len() as u32).to_le_bytes());
            for unit in utf16 {
                blob.extend_from_slice(&unit.to_le_bytes());
            }
        }
    }
    if stream_write(stream, &blob) {
        dbg_log(&format!("MarshalInterface -> {} 台设备，{} 字节", devices.len(), blob.len()));
        S_OK
    } else {
        E_FAIL
    }
}

unsafe extern "system" fn m_unmarshal(
    _ptr: *mut c_void,
    stream: *mut c_void,
    riid: *const Guid,
    out: *mut *mut c_void,
) -> Hr {
    if stream.is_null() || out.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let Some(head) = stream_read(stream, 4) else {
        return E_FAIL;
    };
    let count = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let mut devices = Vec::with_capacity(count.min(64));
    for _ in 0..count.min(64) {
        let Some(len_bytes) = stream_read(stream, 4) else {
            return E_FAIL;
        };
        let len = u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]])
            as usize;
        let Some(raw) = stream_read(stream, len * 2) else {
            return E_FAIL;
        };
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let label = String::from_utf16_lossy(&units);

        let Some(len_bytes) = stream_read(stream, 4) else {
            return E_FAIL;
        };
        let len = u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]])
            as usize;
        let Some(raw) = stream_read(stream, len * 2) else {
            return E_FAIL;
        };
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let id = String::from_utf16_lossy(&units);

        // 第三段：设备类型（老版本流里可能没有，缺就退化成通用设备）
        let mut kind = String::new();
        if let Some(len_bytes) = stream_read(stream, 4) {
            let len =
                u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]) as usize;
            if let Some(raw) = stream_read(stream, len * 2) {
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                kind = String::from_utf16_lossy(&units);
            }
        }

        devices.push(Device { id, label, kind });
    }

    // 在客户端进程里就地造一个枚举器（本地对象，不用再封送）
    let enum_ptr = Box::into_raw(Box::new(DeviceEnum::new(devices))) as *mut c_void;
    let vtbl = *(enum_ptr as *mut *const *const c_void);
    use crate::UnknownVtbl;
    // 前三个槽一定是 IUnknown
    let _: *const UnknownVtbl = vtbl as *const UnknownVtbl;
    let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hr =
        std::mem::transmute(*vtbl);
    let want = *riid;
    dbg_log(&format!(
        "UnmarshalInterface 请求 iid={:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        want.data1,
        want.data2,
        want.data3,
        want.data4[0],
        want.data4[1],
        want.data4[2],
        want.data4[3],
        want.data4[4],
        want.data4[5],
        want.data4[6],
        want.data4[7]
    ));
    let hr = qi(enum_ptr, riid, out);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtbl.add(2));
    release(enum_ptr);
    dbg_log(&format!("UnmarshalInterface -> 还原 {} 台设备 hr={hr:#x}", count));
    hr
}

unsafe extern "system" fn m_release_data(_ptr: *mut c_void, _stream: *mut c_void) -> Hr {
    S_OK
}

unsafe extern "system" fn m_disconnect(_ptr: *mut c_void, _reserved: u32) -> Hr {
    S_OK
}

pub static MARSHAL_VTBL: MarshalVtbl = MarshalVtbl {
    query_interface: m_qi,
    add_ref: m_add_ref,
    release: m_release,
    get_unmarshal_class: m_unmarshal_class,
    get_marshal_size_max: m_size_max,
    marshal_interface: m_marshal,
    unmarshal_interface: m_unmarshal,
    release_marshal_data: m_release_data,
    disconnect_object: m_disconnect,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_clsid_differs_from_server() {
        assert_ne!(CLSID_ENUM_CLIENT, crate::CLSID_FOR_TEST);
    }

    #[test]
    fn blob_length_matches_encoding() {
        let devices = vec![
            Device {
                id: "ab".to_string(),
                label: "手机".to_string(),
            },
            Device {
                id: "c".to_string(),
                label: "平板".to_string(),
            },
        ];
        // 4 + (4+2*2) + (4+2*2) = 4 + 8 + 8 = 20
        assert_eq!(device_blob_len(&devices), 20);
    }

    #[test]
    fn marshal_context_is_local_first() {
        // 同机封送用的是 MSHCTX_LOCAL；这里只是把常量钉住，防止被改错
        assert_eq!(MSHCTX_LOCAL, 1);
    }

    // 让 IID/CLSID 常量也被用到，避免死代码警告
    const _: () = {
        let _ = IID_IMARSHAL;
        let _ = IID_IENUMEXPLORERCOMMAND;
        let _ = IID_IEXPLORERCOMMAND;
    };
}
