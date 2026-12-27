//! 配色：跟随系统「浅色 / 深色」。
//!
//! 之前这里是一堆 `const` 白色系颜色，Windows 深色模式下整块界面还是白的。
//! 现在改成函数：第一次取用时读一次注册表
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`，
//! 之后走缓存；切换主题时调用 [`refresh`] 清缓存再重绘即可。
//!
//! 保留大写函数名是刻意的：调用点原先写的是 `COL_BG`，现在变成 `COL_BG()`，
//! 变更范围最小，也一眼能看出"这是会随主题变的颜色"。

use std::sync::atomic::{AtomicI8, Ordering};

/// -1 = 还没读过；0 = 浅色；1 = 深色
static DARK: AtomicI8 = AtomicI8::new(-1);

/// 自检/单测专用覆盖：-1 = 跟随系统（默认），0 = 强制浅色，1 = 强制深色
static FORCE_DARK: AtomicI8 = AtomicI8::new(-1);

/// 临时固定深浅色供自检截图使用，不改系统注册表；传 None 恢复跟随系统
pub fn set_test_dark_override(v: Option<bool>) {
    FORCE_DARK.store(
        match v {
            None => -1,
            Some(false) => 0,
            Some(true) => 1,
        },
        Ordering::Relaxed,
    );
}

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const VALUE: &str = "AppsUseLightTheme";

/// 清掉缓存，下次取色重新读系统设置
pub fn refresh() {
    DARK.store(-1, Ordering::Relaxed);
}

/// 当前是否深色主题（读不到就按浅色处理）
pub fn dark() -> bool {
    let forced = FORCE_DARK.load(Ordering::Relaxed);
    if forced >= 0 {
        return forced == 1;
    }
    match DARK.load(Ordering::Relaxed) {
        1 => return true,
        0 => return false,
        _ => {}
    }
    let value = read_apps_use_light().unwrap_or(1);
    let is_dark = value == 0;
    DARK.store(if is_dark { 1 } else { 0 }, Ordering::Relaxed);
    is_dark
}

fn read_apps_use_light() -> Option<u32> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            REG_DWORD,
        };
        let sub: Vec<u16> = KEY.encode_utf16().chain(std::iter::once(0)).collect();
        let name: Vec<u16> = VALUE.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                sub.as_ptr(),
                0,
                KEY_READ,
                &mut key,
            )
        };
        if rc != 0 {
            return None;
        }
        let mut kind = 0u32;
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                &mut data as *mut u32 as *mut u8,
                &mut size,
            )
        };
        unsafe { RegCloseKey(key) };
        if rc == 0 && kind == REG_DWORD {
            Some(data)
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

// ------------------------------------------------------------------ 浅色

const LIGHT_BG: u32 = 0x00FF_FFFF;
const LIGHT_MAIN: u32 = 0x001A_1A1A;
const LIGHT_SUB: u32 = 0x0093_8E8E;
const LIGHT_LINE: u32 = 0x00EA_E5E5;
const LIGHT_HOVER: u32 = 0x00F7_F2F2;
const LIGHT_ERROR: u32 = 0x0030_3BFF;
const LIGHT_MEDIA: u32 = 0x0035_C734;
const LIGHT_FILE_BODY: u32 = 0x00F6_F5F7;
const LIGHT_FILE_LINE: u32 = 0x00D6_D4DA;
const LIGHT_ASK: u32 = 0x0078_747D;
const LIGHT_ICON_BG: u32 = 0x00FF_F2EA;
const LIGHT_BORDER: u32 = 0x00E6_E2E9;
const LIGHT_HINT: u32 = 0x00B4_B0B8;
const LIGHT_BTN_BG: u32 = 0x00E1_DDF9;
const LIGHT_BTN_TEXT: u32 = 0x007A_70C2;
const LIGHT_BTN_HOVER_BG: u32 = 0x00EA_E7FC;

// ------------------------------------------------------------------ 深色

const DARK_BG: u32 = 0x0020_1F1F;
const DARK_MAIN: u32 = 0x00F2_F2F2;
const DARK_SUB: u32 = 0x00A6_A3A3;
const DARK_LINE: u32 = 0x0036_3535;
const DARK_HOVER: u32 = 0x002B_2A2A;
const DARK_ERROR: u32 = 0x006B_6BFF;
const DARK_MEDIA: u32 = 0x0051_D33F;
const DARK_FILE_BODY: u32 = 0x002A_2929;
const DARK_FILE_LINE: u32 = 0x003E_3D3D;
const DARK_ASK: u32 = 0x00B9_B4BC;
const DARK_ICON_BG: u32 = 0x0033_2A22;
const DARK_BORDER: u32 = 0x003A_3838;
const DARK_HINT: u32 = 0x0078_7478;
const DARK_BTN_BG: u32 = 0x0033_3046;
const DARK_BTN_TEXT: u32 = 0x00C8_BFF2;
const DARK_BTN_HOVER_BG: u32 = 0x003D_3956;

fn pick(light: u32, dark_value: u32) -> u32 {
    if dark() {
        dark_value
    } else {
        light
    }
}

#[allow(non_snake_case)]
pub fn BG() -> u32 {
    pick(LIGHT_BG, DARK_BG)
}

#[allow(non_snake_case)]
pub fn MAIN() -> u32 {
    pick(LIGHT_MAIN, DARK_MAIN)
}

#[allow(non_snake_case)]
pub fn SUB() -> u32 {
    pick(LIGHT_SUB, DARK_SUB)
}

#[allow(non_snake_case)]
pub fn LINE() -> u32 {
    pick(LIGHT_LINE, DARK_LINE)
}

#[allow(non_snake_case)]
pub fn HOVER() -> u32 {
    pick(LIGHT_HOVER, DARK_HOVER)
}

#[allow(non_snake_case)]
pub fn ACCENT() -> u32 {
    0x00C0_67_00
}

#[allow(non_snake_case)]
pub fn ERROR() -> u32 {
    pick(LIGHT_ERROR, DARK_ERROR)
}

#[allow(non_snake_case)]
pub fn MEDIA() -> u32 {
    pick(LIGHT_MEDIA, DARK_MEDIA)
}

#[allow(non_snake_case)]
pub fn FILE_BODY() -> u32 {
    pick(LIGHT_FILE_BODY, DARK_FILE_BODY)
}

#[allow(non_snake_case)]
pub fn FILE_LINE() -> u32 {
    pick(LIGHT_FILE_LINE, DARK_FILE_LINE)
}

#[allow(non_snake_case)]
pub fn ASK() -> u32 {
    pick(LIGHT_ASK, DARK_ASK)
}

#[allow(non_snake_case)]
pub fn ICON_BG() -> u32 {
    pick(LIGHT_ICON_BG, DARK_ICON_BG)
}

#[allow(non_snake_case)]
pub fn BORDER() -> u32 {
    pick(LIGHT_BORDER, DARK_BORDER)
}

#[allow(non_snake_case)]
pub fn HINT() -> u32 {
    pick(LIGHT_HINT, DARK_HINT)
}

#[allow(non_snake_case)]
pub fn BTN_BG() -> u32 {
    pick(LIGHT_BTN_BG, DARK_BTN_BG)
}

#[allow(non_snake_case)]
pub fn BTN_TEXT() -> u32 {
    pick(LIGHT_BTN_TEXT, DARK_BTN_TEXT)
}

#[allow(non_snake_case)]
pub fn BTN_HOVER_BG() -> u32 {
    pick(LIGHT_BTN_HOVER_BG, DARK_BTN_HOVER_BG)
}

pub const RADIUS: i32 = 22;

pub const FACE: &str = "Microsoft YaHei UI";

pub fn px(v: i32, dpi: i32) -> i32 {
    v * dpi.max(96) / 96
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn px_scales_with_dpi() {
        assert_eq!(px(20, 96), 20);
        assert_eq!(px(20, 120), 25);
        assert_eq!(px(20, 0), 20, "dpi 取不到时按 96 处理，不能除出 0");
    }

    #[test]
    fn palette_stays_opaque() {
        // 自绘窗口要求颜色不带 alpha，否则 GDI 会画成透明
        for color in [BG(), MAIN(), SUB(), LINE(), BORDER(), BTN_BG()] {
            assert_eq!(color >> 24, 0, "颜色必须是不透明的 0x00RRGGBB");
        }
        assert_eq!(RADIUS, 22);
    }

    #[test]
    fn test_dark_override_toggles_palette_without_touching_cache() {
        set_test_dark_override(Some(true));
        assert!(dark());
        assert_eq!(BG(), DARK_BG);
        set_test_dark_override(Some(false));
        assert!(!dark());
        assert_eq!(BG(), LIGHT_BG);
        set_test_dark_override(None);
        assert_eq!(FORCE_DARK.load(Ordering::Relaxed), -1, "恢复后必须回到跟随系统");
    }
}