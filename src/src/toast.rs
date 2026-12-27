#![cfg(windows)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AlphaBlend, CreateCompatibleDC, CreateDIBSection, CreateRoundRectRgn, DeleteDC, DeleteObject, DrawTextW, GetMonitorInfoW,
    GetObjectW, MonitorFromPoint, SelectClipRgn, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB,
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, HALFTONE,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HBITMAP, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, TRANSPARENT,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::{
    SHCreateItemFromParsingName, SIIGBF_CROPTOSQUARE, SIIGBF_THUMBNAILONLY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, LoadCursorW, PeekMessageW, PostThreadMessageW, SetCursor, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, IDC_ARROW, IDC_HAND, MSG,
    SWP_NOACTIVATE, SW_SHOWNOACTIVATE,
};

use crate::layered::Canvas;
use crate::ui::draw as ui_draw;
use crate::ui::font::{ui as ui_font, WEIGHT_NORMAL};
use crate::ui::popup;
use crate::ui::theme;

const CLASS: &str = "HiShareToast";

const CARD_W: i32 = 364;
const CARD_H: i32 = 84;
const CARD_H_REVEAL: i32 = 116;
/// 多预览（2~4 个缩略图网格）卡片逻辑高度
const CARD_H_MULTI: i32 = 128;
const THUMB_MAX_PX: i32 = 128;
const MAX_THUMBS: usize = 4;
const THUMB_SINGLE: i32 = 76;
const THUMB_TILE: i32 = 48;
const THUMB_GAP: i32 = 6;
const GRID_W: i32 = THUMB_TILE * 2 + THUMB_GAP;

const SHADOW_PAD: i32 = 14;
const MARGIN: i32 = 20;
const GAP: i32 = 12;
const RADIUS_LOGICAL: i32 = 14;

const BAR_W: i32 = 3;

const BAR_INSET: i32 = 19;

fn card_bg(_hovered: bool) -> u32 {
    theme::BG()
}

fn card_border() -> u32 {
    theme::BORDER()
}

fn text_title() -> u32 {
    theme::MAIN()
}

fn text_body() -> u32 {
    theme::SUB()
}

fn bar_color() -> u32 {
    theme::ACCENT()
}

const BTN_LABEL: &str = "打开位置";
const BTN_W: i32 = 96;
const BTN_H: i32 = 28;
const BTN_RIGHT_INSET: i32 = 16;
const BTN_BOTTOM_INSET: i32 = 16;
const BTN_RADIUS: i32 = 6;

/// 系统主题中性次按钮（避免用确认框粉紫 BTN_* 色板导致文字看不清）：
/// 深色 #2D2D2D / 悬停 #3A3A3A + 近白文字；浅色 #F3F3F3 / 悬停 #E4E4E4 + 深黑文字，外框随 BORDER()
fn btn_bg(hovered: bool) -> u32 {
    if theme::dark() {
        if hovered { 0x003A_3A3A } else { 0x002D_2D2D }
    } else if hovered {
        0x00E4_E4E4
    } else {
        0x00F3_F3F3
    }
}

fn btn_text() -> u32 {
    theme::MAIN()
}

fn logical_card_h(reveal: Option<&Path>, thumbs: usize) -> i32 {
    if reveal.is_none() {
        CARD_H
    } else if thumbs >= 2 {
        CARD_H_MULTI
    } else {
        CARD_H_REVEAL
    }
}

/// 卡片右侧缩略图格子矩形（客户区物理像素坐标）：1 张大图，2 张并排，3~4 张 2×2 网格
fn thumb_tile_rects(card: (i32, i32, i32, i32), dpi: i32, count: usize) -> Vec<(i32, i32, i32, i32)> {
    let n = count.min(MAX_THUMBS);
    if n == 0 {
        return Vec::new();
    }
    let (x1, y1, x2, y2) = card;
    let px = |v: i32| theme::px(v, dpi);
    let yc = (y1 + y2) / 2;
    let right_edge = x2 - px(BTN_RIGHT_INSET);
    if n == 1 {
        let s = px(THUMB_SINGLE);
        let gx2 = right_edge;
        let gx1 = gx2 - s;
        return vec![(gx1, yc - s / 2, gx2, yc + s / 2)];
    }
    let s = px(THUMB_TILE);
    let g = px(THUMB_GAP);
    let gx1 = right_edge - px(GRID_W);
    let r0 = if n == 2 { yc - s / 2 } else { y1 + (y2 - y1 - (2 * s + g)) / 2 };
    let r1 = r0 + s + g;
    let all = [
        (gx1, r0, gx1 + s, r0 + s),
        (gx1 + s + g, r0, gx1 + 2 * s + g, r0 + s),
        (gx1, r1, gx1 + s, r1 + s),
        (gx1 + s + g, r1, gx1 + 2 * s + g, r1 + s),
    ];
    all.into_iter().take(n).collect()
}

/// 保持纵横比把源位图内嵌居中放进格子（不拉伸变形）
fn fit_inside(rect: (i32, i32, i32, i32), src_w: i32, src_h: i32) -> (i32, i32, i32, i32) {
    if src_w <= 0 || src_h <= 0 {
        return rect;
    }
    let rw = (rect.2 - rect.0).max(1);
    let rh = (rect.3 - rect.1).max(1);
    let (dw, dh) = if (rw as i64) * (src_h as i64) > (rh as i64) * (src_w as i64) {
        ((rh as i64 * src_w as i64 / src_h as i64) as i32, rh)
    } else {
        (rw, (rw as i64 * src_h as i64 / src_w as i64) as i32)
    };
    let dx = rect.0 + (rw - dw) / 2;
    let dy = rect.1 + (rh - dh) / 2;
    (dx, dy, dx + dw.max(1), dy + dh.max(1))
}

/// 兜底符号在格子每边内缩 14%：实测文档字形占原画布高 81.2%，内缩后字形高约格子 58%、四周留白约 10px（48px 格），
/// 不再贴边；真实照片/视频缩略图仍满格铺满，视觉更干净统一。
const SYMBOL_INSET_PCT: i32 = 14;

fn tile_draw_rect(rect: (i32, i32, i32, i32), src_w: i32, src_h: i32, is_symbol: bool) -> (i32, i32, i32, i32) {
    let fitted = fit_inside(rect, src_w, src_h);
    if !is_symbol {
        return fitted;
    }
    let w = (fitted.2 - fitted.0).max(2);
    let h = (fitted.3 - fitted.1).max(2);
    let ix = (w * SYMBOL_INSET_PCT / 100).max(1);
    let iy = (h * SYMBOL_INSET_PCT / 100).max(1);
    (fitted.0 + ix, fitted.1 + iy, fitted.2 - ix, fitted.3 - iy)
}

fn extra_badge_text(total_files: usize, shown: usize) -> Option<String> {
    if total_files > shown && shown > 0 {
        Some(format!("+{}", total_files - shown))
    } else {
        None
    }
}

/// 统一计算按钮客户区矩形：render 绘制与 wndproc 点击命中共用，绝无错位
fn button_rect_for_card(
    card: (i32, i32, i32, i32),
    dpi: i32,
    first_tile_x: Option<i32>,
) -> (i32, i32, i32, i32) {
    let (x1, y1, x2, y2) = card;
    match first_tile_x {
        None => button_rect_for(x1, y1, x2, y2, dpi),
        Some(_tx) => {
            let px = |v: i32| theme::px(v, dpi);
            let l = x1 + px(28);
            let b = y2 - px(BTN_BOTTOM_INSET);
            (l, b - px(BTN_H), l + px(BTN_W), b)
        }
    }
}

const FONT_TITLE: i32 = 16;
const FONT_BODY: i32 = 15;

const SHADOW_ALPHA: u8 = 34;

const SHADOW_OFFSET_Y: i32 = 2;

const MAX_ON_SCREEN: usize = 3;

const PENDING_MAX: usize = 16;

const TTL: Duration = Duration::from_millis(5200);
const TTL_REVEAL: Duration = Duration::from_millis(10_000);
const FADE_IN: Duration = Duration::from_millis(140);
const FADE_OUT: Duration = Duration::from_millis(200);

const MIN_AFTER_HOVER: Duration = Duration::from_millis(400);
const TICK_MS: u32 = 30;

const EX_STYLE: u32 = 0x0000_0008
    | 0x0008_0000
    | 0x0000_0080
    | 0x0800_0000;

const WM_CLOSE: u32 = 0x0010;
const WM_SETTINGCHANGE: u32 = 0x001A;
const WM_THEMECHANGED: u32 = 0x031A;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_TIMER: u32 = 0x0113;
const WM_DESTROY: u32 = 0x0002;

const WM_TOAST_WAKE: u32 = 0x8000 + 0x31;
const WM_TOAST_SIM_CLEAR: u32 = 0x8000 + 0x32;
const WM_TOAST_THEME_CHANGED: u32 = 0x8000 + 0x33;
const WM_TOAST_SIM_HOVER: u32 = 0x8000 + 0x34;
const WM_TOAST_SIM_STATS: u32 = 0x8000 + 0x35;

const GWLP_USERDATA: i32 = -21;
const TME_LEAVE: u32 = 0x0000_0002;
const SWP_NOZORDER: u32 = 0x0004;
const HWND_TOPMOST: HWND = -1isize as HWND;

struct Item {
    title: String,
    body: String,
    reveal: Option<PathBuf>,
    ttl: Duration,
    thumbs: Vec<RawThumb>,
    file_count: usize,
}

impl Item {
    fn same(&self, other: &Item) -> bool {
        self.title == other.title && self.body == other.body && self.reveal == other.reveal
    }
}

#[derive(Default)]
struct Pending {
    items: VecDeque<Item>,
}

impl Pending {

    fn push(&mut self, item: Item) -> bool {
        if self.items.iter().any(|i| i.same(&item)) {
            return false;
        }
        if self.items.len() >= PENDING_MAX {
            self.items.pop_front();
        }
        self.items.push_back(item);
        true
    }

    fn pop(&mut self) -> Option<Item> {
        self.items.pop_front()
    }
}

static PENDING: Mutex<Pending> = Mutex::new(Pending { items: VecDeque::new() });

static THREAD: AtomicU32 = AtomicU32::new(0);
static BOOTED: AtomicBool = AtomicBool::new(false);

static BROKEN: AtomicBool = AtomicBool::new(false);

static SHOWING: Mutex<Vec<isize>> = Mutex::new(Vec::new());

pub fn push(title: &str, body: &str) -> bool {
    push_inner_full(title, body, None, Vec::new(), 0)
}

struct ThumbJob {
    title: String,
    body: String,
    reveal: PathBuf,
    paths: Vec<PathBuf>,
}

type ThumbShared = (std::sync::Mutex<std::collections::VecDeque<ThumbJob>>, std::sync::Condvar);
static THUMB_QUEUE: std::sync::OnceLock<std::sync::Arc<ThumbShared>> = std::sync::OnceLock::new();
static THUMB_STARTED: AtomicBool = AtomicBool::new(false);

/// 常驻缩略图工作线程：COM 公寓只初始化一次且从不 CoUninitialize，避免反复创建/销毁线程
/// 导致 Shell 后台缩略图处理器在公寓拆除期间访问已释放对象。
fn ensure_thumb_worker() -> bool {
    if THUMB_STARTED.load(Ordering::SeqCst) {
        return true;
    }
    let pair = THUMB_QUEUE
        .get_or_init(|| std::sync::Arc::new((std::sync::Mutex::new(std::collections::VecDeque::new()), std::sync::Condvar::new())))
        .clone();
    let spawned = std::thread::Builder::new()
        .name("hishare-thumbs".to_string())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            }
            loop {
                let job = {
                    let (lock, cv) = &*pair;
                    let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while q.is_empty() {
                        q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                    }
                    q.pop_front()
                };
                if let Some(j) = job {
                    let total = j.paths.len();
                    let thumbs = capture_thumbs(&j.paths);
                    push_inner_full(&j.title, &j.body, Some(j.reveal), thumbs, total);
                }
            }
        });
    if spawned.is_err() {
        return false;
    }
    THUMB_STARTED.store(true, Ordering::SeqCst);
    true
}

/// 接收文件并自动保存落盘后使用的通知：常驻后台线程提取系统预览缩略图（图片/视频帧/文件图标），
/// 不阻塞 toast UI 线程；提取完成后入队自绘卡片（带预览与“打开位置”按钮）。
pub fn push_files(title: &str, body: &str, reveal_path: PathBuf, paths: Vec<PathBuf>) -> bool {
    if !enabled() || BROKEN.load(Ordering::SeqCst) {
        return false;
    }
    if !ensure_thumb_worker() {
        // 常驻工作线程不可用：退回不带缩略图的按钮卡片，不丢通知
        return push_inner_full(title, body, Some(reveal_path), Vec::new(), paths.len());
    }
    let shared = THUMB_QUEUE.get().expect("ensure_thumb_worker 已初始化队列");
    {
        let (lock, cv) = &**shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() > PENDING_MAX {
            q.pop_front();
        }
        q.push_back(ThumbJob {
            title: title.to_string(),
            body: body.to_string(),
            reveal: reveal_path,
            paths,
        });
        cv.notify_one();
    }
    true
}

fn push_inner_full(
    title: &str,
    body: &str,
    reveal: Option<PathBuf>,
    thumbs: Vec<RawThumb>,
    file_count: usize,
) -> bool {
    if !enabled() || BROKEN.load(Ordering::SeqCst) {
        return false;
    }
    let ttl = if reveal.is_some() { TTL_REVEAL } else { TTL };
    if !boot() {
        return false;
    }
    let item = Item {
        title: title.to_string(),
        body: body.to_string(),
        reveal,
        ttl,
        thumbs,
        file_count,
    };
    if let Ok(mut q) = PENDING.lock() {
        q.push(item);
    }
    let tid = THREAD.load(Ordering::SeqCst);
    if tid == 0 {
        return false;
    }
    unsafe { PostThreadMessageW(tid, WM_TOAST_WAKE, 0, 0) };
    true
}

// ---------------- 系统缩略图提取与 GDI 位图转换（不引入第三方解码 crate，内存极低） ----------------

#[derive(Clone)]
struct RawThumb {
    w: i32,
    h: i32,
    /// 预乘 alpha 32bpp BGRA，长度 = w*h*4（紧密无填充）
    bgra: Vec<u8>,
    /// true = 鸿蒙分层兜底符号（内缩居中绘制），false = 真实照片/视频缩略图（满格铺满）
    is_symbol: bool,
}

#[repr(C)]
struct IsifVtbl {
    _qi: *mut c_void,
    _addref: *mut c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_image: unsafe extern "system" fn(*mut c_void, SIZE, i32, *mut HBITMAP) -> i32,
}

#[repr(C)]
struct IsifRaw {
    lpvtbl: *const IsifVtbl,
}

// 本机 SDK shobjidl_core.h 核验：MIDL_INTERFACE("bcc18b79-ba16-442f-80c4-8a59c30c463b")
const IID_ISHELL_ITEM_IMAGE_FACTORY: windows_sys::core::GUID = windows_sys::core::GUID {
    data1: 0xbcc1_8b79,
    data2: 0xba16,
    data3: 0x442f,
    data4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b],
};

fn capture_thumbs(paths: &[PathBuf]) -> Vec<RawThumb> {
    if paths.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    unsafe {
        // 常驻工作线程已在启动时完成 CoInitializeEx（STA），这里不重复初始化/反初始化
        for p in paths.iter().take(MAX_THUMBS) {
            if let Some(t) = thumb_for_path(p) {
                out.push(t);
            }
        }
    }
    out
}

/// 判断扩展名是否适合直接交给进程内 GDI+ 解码（绕过 Shell 缓存偶发返回蓝色“16:9”占位块的问题）
fn is_direct_photo_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "jpe" | "png" | "bmp" | "gif" | "tif" | "tiff"
    )
}

unsafe fn photo_thumb_gdip(path: &PathBuf) -> Option<RawThumb> {
    let wpath: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let bgra = crate::gp::decode_square_bgra(&wpath, THUMB_MAX_PX)?;
    Some(RawThumb {
        w: THUMB_MAX_PX,
        h: THUMB_MAX_PX,
        bgra,
        is_symbol: false,
    })
}

unsafe fn thumb_for_path(path: &PathBuf) -> Option<RawThumb> {
    if path.exists() {
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if is_direct_photo_ext(ext) {
            if let Some(raw) = photo_thumb_gdip(path) {
                return Some(raw);
            }
        }
        let wpath: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut obj: *mut c_void = std::ptr::null_mut();
        let hr = SHCreateItemFromParsingName(
            wpath.as_ptr(),
            std::ptr::null_mut(),
            &IID_ISHELL_ITEM_IMAGE_FACTORY,
            &mut obj as *mut *mut c_void,
        );
        if hr >= 0 && !obj.is_null() {
            let isif = obj as *mut IsifRaw;
            let mut hbm: HBITMAP = std::ptr::null_mut();
            // SIIGBF_THUMBNAILONLY：只接受真实缩略图（图片缩略图 / 视频首帧封面 / 第三方缩略图处理器），
            // 没有真实缩略图时 Shell 直接返回负 HRESULT，不再硬塞通用播放器或 JPG 块图标。
            // SIIGBF_CROPTOSQUARE：方图智能居中裁剪铺满格子，不留灰边。
            let flags = SIIGBF_THUMBNAILONLY | SIIGBF_CROPTOSQUARE;
            let hr2 = ((*(*isif).lpvtbl).get_image)(obj, SIZE { cx: THUMB_MAX_PX, cy: THUMB_MAX_PX }, flags, &mut hbm);
            let _ = ((*(*isif).lpvtbl).release)(obj);
            if hr2 >= 0 && !hbm.is_null() {
                let raw = hbm_to_raw_premul(hbm);
                let _ = DeleteObject(hbm);
                if raw.is_some() {
                    return raw;
                }
            }
        }
    }

    // 没有真实缩略图（或文件已被移动）：使用华为官网 HarmonyOS Symbol 对应分层图标
    Some(symbol_thumb_for_path(path))
}

fn symbol_thumb_for_path(path: &Path) -> RawThumb {
    let cat = crate::hm_icons::category_for_path(path);
    // 跟随卡片标题/按钮同款主题正文色（浅 #1A1A1A / 深 #F2F2F2），保留官方分层透明层次，不再用亮蓝色
    let bgra = crate::hm_icons::icon_bgra(theme::MAIN(), cat);
    RawThumb {
        w: crate::hm_icons::ICON_PX,
        h: crate::hm_icons::ICON_PX,
        bgra,
        is_symbol: true,
    }
}

unsafe fn make_topdown_dib(w: i32, h: i32) -> (HBITMAP, *mut u8) {
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // 负数 = 自顶向下
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbm = CreateDIBSection(
        std::ptr::null_mut(),
        &bmi,
        DIB_RGB_COLORS,
        &mut bits,
        std::ptr::null_mut(),
        0,
    );
    (hbm, bits as *mut u8)
}

unsafe fn hbm_to_raw_premul(src: HBITMAP) -> Option<RawThumb> {
    let mut bm: BITMAP = std::mem::zeroed();
    if GetObjectW(src, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut c_void) == 0 {
        return None;
    }
    let w = bm.bmWidth.clamp(1, 512);
    let h = bm.bmHeight.abs().clamp(1, 512);
    let (dst_hbm, dst_bits) = make_topdown_dib(w, h);
    if dst_hbm.is_null() || dst_bits.is_null() {
        if !dst_hbm.is_null() {
            let _ = DeleteObject(dst_hbm);
        }
        return None;
    }
    let nbytes = (w * h * 4) as usize;
    std::ptr::write_bytes(dst_bits, 0u8, nbytes);

    let dst_dc = CreateCompatibleDC(std::ptr::null_mut());
    let src_dc = CreateCompatibleDC(std::ptr::null_mut());
    if dst_dc.is_null() || src_dc.is_null() {
        if !dst_dc.is_null() { let _ = DeleteDC(dst_dc); }
        if !src_dc.is_null() { let _ = DeleteDC(src_dc); }
        let _ = DeleteObject(dst_hbm);
        return None;
    }
    let old_d = SelectObject(dst_dc, dst_hbm);
    let old_s = SelectObject(src_dc, src);
    let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    let ok = AlphaBlend(dst_dc, 0, 0, w, h, src_dc, 0, 0, w, h, bf);
    SelectObject(dst_dc, old_d);
    SelectObject(src_dc, old_s);
    DeleteDC(dst_dc);
    DeleteDC(src_dc);
    if ok == 0 {
        let _ = DeleteObject(dst_hbm);
        return None;
    }
    // 必须先从 DIB 位内存拷贝出像素 Vec，再 DeleteObject 释放 DIB（删句柄后 dst_bits 立即失效不可再读）
    let bgra = std::slice::from_raw_parts(dst_bits, nbytes).to_vec();
    let _ = DeleteObject(dst_hbm);
    Some(RawThumb { w, h, bgra, is_symbol: false })
}

/// toast 线程持有：把 RawThumb 变成可直接 AlphaBlend 的 HBITMAP（WM_DESTROY 统一 DeleteObject）
unsafe fn raw_to_hbitmap(raw: &RawThumb) -> HBITMAP {
    if raw.w <= 0 || raw.h <= 0 || raw.bgra.len() != (raw.w * raw.h * 4) as usize {
        return std::ptr::null_mut();
    }
    let (hbm, bits) = make_topdown_dib(raw.w, raw.h);
    if hbm.is_null() || bits.is_null() {
        if !hbm.is_null() { let _ = DeleteObject(hbm); }
        return std::ptr::null_mut();
    }
    std::ptr::copy_nonoverlapping(raw.bgra.as_ptr(), bits, raw.bgra.len());
    hbm
}

/// 自检用：立即关掉当前所有自绘通知并清空排队，避免不同主题截图互相叠压。
pub fn sim_clear() {
    if let Ok(mut q) = PENDING.lock() {
        q.items.clear();
    }
    let tid = THREAD.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, WM_TOAST_SIM_CLEAR, 0, 0) };
    }
}

/// 系统主题切换后调用：刷新色板缓存并让已弹出的通知重绘。
pub fn refresh_theme_all() {
    theme::refresh();
    let tid = THREAD.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, WM_TOAST_THEME_CHANGED, 0, 0) };
    }
}

fn enabled() -> bool {
    !matches!(crate::env::read("HISHARE_TOAST"), Some(v) if v.trim() == "0")
}

fn boot() -> bool {
    if BOOTED.swap(true, Ordering::SeqCst) {

        for _ in 0..200 {
            if THREAD.load(Ordering::SeqCst) != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        return false;
    }

    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let spawned = std::thread::Builder::new()
        .name("hishare-toast".to_string())
        .spawn(move || {
            if !run(tx) {
                BROKEN.store(true, Ordering::SeqCst);
            }
        });
    if spawned.is_err() {
        BROKEN.store(true, Ordering::SeqCst);
        return false;
    }
    rx.recv_timeout(Duration::from_millis(300)).unwrap_or(false)
}

fn run(ready: std::sync::mpsc::Sender<bool>) -> bool {
    crate::tray::enable_dpi_awareness();
    popup::register_class(CLASS, Some(wndproc), 0);

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 0);
    }
    THREAD.store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, Ordering::SeqCst);
    let _ = ready.send(true);
    unsafe { SetTimer(std::ptr::null_mut(), 0, TICK_MS, None) };

    loop {
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if got <= 0 {
            break;
        }
        match msg.message {
            WM_TOAST_WAKE => tick(),
            WM_TIMER => tick(),
            WM_TOAST_SIM_CLEAR => clear_all_now(),
            WM_TOAST_THEME_CHANGED => {
                theme::refresh();
                mark_all_dirty();
            }
            _ => unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
    true
}

fn clear_all_now() {
    let snapshot: Vec<isize> = SHOWING.lock().map(|l| l.clone()).unwrap_or_default();
    for raw in snapshot {
        unsafe { DestroyWindow(raw as HWND) };
    }
}

fn mark_all_dirty() {
    let snapshot: Vec<isize> = SHOWING.lock().map(|l| l.clone()).unwrap_or_default();
    for raw in snapshot {
        let state = state_of(raw as HWND);
        if !state.is_null() {
            unsafe { (*state).dirty = true };
        }
    }
}

fn tick() {
    let now = Instant::now();
    let work = work_area();

    let snapshot: Vec<isize> = SHOWING.lock().map(|l| l.clone()).unwrap_or_default();
    for (index, &raw) in snapshot.iter().enumerate() {
        let hwnd = raw as HWND;
        let state = state_of(hwnd);
        if state.is_null() {
            continue;
        }
        let st = unsafe { &mut *state };

        let (x, y) = slot_rect(work, st.w, st.h, index, st.dpi);
        if x != st.x || y != st.y {
            st.x = x;
            st.y = y;
            unsafe {
                SetWindowPos(hwnd, std::ptr::null_mut(), x, y, st.w, st.h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }

        if st.hovered {
            if let Some(f) = st.frozen {
                st.deadline = now + f;
            }
        }
        let cur_dark = theme::dark();
        if st.dark_theme != cur_dark {
            st.dark_theme = cur_dark;
            st.dirty = true;
        }
        if st.closing.is_none() && !st.hovered && now >= st.deadline {
            st.closing = Some(now);
        }
        let alpha = st.alpha(now);

        if st.closing.is_some() && alpha == 0 {
            unsafe { DestroyWindow(hwnd) };
            continue;
        }

        let mut push = false;
        if st.dirty {
            render(st, now);
            st.dirty = false;
            push = true;
        }

        let ratio = bar_ratio(st.remaining(now), st.ttl);
        let bar_px = (bar_span(st.dpi, st.h) as f32 * ratio).round() as i32;
        if bar_px != st.bar_px {
            if let Some(canvas) = st.canvas.as_mut() {
                unsafe { paint_bar(canvas, st.dpi, st.h, st.hovered, ratio) };
            }
            st.bar_px = bar_px;
            push = true;
        }
        if st.last_alpha != alpha {
            push = true;
        }
        if push {
            if let Some(canvas) = st.canvas.as_mut() {
                let radius = theme::px(RADIUS_LOGICAL, st.dpi);
                unsafe { canvas.commit(hwnd, st.x, st.y, radius, alpha) };
                st.last_alpha = alpha;
            }
        }
    }

    let on_screen = SHOWING.lock().map(|l| l.len()).unwrap_or(0);
    for slot in on_screen..MAX_ON_SCREEN {
        let item = PENDING.lock().ok().and_then(|mut q| q.pop());
        let Some(item) = item else { break };
        show(item, slot);
    }
}

fn show(item: Item, index: usize) {
    theme::refresh();
    let dpi = popup::system_dpi();
    let logical_h = logical_card_h(item.reveal.as_deref(), item.thumbs.len());
    let win_w = CARD_W + SHADOW_PAD * 2;
    let win_h = logical_h + SHADOW_PAD * 2;
    let w = theme::px(win_w, dpi);
    let h = theme::px(win_h, dpi);
    let (x, y) = slot_rect(work_area(), w, h, index, dpi);

    let Some(win) = popup::create_layered(
        CLASS,
        "HiShare",
        (win_w, win_h),
        EX_STYLE,
        popup::Placement::At(x, y),
    ) else {

        BROKEN.store(true, Ordering::SeqCst);
        crate::report::log("[提示] 自绘提示窗创建失败，已退回系统气泡");
        return;
    };

    let mut thumbs_hbm: Vec<(i32, i32, HBITMAP)> = Vec::new();
    let mut thumbs_is_symbol: Vec<bool> = Vec::new();
    unsafe {
        for raw in item.thumbs.iter().take(MAX_THUMBS) {
            let hbm = raw_to_hbitmap(raw);
            if !hbm.is_null() {
                thumbs_hbm.push((raw.w, raw.h, hbm));
                thumbs_is_symbol.push(raw.is_symbol);
            }
        }
    }
    let st_title = item.title.clone();
    let ttl = item.ttl;
    let reveal = item.reveal.clone();
    let font_title = unsafe { ui_font(theme::px(FONT_TITLE, dpi), WEIGHT_NORMAL) };
    let font_body = unsafe { ui_font(theme::px(FONT_BODY, dpi), WEIGHT_NORMAL) };
    let now = Instant::now();
    let mut canvas = unsafe { Canvas::new(win.w, win.h) };
    if let Some(c) = canvas.as_mut() {
        c.pad = theme::px(SHADOW_PAD, dpi);
        c.manual_alpha = true;
    }
    let mut st = Box::new(CardState {
        canvas,
        title: item.title,
        body: item.body,
        reveal,
        ttl,
        thumbs_hbm,
        thumbs_is_symbol,
        total_files: item.file_count,
        dpi,
        w: win.w,
        h: win.h,
        x: win.x,
        y: win.y,
        born: now,
        deadline: now + ttl,
        closing: None,
        hovered: false,
        btn_hover: false,
        dark_theme: theme::dark(),
        dirty: true,
        last_alpha: 0,
        bar_px: -1,
        frozen: None,
        font_title: font_title as isize,
        font_body: font_body as isize,
    });
    st.apply_real_dpi(win.hwnd);

    unsafe {
        SetWindowLongPtrW(win.hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        ShowWindow(win.hwnd, SW_SHOWNOACTIVATE);
    }
    crate::trace::note("toast", &format!("显示提示：{}", st_title));
    if let Ok(mut list) = SHOWING.lock() {
        list.push(win.hwnd as isize);
    }
    tick();
}

fn state_of(hwnd: HWND) -> *mut CardState {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CardState }
}

struct CardState {
    canvas: Option<Canvas>,
    title: String,
    body: String,
    reveal: Option<PathBuf>,
    ttl: Duration,
    thumbs_hbm: Vec<(i32, i32, HBITMAP)>,
    thumbs_is_symbol: Vec<bool>,
    total_files: usize,
    dpi: i32,
    w: i32,
    h: i32,
    x: i32,
    y: i32,
    born: Instant,
    deadline: Instant,
    closing: Option<Instant>,
    hovered: bool,
    btn_hover: bool,
    dark_theme: bool,
    dirty: bool,

    last_alpha: u8,

    bar_px: i32,

    frozen: Option<Duration>,
    font_title: isize,
    font_body: isize,
}

impl CardState {

    fn apply_real_dpi(&mut self, hwnd: HWND) {
        let real = unsafe { GetDpiForWindow(hwnd) } as i32;
        if real <= 0 || real == self.dpi {
            return;
        }
        let card_h = logical_card_h(self.reveal.as_deref(), self.thumbs_hbm.len());
        let w = theme::px(CARD_W + SHADOW_PAD * 2, real);
        let h = theme::px(card_h + SHADOW_PAD * 2, real);
        self.dpi = real;
        self.w = w;
        self.h = h;
        self.canvas = unsafe { Canvas::new(w, h) };
        if let Some(c) = self.canvas.as_mut() {
            c.pad = theme::px(SHADOW_PAD, real);
            c.manual_alpha = true;
        }
        self.dirty = true;
        self.last_alpha = 0;

        unsafe {
            for f in [self.font_title, self.font_body] {
                if f != 0 {
                    DeleteObject(f as _);
                }
            }
        }
        self.font_title = unsafe { ui_font(theme::px(FONT_TITLE, real), WEIGHT_NORMAL) } as isize;
        self.font_body = unsafe { ui_font(theme::px(FONT_BODY, real), WEIGHT_NORMAL) } as isize;
        let (x, y) = slot_rect(work_area(), w, h, 0, real);
        self.x = x;
        self.y = y;
        unsafe {
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
        }
    }

    fn remaining(&self, now: Instant) -> Duration {
        if self.closing.is_some() {
            return Duration::ZERO;
        }
        self.deadline.saturating_duration_since(now)
    }

    fn alpha(&self, now: Instant) -> u8 {        if let Some(start) = self.closing {
            let e = now.saturating_duration_since(start).as_millis();
            let total = FADE_OUT.as_millis().max(1);
            if e >= total {
                return 0;
            }
            return (255 * (total - e) / total) as u8;
        }
        let e = now.saturating_duration_since(self.born).as_millis();
        let total = FADE_IN.as_millis().max(1);
        if e < total {
            (255 * e / total) as u8
        } else {
            255
        }
    }
}

fn bar_ratio(remain: Duration, ttl: Duration) -> f32 {
    let total = ttl.as_millis().max(1) as f32;
    (remain.as_millis() as f32 / total).clamp(0.0, 1.0)
}

fn button_rect_for(x1: i32, _y1: i32, _x2: i32, y2: i32, dpi: i32) -> (i32, i32, i32, i32) {
    let px = |v: i32| theme::px(v, dpi);
    // 按钮左对齐正文左边距，下方与卡片底边留出内边距（比悬在半中位置更稳整）
    let l = x1 + px(28);
    let b = y2 - px(BTN_BOTTOM_INSET);
    (l, b - px(BTN_H), l + px(BTN_W), b)
}

fn client_button_rect(st: &CardState) -> Option<(i32, i32, i32, i32)> {
    if st.reveal.is_none() {
        return None;
    }
    let pad = theme::px(SHADOW_PAD, st.dpi);
    let card = (pad, pad, st.w - pad, st.h - pad);
    let tiles = thumb_tile_rects(card, st.dpi, st.thumbs_hbm.len());
    Some(button_rect_for_card(card, st.dpi, tiles.first().map(|t| t.0)))
}

fn in_rect(x: i32, y: i32, r: (i32, i32, i32, i32)) -> bool {
    x >= r.0 && x < r.2 && y >= r.1 && y < r.3
}

fn bar_span(dpi: i32, h_win: i32) -> i32 {
    let pad = theme::px(SHADOW_PAD, dpi);
    let inset = theme::px(BAR_INSET, dpi);
    ((h_win - 2 * pad) - 2 * inset).max(0)
}

unsafe fn paint_bar(canvas: &mut Canvas, dpi: i32, h_win: i32, hovered: bool, ratio: f32) {
    let hdc = canvas.mem;
    let px = |v: i32| theme::px(v, dpi);
    let pad = px(SHADOW_PAD);
    let x = pad + px(14);
    let w = px(BAR_W);
    let top = pad + px(BAR_INSET);
    let bottom = h_win - pad - px(BAR_INSET);
    let bg = card_bg(hovered);

    ui_draw::fill(hdc, x, top, x + w, bottom, bg);
    let h = ((bottom - top) as f32 * ratio).round() as i32;
    if h > 0 {

        ui_draw::fill(hdc, x, bottom - h, x + w, bottom, bar_color());
    }

    canvas.set_alpha_rect(x, top, w, bottom - top, 255);
}

fn render(st: &mut CardState, now: Instant) {

    let hovered = st.hovered;
    let btn_hover = st.btn_hover;
    let has_btn = st.reveal.is_some();
    let ratio = bar_ratio(st.remaining(now), st.ttl);
    let bar_px = (bar_span(st.dpi, st.h) as f32 * ratio).round() as i32;
    let Some(canvas) = st.canvas.as_mut() else { return };
    let (w, h) = (canvas.w, canvas.h);
    let hdc = canvas.mem;
    let dpi = st.dpi;
    let px = |v: i32| theme::px(v, dpi);

    let pad = px(SHADOW_PAD);
    let (x1, y1, x2, y2) = (pad, pad, w - pad, h - pad);
    let radius = px(RADIUS_LOGICAL);

    unsafe {

        ui_draw::fill(hdc, 0, 0, w, h, 0x0000_0000);

        let bg = card_bg(hovered);

        ui_draw::fill(hdc, x1, y1, x2, y2, bg);

        paint_bar(canvas, dpi, h, hovered, ratio);

        // 预览缩略图格子与内容（在文字之前绘制底格，区域经布局严格分离）
        SetBkMode(hdc, TRANSPARENT as i32);
        let tiles = thumb_tile_rects((x1, y1, x2, y2), dpi, st.thumbs_hbm.len());
        for (i, trect) in tiles.iter().enumerate() {
            ui_draw::round_fill(hdc, trect.0, trect.1, trect.2, trect.3, px(6), theme::FILE_BODY());
            if let Some(&(tw, th, hbm)) = st.thumbs_hbm.get(i) {
                if !hbm.is_null() {
                    let is_sym = st.thumbs_is_symbol.get(i).copied().unwrap_or(false);
                    let dst = tile_draw_rect(*trect, tw, th, is_sym);
                    let sdc = CreateCompatibleDC(hdc);
                    if !sdc.is_null() {
                        let old = SelectObject(sdc, hbm);
                        SetStretchBltMode(sdc, HALFTONE as i32);
                        let bf = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: 255,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        // 按圆角格子裁剪位图，避免方形图片四角刺出圆角描边外
                        let rgn = CreateRoundRectRgn(trect.0, trect.1, trect.2, trect.3, px(6), px(6));
                        if !rgn.is_null() {
                            SelectClipRgn(hdc, rgn);
                        }
                        AlphaBlend(hdc, dst.0, dst.1, dst.2 - dst.0, dst.3 - dst.1, sdc, 0, 0, tw, th, bf);
                        if !rgn.is_null() {
                            SelectClipRgn(hdc, std::ptr::null_mut());
                            DeleteObject(rgn);
                        }
                        SelectObject(sdc, old);
                        DeleteDC(sdc);
                    }
                }
            }
            ui_draw::round_stroke(hdc, trect.0, trect.1, trect.2, trect.3, px(6), card_border(), 1);
        }
        if let Some(badge) = extra_badge_text(st.total_files, tiles.len()) {
            if let Some(last) = tiles.last() {
                let bw = px(30);
                let bh = px(18);
                let inset = px(2);
                let (bx1, by1, bx2, by2) = (last.2 - bw - inset, last.3 - bh - inset, last.2 - inset, last.3 - inset);
                // 深色主题格子底色 #2A2929，用更深的 #181818 胶囊 + 浅灰细描边，保证胶囊边界清晰不融进格子或图标
                if theme::dark() {
                    ui_draw::round_fill(hdc, bx1, by1, bx2, by2, px(9), 0x0018_1818);
                    ui_draw::round_stroke(hdc, bx1, by1, bx2, by2, px(9), 0x0055_5256, 1);
                } else {
                    ui_draw::round_fill(hdc, bx1, by1, bx2, by2, px(9), 0x002B_2B2B);
                }
                SelectObject(hdc, st.font_body as _);
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, 0x00FF_FFFF);
                let ub: Vec<u16> = badge.encode_utf16().collect();
                let mut rbd = RECT { left: bx1, top: by1, right: bx2, bottom: by2 };
                DrawTextW(hdc, ub.as_ptr(), ub.len() as i32, &mut rbd, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX);
            }
        }

        ui_draw::round_stroke(hdc, x1, y1, x2, y2, radius * 2, card_border(), 1);

        SetBkMode(hdc, TRANSPARENT as i32);

        let text_left = x1 + px(28);
        let text_right = tiles.first().map(|t| t.0 - px(10)).unwrap_or(x2 - px(20));

        SelectObject(hdc, st.font_title as _);
        SetTextColor(hdc, text_title());
        let title_top = if has_btn { y1 + px(13) } else { y1 + px(12) };
        let mut r0 = RECT { left: text_left, top: title_top, right: text_right, bottom: title_top + px(26) };
        let u0: Vec<u16> = st.title.encode_utf16().collect();
        DrawTextW(hdc, u0.as_ptr(), u0.len() as i32, &mut r0, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);

        SelectObject(hdc, st.font_body as _);
        SetTextColor(hdc, text_body());

        let body_top = if has_btn { y1 + px(37) } else { y1 + px(39) };
        let body_bottom = if has_btn { y1 + px(65) } else { y2 - px(11) };
        let mut r1 = RECT { left: text_left, top: body_top, right: text_right, bottom: body_bottom };
        let u1: Vec<u16> = st.body.encode_utf16().collect();
        DrawTextW(hdc, u1.as_ptr(), u1.len() as i32, &mut r1, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);

        if has_btn {
            let (bx1, by1, bx2, by2) = button_rect_for_card((x1, y1, x2, y2), dpi, tiles.first().map(|t| t.0));
            ui_draw::round_fill_stroke(hdc, bx1, by1, bx2, by2, px(BTN_RADIUS), btn_bg(btn_hover), card_border());
            SelectObject(hdc, st.font_body as _);
            SetTextColor(hdc, btn_text());
            let mut rb = RECT { left: bx1, top: by1, right: bx2, bottom: by2 };
            let ub: Vec<u16> = BTN_LABEL.encode_utf16().collect();
            DrawTextW(hdc, ub.as_ptr(), ub.len() as i32, &mut rb, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX);
        }

        canvas.reset_alpha();
        canvas.paint_shadow(radius, px(SHADOW_OFFSET_Y), SHADOW_ALPHA);

        canvas.freeze();
    }
    st.bar_px = bar_px;
}

fn slot_rect(work: (i32, i32, i32, i32), w: i32, h: i32, index: usize, dpi: i32) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let pad = theme::px(SHADOW_PAD, dpi);
    let margin = theme::px(MARGIN, dpi);
    let gap = theme::px(GAP, dpi);
    let card_h = h - 2 * pad;
    let x = right - w + pad - margin;
    let y = bottom - h + pad - margin - index as i32 * (card_h + gap);
    (x.max(left), y.max(top))
}

fn work_area() -> (i32, i32, i32, i32) {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut info) != 0 {
            let r = info.rcWork;
            return (r.left, r.top, r.right, r.bottom);
        }

        (0, 0, GetSystemMetrics(0), GetSystemMetrics(1))
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let state = state_of(hwnd);
            if !state.is_null() {
                let st = &mut *state;
                if !st.hovered {
                    st.hovered = true;
                    st.dirty = true;

                    st.frozen = Some(st.deadline.saturating_duration_since(Instant::now()));
                }
                let mx = (lparam & 0xFFFF) as u16 as i16 as i32;
                let my = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
                let over_btn = client_button_rect(st).is_some_and(|r| in_rect(mx, my, r));
                if st.btn_hover != over_btn {
                    st.btn_hover = over_btn;
                    st.dirty = true;
                }
                let cur = if over_btn { IDC_HAND } else { IDC_ARROW };
                let hc = LoadCursorW(std::ptr::null_mut(), cur as *const u16);
                if !hc.is_null() {
                    SetCursor(hc);
                }
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
            }
            0
        }
        WM_MOUSELEAVE => {
            let state = state_of(hwnd);
            if !state.is_null() {
                let st = &mut *state;
                st.hovered = false;
                st.btn_hover = false;
                st.dirty = true;

                let remain = st.frozen.take().unwrap_or(st.ttl);
                st.deadline = Instant::now() + remain.max(MIN_AFTER_HOVER);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let state = state_of(hwnd);
            if !state.is_null() {
                let st = &mut *state;
                let mx = (lparam & 0xFFFF) as u16 as i16 as i32;
                let my = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
                if let Some(r) = client_button_rect(st) {
                    if in_rect(mx, my, r) {
                        if let Some(path) = st.reveal.clone() {
                            crate::tray::reveal_in_explorer(&path);
                        }
                    }
                }
                if st.closing.is_none() {
                    st.closing = Some(Instant::now());
                }
            }
            0
        }
        WM_TOAST_SIM_HOVER => {
            // 自检专用：直接置按钮悬停态重绘（不触发 TrackMouseEvent，不受物理光标不在窗口内影响）
            let state = state_of(hwnd);
            if !state.is_null() {
                let st = &mut *state;
                st.btn_hover = wparam != 0;
                st.dirty = true;
            }
            0
        }
        WM_TOAST_SIM_STATS => {
            let state = state_of(hwnd);
            if state.is_null() {
                -1
            } else {
                let st = &*state;
                let logical_h = (st.h - 2 * theme::px(SHADOW_PAD, st.dpi)) as LRESULT;
                ((st.thumbs_hbm.len() as LRESULT) & 0xFFFF) | (logical_h << 16)
            }
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            theme::refresh();
            mark_all_dirty();
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            let state = state_of(hwnd);
            if !state.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let st = Box::from_raw(state);
                for f in [st.font_title, st.font_body] {
                    if f != 0 {
                        DeleteObject(f as _);
                    }
                }
                for (_, _, hbm) in &st.thumbs_hbm {
                    if !hbm.is_null() {
                        DeleteObject(*hbm);
                    }
                }
            }
            if let Ok(mut list) = SHOWING.lock() {
                list.retain(|h| *h != hwnd as isize);
            }
            0
        }
        _ => windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(t: &str, b: &str) -> Item {
        Item {
            title: t.to_string(),
            body: b.to_string(),
            reveal: None,
            ttl: TTL,
            thumbs: Vec::new(),
            file_count: 0,
        }
    }

    #[test]
    fn symbol_tile_draw_rect_insets_neutrally() {
        let tile = (10, 20, 58, 68); // 48×48 多图格
        let sym = tile_draw_rect(tile, 128, 128, true);
        let photo = tile_draw_rect(tile, 128, 128, false);
        assert_eq!(photo, tile, "真实照片缩略图必须保持满格铺满");
        assert!(sym.0 > tile.0 && sym.1 > tile.1 && sym.2 < tile.2 && sym.3 < tile.3, "兜底符号必须完整落在格子内部");
        let lw = sym.0 - tile.0;
        let rw = tile.2 - sym.2;
        let th = sym.1 - tile.1;
        let bh = tile.3 - sym.3;
        assert!((lw - rw).abs() <= 1 && (th - bh).abs() <= 1, "左右与上下留白必须对称: {sym:?}");
        assert!(lw >= 5 && lw <= 8, "48px 格内缩留白应在 6~7px 画布边距（字形实际留白约 10px）: lw={lw}");
    }

    #[test]
    fn direct_photo_ext_covers_common_images_only() {
        assert!(is_direct_photo_ext("JPG"));
        assert!(is_direct_photo_ext("jpeg"));
        assert!(is_direct_photo_ext("png"));
        assert!(is_direct_photo_ext("bmp"));
        assert!(!is_direct_photo_ext("mp4"));
        assert!(!is_direct_photo_ext("zip"));
        assert!(!is_direct_photo_ext("heic"));
    }

    fn mk_state(now: Instant, reveal: Option<PathBuf>) -> CardState {
        mk_state_with_thumbs(now, reveal, 0)
    }

    fn mk_state_with_thumbs(now: Instant, reveal: Option<PathBuf>, thumb_count: usize) -> CardState {
        let ttl = if reveal.is_some() { TTL_REVEAL } else { TTL };
        let thumbs_hbm: Vec<(i32, i32, HBITMAP)> =
            (0..thumb_count.min(MAX_THUMBS)).map(|_| (64, 64, std::ptr::null_mut())).collect();
        let h = theme::px(logical_card_h(reveal.as_deref(), thumb_count) + SHADOW_PAD * 2, 96);
        CardState {
            canvas: None,
            title: String::new(),
            body: String::new(),
            reveal,
            ttl,
            thumbs_hbm,
            thumbs_is_symbol: vec![false; thumb_count.min(MAX_THUMBS)],
            total_files: thumb_count,
            dpi: 96,
            w: theme::px(CARD_W + SHADOW_PAD * 2, 96),
            h,
            x: 0,
            y: 0,
            born: now,
            deadline: now + ttl,
            closing: None,
            hovered: false,
            btn_hover: false,
            dark_theme: false,
            dirty: false,
            last_alpha: 0,
            bar_px: -1,
            frozen: None,
            font_title: 0,
            font_body: 0,
        }
    }

    #[test]
    fn same_text_is_dropped_once() {
        let mut q = Pending::default();
        assert!(q.push(item("接收目录已更新", "D:\\收")));
        assert!(!q.push(item("接收目录已更新", "D:\\收")), "连点两次只该飘一条");
        assert!(q.push(item("接收目录已更新", "E:\\收")), "内容不同就是两条");
        assert_eq!(q.items.len(), 2);
    }

    #[test]
    fn queue_drops_the_oldest_beyond_cap() {
        let mut q = Pending::default();
        for i in 0..(PENDING_MAX + 5) {
            q.push(item("t", &format!("第 {i} 条")));
        }
        assert_eq!(q.items.len(), PENDING_MAX, "上限必须收住，否则会攒一堆过期提示");
        assert_eq!(q.items.front().unwrap().body, "第 5 条", "丢的是最旧的");
    }

    #[test]
    fn reveal_button_rect_inside_card_and_above_bottom() {
        let now = Instant::now();
        let plain = mk_state(now, None);
        assert!(client_button_rect(&plain).is_none(), "非自动保存落盘卡片绝不出按钮");
        assert_eq!(logical_card_h(None, 0), CARD_H);

        // 中性按钮色板对比度自检：深浅色下按钮底色都不偏色（R≈G≈B），文字色对比度足够
        let bg_n = btn_bg(false);
        let bg_h = btn_bg(true);
        assert_eq!((bg_n & 0xFF), ((bg_n >> 8) & 0xFF));
        assert_eq!((bg_n & 0xFF), ((bg_n >> 16) & 0xFF));
        assert_ne!(bg_n, bg_h, "悬停时按钮底色必须变化");
        assert_eq!(btn_text(), theme::MAIN());

        let st = mk_state(now, Some(PathBuf::from(r"C:\Downloads\a.zip")));
        assert_eq!(logical_card_h(st.reveal.as_deref(), 0), CARD_H_REVEAL);
        let r = client_button_rect(&st).expect("自动保存落盘卡片必须出按钮");
        let pad = SHADOW_PAD;
        assert!(r.0 >= pad + 28 && r.2 <= st.w - pad && r.3 <= st.h - pad, "按钮必须在卡片边界内：{r:?}");
        // 正文矩形底边（y1 + 65）与按钮顶边不重叠
        let body_bottom = pad + 65;
        assert!(body_bottom < r.1, "正文底边 {body_bottom} 不得与按钮顶边 {} 重叠", r.1);
        let mid = ((r.0 + r.2) / 2, (r.1 + r.3) / 2);
        assert!(in_rect(mid.0, mid.1, r));
        assert!(!in_rect(r.0 - 1, mid.1, r) && !in_rect(r.2, mid.1, r));
        assert!(st.ttl > plain.ttl, "带按钮卡片 TTL 应更宽限便于点击");
    }

    #[test]
    fn slots_stack_upward_from_bottom_right() {
        let work = (0, 0, 1920, 1040);

        let (w, h) = (CARD_W + SHADOW_PAD * 2, CARD_H + SHADOW_PAD * 2);
        let (x0, y0) = slot_rect(work, w, h, 0, 96);
        assert_eq!(x0 + SHADOW_PAD + CARD_W, 1920 - MARGIN, "贴的是卡片的边，不是窗口的边");
        assert_eq!(y0 + SHADOW_PAD + CARD_H, 1040 - MARGIN, "同上：投影留白不占边距");

        let (_, y1) = slot_rect(work, w, h, 1, 96);
        assert_eq!(y0 - y1, CARD_H + GAP, "第二条要落在第一条正上方，间距按卡片高度算");

        let (w, h) = (w * 3 / 2, h * 3 / 2);
        let (x, y) = slot_rect(work, w, h, 1, 144);
        assert_eq!(x, 1920 - w + SHADOW_PAD * 3 / 2 - MARGIN * 3 / 2);
        assert_eq!(y, 1040 - h + SHADOW_PAD * 3 / 2 - MARGIN * 3 / 2 - (CARD_H * 3 / 2 + GAP * 3 / 2));
    }

    #[test]
    fn slot_never_leaves_a_short_work_area() {

        let work = (0, 0, 300, 200);
        let (x, y) = slot_rect(work, CARD_W + SHADOW_PAD * 2, CARD_H + SHADOW_PAD * 2, 2, 96);
        assert_eq!((x, y), (0, 0));
    }

    #[test]
    fn preview_layout_geometry_no_overlap_all_counts() {
        let now = Instant::now();
        for n in 0usize..=5 {
            let st = mk_state_with_thumbs(now, Some(PathBuf::from(r"D:\a.jpg")), n);
            let eff = n.min(MAX_THUMBS);
            assert_eq!(logical_card_h(st.reveal.as_deref(), n), logical_card_h(st.reveal.as_deref(), eff));
            assert_eq!(st.thumbs_hbm.len(), eff);
            let pad = SHADOW_PAD;
            let card = (pad, pad, st.w - pad, st.h - pad);
            let tiles = thumb_tile_rects(card, st.dpi, st.thumbs_hbm.len());
            assert_eq!(tiles.len(), eff);
            for (i, t) in tiles.iter().enumerate() {
                assert!(t.0 >= card.0 && t.1 >= card.1 && t.2 <= card.2 && t.3 <= card.3, "格越界: {t:?}");
                for o in tiles.iter().skip(i + 1) {
                    let overlap = t.0 < o.2 && o.0 < t.2 && t.1 < o.3 && o.1 < t.3;
                    assert!(!overlap, "缩略图格互相重叠: {t:?} vs {o:?}");
                }
            }
            if eff > 0 {
                let text_right = tiles[0].0 - 10;
                let body_bottom = pad + 65;
                let r = client_button_rect(&st).unwrap();
                assert_eq!(r.0, card.0 + 28, "按钮左边缘必须与正文左对齐");
                assert!(r.2 <= text_right, "按钮右边缘 {} 越过文字列右界 {}", r.2, text_right);
                assert!(body_bottom < r.1, "正文底边 {body_bottom} 与按钮顶 {} 重叠（n={n}）", r.1);
                assert!(text_right - (card.0 + 28) >= 140, "文字列过窄：{}px", text_right - (card.0 + 28));
            }
        }
        assert_eq!(extra_badge_text(6, 4), Some("+2".to_string()));
        assert!(extra_badge_text(4, 4).is_none());
        assert!(extra_badge_text(1, 1).is_none());
        assert_eq!(fit_inside((0, 0, 76, 76), 200, 100), (0, 19, 76, 57));
        assert_eq!(fit_inside((0, 0, 76, 76), 50, 100), (19, 0, 57, 76));
    }

    #[test]
    fn bar_ratio_runs_from_full_to_empty() {
        assert_eq!(bar_ratio(TTL, TTL), 1.0, "刚出现是满格");
        assert!((bar_ratio(TTL / 2, TTL) - 0.5).abs() < 0.01, "过半时约一半");
        assert_eq!(bar_ratio(Duration::ZERO, TTL), 0.0, "时间用完条也空了");
        assert_eq!(bar_ratio(TTL * 3, TTL), 1.0, "意外多给的时间不能画出超长的条");
        assert_eq!(bar_ratio(TTL_REVEAL, TTL_REVEAL), 1.0, "带按钮 TTL 满格同样为 1");
    }

    #[test]
    fn fade_in_reaches_full_then_fades_out_to_zero() {
        let now = Instant::now();
        let mk = |born_offset: Duration, closing: Option<Duration>| {
            let mut st = mk_state(now, None);
            st.born = now - born_offset;
            st.deadline = now;
            st.closing = closing.map(|d| now - d);
            st
        };
        assert_eq!(mk(Duration::ZERO, None).alpha(now), 0, "刚出现是全透明");
        assert_eq!(mk(FADE_IN, None).alpha(now), 255, "淡入结束是实心");
        assert_eq!(mk(TTL, None).alpha(now), 255, "停留期间不变");
        let half = FADE_OUT / 2;
        let mid = mk(TTL, Some(half)).alpha(now);
        assert!(mid > 0 && mid < 255, "淡出是渐变的，实际 {mid}");
        assert_eq!(mk(TTL, Some(FADE_OUT)).alpha(now), 0, "淡出结束必须归零，否则窗口收不掉");
    }
}
