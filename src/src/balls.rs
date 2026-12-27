#![cfg(windows)]
//! 屏幕边缘的设备球。
//!
//! 设计目标（来自实际使用反馈）：
//! - 平时**什么都不显示**，只在屏幕四条边留一条极细的感应条（为了能接到拖放）。
//! - 把文件拖到任意边缘，从那条边滑出「每台设备一个圆球」，松手即发。
//! - 有几个在线设备就有几个球，球里是设备类型的图标（与右键菜单同源）。
//!
//! 为什么必须用 OLE `IDropTarget`：只有它能拿到"拖到窗口上方但还没松手"这个事件
//! （`DragEnter` / `DragOver`），`WM_DROPFILES` 只会在松手后收到，做不出"靠近才展开"。
//!
//! 窗口是 `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`：
//! 不进任务栏、不抢焦点、自己逐像素算 alpha 贴到屏幕上。

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetObjectW, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    LOGFONTW,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    GdipAddPathArc, GdipClosePathFigure, GdipCreateBitmapFromScan0, GdipCreateFontFromLogfontW,
    GdipCreateFromHDC, GdipCreateLineBrushFromRect, GdipCreatePath, GdipCreatePen1, GdipCreatePen2,
    GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont, GdipDeleteGraphics,
    GdipDeletePath, GdipDeletePen, GdipDeleteStringFormat, GdipDisposeImage, GdipDrawEllipse,
    GdipDrawImageRectI, GdipDrawPath, GdipDrawString, GdipFillEllipse, GdipFillPath,
    GdipMeasureString, GdipSetInterpolationMode, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdipSetStringFormatAlign, GdipSetStringFormatLineAlign, GdipSetStringFormatTrimming,
    GdipSetTextRenderingHint, GdiplusStartup, GdiplusStartupInput, FillModeAlternate,
    GpBitmap, GpBrush, GpFont, GpGraphics, GpImage, GpLineGradient, GpPath, GpPen, GpSolidFill,
    GpStringFormat, InterpolationModeHighQualityBicubic, LinearGradientModeVertical, PixelOffsetModeHighQuality,
    RectF, SmoothingModeAntiAlias, StringAlignmentCenter, StringFormatFlagsLineLimit,
    StringFormatFlagsNoWrap, StringTrimmingEllipsisCharacter, TextRenderingHintAntiAlias,
    UnitPixel, WrapModeTile,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Ole::{OleInitialize, RegisterDragDrop, ReleaseStgMedium};
use windows_sys::Win32::System::Com::{
    STGMEDIUM, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
};
use windows_sys::Win32::UI::Shell::DragQueryFileW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClassNameW, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, KillTimer, PostMessageW,
    RegisterClassW, SendMessageTimeoutW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow,
    WindowFromPoint, GetAncestor, GA_ROOT, GWLP_USERDATA, HWND_TOPMOST, MSG, SMTO_ABORTIFHUNG, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WM_NCHITTEST, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::peers::{self, PeerInfo};

// ---------------------------------------------------------------- 常量

const WM_ANIM: u32 = 0x0400 + 71; // WM_APP + 71，动画帧
const TIMER_ANIM: usize = 1;
const TIMER_HIDE: usize = 2;
/// 四边统一的 OLE 文件拖拽接收盘宽度（px）：从各自有效桌面边缘向内 112px，左/上/下/右完全一致。
/// 仅在左键按住期间可见（alpha=1 像素肉眼不可见、HTTRANSPARENT 穿透普通鼠标），使拖文件距边约 112px 即触发图标弹出；
/// 112 不大于任何展开厚度（左右 210、上 112、下 124），展开时窗口位置基准不跳变。
const IDLE_STRIP: i32 = 112;
/// 沿边锚点取整步长（40px）：不做像素级实时跟随
const ANCHOR_STEP: f32 = 40.0;
/// 鼠标沿边预测位置偏离当前锚点超过 20px 就平滑挪动目标（原 110px 死区导致球组呆滞大跳）
const ANCHOR_DEADZONE: f32 = 20.0;
/// 允许活动的沿边范围（工作区比例的 14% ~ 86%）：不夸张，远离四个角落
const ANCHOR_BAND_LO: f32 = 0.14;
const ANCHOR_BAND_HI: f32 = 0.86;
const WM_BALLS_REFRESH: u32 = 0x0400 + 72;
const WM_BALLS_REPAINT: u32 = 0x0400 + 73;
const WM_BALLS_RELAYOUT: u32 = 0x0400 + 74;
const TIMER_IDLE_CHECK: usize = 3;
/// 速度预测协调定时器（挂在第一条 Dock 窗口上，固定 25ms 检查接收盘显隐与收起看门狗，不做未触边猜测弹出）
const TIMER_PREDICT: usize = 4;
static PREDICT_INTERVAL_MS: AtomicU32 = AtomicU32::new(25);

// ---- 速度/方向预测与防误发阈值（已评审定稿） ----
/// 速度估计时间窗（ms）：最近 50ms 采样做一元线性回归
const VEL_WINDOW_MS: u64 = 50;
/// 速度噪声下限（px/s）：合速度低于此值视为停手，不做位移预推
const V_NOISE: f32 = 40.0;
/// 沿边锚点前推时间（ms）与沿边最大预推距离（px）
const T_ANCHOR_PRED_MS: f32 = 80.0;
const D_PRED_MAX: f32 = 60.0;
/// 目标高亮前推时间（ms）
const T_TARGET_PRED_MS: f32 = 60.0;
/// 松手瞬间前推时间（ms）
const T_RELEASE_PRED_MS: f32 = 50.0;
/// 预测吸附半径（px）：预测落点距最近球心 <=60px 吸附该球，超出不发送
const SNAP_RADIUS_PX: f32 = 60.0;
/// 预测锁定防抖（ms）：当前无高亮球初次亮起 40ms，已有高亮球切换目标 70ms
const T_STICKY_FIRST_MS: u64 = 40;
const T_STICKY_SWITCH_MS: u64 = 70;
/// 光标离开窗口后的延迟收起宽限（ms）：宽限内窗口保持展开，OLE 仍可原生投递 Drop
const T_LEAVE_GRACE_MS: u64 = 220;
/// 收起动画硬兜底超时（ms）：超过此时长未收尾则强制 finish_idle 隐藏，杜绝卡在大展开窗口
const COLLAPSE_HARD_TIMEOUT_MS: u128 = 600;
/// 投放保护区（四边统一 210px）：覆盖展开厚度（左右 210、上 112、下 124）与侧边标签带（74~198px）。
/// 光标在保护区内绝不触发取消红线；必须走出保护区且持续背离 >=250ms，或离边 >300px，才算主动取消。
const EXPANDED_ZONE_PX: f32 = 210.0;
const D_CANCEL_FAR_PX: f32 = 300.0;
const V_BACK_CANCEL: f32 = 200.0;
const T_BACK_CANCEL_MS: u64 = 250;
/// 展开态左/右窗口厚度（容纳球侧边名称胶囊；待机接收盘为 IDLE_STRIP=112px）
const EXPANDED_SIDE_W: i32 = 210;
const DROPEFFECT_NONE: u32 = 0;
// 本地自检消息（不触发 OLE，只在窗口上执行与 drop_enter 完全相同的 enter_at 逻辑）
const WM_BALLS_SIM_ENTER: u32 = 0x0400 + 95;
const WM_BALLS_SIM_OVER: u32 = 0x0400 + 96;
const WM_BALLS_SIM_LEAVE: u32 = 0x0400 + 97;
/// 自检专用：以合成时间戳序列驱动真实 apply_drag_prediction 速度预测管线，同步返回 dock.hover
const WM_BALLS_SIM_PREDICT: u32 = 0x0400 + 98;
/// 自检专用：验证未按左键时窄条彻底隐藏、以及大偏差收起 600ms 内必收尾隐藏
const WM_BALLS_SIM_IDLE: u32 = 0x0400 + 99;
/// 自检消息：wparam=1 把接收盘切到与左键按住时完全一致的可见 alpha=1 状态（不动真鼠标/键盘），wparam=0 恢复隐藏穿透
const WM_BALLS_SIM_CATCH: u32 = 0x0400 + 100;
const CF_HDROP: u16 = 15;
const DROPEFFECT_COPY: u32 = 1;

const IID_IDROP_TARGET: GUID = GUID {
    data1: 0x0000_0122,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_IUNKNOWN: GUID = GUID {
    data1: 0,
    data2: 0,
    data3: 0,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    fn all() -> [Edge; 4] {
        [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom]
    }

    fn vertical(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }
}

fn px(v: i32) -> i32 {
    v
}

/// 球的直径、沿边间距（逻辑像素，96 DPI 基准）：常态球间距严格保持 BALL + GAP = 60px
const BALL: i32 = 48;
const GAP: i32 = 12;
/// 名称标签高度、与球外缘的净间距（上下边沿竖直方向，左右边沿水平方向）
const LABEL_H: i32 = 22;
const LABEL_TOP_GAP: i32 = 5;
const LABEL_SIDE_GAP: i32 = 8;

// ---------------------------------------------------------------- 窗口状态

#[derive(Clone, Copy)]
struct Spring {
    /// 0 = 完全藏在屏幕边缘外，1 = 到位（>1 为过冲）
    x: f32,
    v: f32,
}

#[repr(C)]
struct Dock {
    vtbl: *const DropVtbl,
    refs: AtomicU32,
    hwnd: HWND,
    edge: Edge,
    devices: Vec<PeerInfo>,
    hover: i32,
    /// 是否由拖放（而不是手动唤起）打开
    from_drag: bool,
    /// 目标状态：true 展开 / false 收起（收起动画播完才回待机窄条）
    open: bool,
    /// 每颗球的弹簧状态（固定 8 槽，下标与 devices 对齐）
    springs: [Spring; 8],
    /// 名称标签透明度：仅悬停/预测锁定球趋近 1，其余趋近 0（悬停才弹标签）
    label_a: [f32; 8],
    /// 自检消息注入模拟设备时置 true；此状态拒绝任何真实 drop 发送
    sim_mock: bool,
    /// 本次展开的起点（用于错峰延迟）
    anim_t0: std::time::Instant,
    last_tick: std::time::Instant,
    /// 组中心沿边位置（窗口坐标）：进入边缘对齐鼠标，拖拽中按预测沿边位置带死区平滑挪动
    anchor: f32,
    anchor_target: f32,
    /// 最近的光标采样 (时间, 屏幕x, 屏幕y)，用于线性回归速度方向
    samples: std::collections::VecDeque<(std::time::Instant, f32, f32)>,
    /// 光标当前是否处于本窗口的 OLE 拖拽会话内（DragEnter 置 true，DragLeave/Drop 置 false）
    ole_inside: bool,
    /// 本次进入本窗口的 OLE 拖拽是否带 CF_HDROP 文件（非文件拖拽返回 DROPEFFECT_NONE 不抢占）
    drag_has_files: bool,
    /// 是否由“未触边速度预测”提前展开、尚未被 OLE DragEnter 接管
    pre_opened: bool,
    pre_t0: std::time::Instant,
    /// 光标离开窗口（或松开左键未收到 Drop）的起始时间，超过 T_LEAVE_GRACE_MS 后收起
    leave_t0: Option<std::time::Instant>,
    /// 背离边缘法向速度持续超标（向屏幕内部回拉取消）的起始时间
    away_since: Option<std::time::Instant>,
    /// 预测悬停候选球与候选开始时间（用于目标切换防抖）
    hover_cand: i32,
    hover_cand_since: Option<std::time::Instant>,
}

static DOCKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static ENABLED: AtomicU32 = AtomicU32::new(0);

unsafe fn dock_ref(ptr: *mut c_void) -> &'static mut Dock {
    &mut *(ptr as *mut Dock)
}

// ---------------------------------------------------------------- 几何

/// 工作区（不含任务栏）
fn work_area() -> (i32, i32, i32, i32) {
    crate::float::work_area()
}

/// 显示器物理矩形（含任务栏）：待机感应条贴到真正的屏幕四边与四角，
/// 避免底边悬在任务栏上方、左右边在最下面 48px 留出触发盲区。
fn monitor_rect() -> (i32, i32, i32, i32) {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    let (wl, wt, wr, wb) = work_area();
    unsafe {
        let center = POINT { x: (wl + wr) / 2, y: (wt + wb) / 2 };
        let mon = MonitorFromPoint(center, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if !mon.is_null() && GetMonitorInfoW(mon, &mut mi) != 0 {
            return (mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom);
        }
    }
    (wl, wt, wr, wb)
}

/// 窗口几何。expanded=true 为展开态；false 为待机 OLE 接收盘（四边统一 IDLE_STRIP=112px 触发宽度）。
/// 窗口尺寸只在 expand / finish_idle 时各改一次，动画与拖放过程中绝不动。
/// 沿边坐标基准（竖边的 wy、横边的 wx）在待机与展开下严格一致，锚点不会因展开跳变；
/// 底边贴工作区底 wb（任务栏上沿）而不是物理屏底，避免窄条埋进任务栏被 Shell_TrayWnd 抢走命中。
fn geom(edge: Edge, expanded: bool) -> (i32, i32, i32, i32) {
    let (left, top, right, bottom) = monitor_rect();
    let (_, _, _, wb) = work_area();
    match edge {
        Edge::Left => {
            let w = if expanded { px(EXPANDED_SIDE_W) } else { px(IDLE_STRIP) };
            (left, top, w, bottom - top)
        }
        Edge::Right => {
            let w = if expanded { px(EXPANDED_SIDE_W) } else { px(IDLE_STRIP) };
            (right - w, top, w, bottom - top)
        }
        Edge::Top => {
            let h = if expanded { px(112) } else { px(IDLE_STRIP) };
            (left, top, right - left, h)
        }
        Edge::Bottom => {
            let h = if expanded { px(124) } else { px(IDLE_STRIP) };
            (left, wb - h, right - left, h)
        }
    }
}

unsafe fn win_rect(dock: &Dock) -> (i32, i32, i32, i32) {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    GetWindowRect(dock.hwnd, &mut rc);
    (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
}

fn along_mid(edge: Edge, w: i32, h: i32) -> f32 {
    if edge.vertical() { h as f32 / 2.0 } else { w as f32 / 2.0 }
}

/// 把期望的沿边位置限制在安全范围内：40px 取整 + 14%~86% 带宽 + 整组球/标签不越出两端。
fn clamp_anchor(edge: Edge, raw: f32, count: usize, w: i32, h: i32) -> f32 {
    let l = if edge.vertical() { h as f32 } else { w as f32 };
    let ball = px(BALL) as f32;
    // 悬停才弹标签且朝屏幕内侧放：竖边步长只占球本身+间距；横边预留标签半宽防止最外端标签出屏
    let step = ball + px(GAP) as f32;
    let n = if count == 0 { 1 } else { count.min(8) } as f32;
    // 统一 72px 边距：既容得下横边标签半宽（124/2=62），也容得下竖边悬停末球时下方挤出的标签
    let margin = px(72) as f32;
    let half_ext = (n - 1.0) * step / 2.0 + margin;
    let mid = l / 2.0;
    let fit_lo = (half_ext + 16.0).min(mid);
    let fit_hi = (l - half_ext - 16.0).max(mid);
    let lo = (l * ANCHOR_BAND_LO).max(fit_lo);
    let hi = (l * ANCHOR_BAND_HI).min(fit_hi);
    let (lo, hi) = if lo > hi { (mid, mid) } else { (lo, hi) };
    let q = (raw / ANCHOR_STEP).round() * ANCHOR_STEP;
    q.clamp(lo, hi)
}

/// 球的静止球心（窗口坐标）。沿边方向以 anchor 为中心排列，常态球间距严格为 BALL+GAP（60px）不变。
fn ball_rest_center(edge: Edge, index: usize, count: usize, w: i32, h: i32, anchor: f32) -> (f32, f32) {
    let ball = px(BALL) as f32;
    let step = ball + px(GAP) as f32;
    let n = count.max(1) as f32;
    let off = (index as f32 - (n - 1.0) / 2.0) * step;
    let (_, mt, _, _) = monitor_rect();
    let (_, wt, _, _) = work_area();
    // 左/右球心贴边原样（标签放朝屏幕内侧的侧边）；顶部标签在球下方；底部标签在球上方（朝内侧，不碰任务栏）
    let pos_rest = match edge {
        Edge::Left => ball / 2.0 + 18.0,
        Edge::Right => w as f32 - (ball / 2.0 + 18.0),
        Edge::Top => (wt - mt) as f32 + ball / 2.0 + 14.0,
        Edge::Bottom => {
            let block_h = px(LABEL_H) as f32 + px(LABEL_TOP_GAP) as f32 + ball;
            let top_margin = ((h as f32 - block_h) / 2.0).max(10.0);
            top_margin + px(LABEL_H) as f32 + px(LABEL_TOP_GAP) as f32 + ball / 2.0
        }
    };
    match edge {
        Edge::Left | Edge::Right => (pos_rest, anchor + off),
        Edge::Top | Edge::Bottom => (anchor + off, pos_rest),
    }
}

/// 标签胶囊在窗口坐标系中的目标矩形（label_a=1 稳定态）：用于绘制与测试共用同一落位规则。
fn label_rect_for(edge: Edge, cx: f32, cy: f32, label_w: f32, w: i32, h: i32) -> (f32, f32, f32, f32) {
    let r = px(BALL) as f32 / 2.0;
    let lh = px(LABEL_H) as f32;
    let lw = label_w.clamp(px(36) as f32, px(124) as f32);
    match edge {
        // 左侧球：标签在球右侧（朝屏幕内侧），垂直与球心居中
        Edge::Left => {
            let lx = (cx + r + px(LABEL_SIDE_GAP) as f32).clamp(px(4) as f32, (w as f32 - lw - px(4) as f32).max(px(4) as f32));
            let ly = (cy - lh / 2.0).clamp(px(4) as f32, (h as f32 - lh - px(4) as f32).max(px(4) as f32));
            (lx, ly, lw, lh)
        }
        // 右侧球：标签在球左侧（朝屏幕内侧），垂直与球心居中
        Edge::Right => {
            let lx = (cx - r - px(LABEL_SIDE_GAP) as f32 - lw).clamp(px(4) as f32, (w as f32 - lw - px(4) as f32).max(px(4) as f32));
            let ly = (cy - lh / 2.0).clamp(px(4) as f32, (h as f32 - lh - px(4) as f32).max(px(4) as f32));
            (lx, ly, lw, lh)
        }
        // 顶部保持当前：标签在球正下方
        Edge::Top => {
            let lx = (cx - lw / 2.0).round().clamp(px(6) as f32, (w as f32 - lw - px(6) as f32).max(px(6) as f32));
            let ly = cy + r + px(LABEL_TOP_GAP) as f32;
            (lx, ly, lw, lh)
        }
        // 底部：标签在球上方（朝屏幕内侧），避开任务栏
        Edge::Bottom => {
            let lx = (cx - lw / 2.0).round().clamp(px(6) as f32, (w as f32 - lw - px(6) as f32).max(px(6) as f32));
            let ly = cy - r - px(LABEL_TOP_GAP) as f32 - lh;
            (lx, ly, lw, lh)
        }
    }
}

/// 动画中的球心：spring_x = 0 时在屏幕边框外，spring_x = 1 在静止位，>1 为过冲。
fn ball_pos(dock: &Dock, index: usize, w: i32, h: i32) -> (f32, f32) {
    let (rx, ry) = ball_rest_center(dock.edge, index, dock.devices.len(), w, h, dock.anchor);
    let margin = px(BALL) as f32 / 2.0 + 3.0;
    let s = dock.springs.get(index).map(|sp| sp.x).unwrap_or(0.0);
    match dock.edge {
        Edge::Left => {
            let hidden = -margin;
            (hidden + (rx - hidden) * s, ry)
        }
        Edge::Right => {
            let hidden = w as f32 + margin;
            (hidden + (rx - hidden) * s, ry)
        }
        Edge::Top => {
            let hidden = -margin;
            (rx, hidden + (ry - hidden) * s)
        }
        Edge::Bottom => {
            let hidden = h as f32 + margin;
            (rx, hidden + (ry - hidden) * s)
        }
    }
}

/// 在给定半径内找离 (lx, ly) 最近的一颗球（lx/ly 为窗口坐标；弹簧弹出不足 0.35 的球不参与）。
fn nearest_ball_within(dock: &Dock, lx: f32, ly: f32, w: i32, h: i32, max_r: f32) -> i32 {
    let mut best = -1i32;
    let mut best_d2 = max_r * max_r;
    for i in 0..dock.devices.len().min(8) {
        if dock.springs[i].x < 0.35 {
            continue; // 还没挤出屏幕的球不可投
        }
        let (cx, cy) = ball_pos(dock, i, w, h);
        let dx = lx - cx;
        let dy = ly - cy;
        let d2 = dx * dx + dy * dy;
        if d2 <= best_d2 {
            best_d2 = d2;
            best = i as i32;
        }
    }
    best
}

/// 光标直接悬停命中（28px 半径，保证相邻命中圈互不重叠）
fn hit_test(dock: &Dock, lx: i32, ly: i32, w: i32, h: i32) -> i32 {
    let r = px(BALL) as f32 / 2.0 + px(4) as f32;
    nearest_ball_within(dock, lx as f32, ly as f32, w, h, r)
}

// ---------------------------------------------------------------- 速度与方向预测（纯函数核心）

/// 最近 VEL_WINDOW_MS(50ms) 内采样点做一元线性回归求 (vx, vy)（px/s），合速度低于 V_NOISE 视为静止。
fn estimate_velocity(
    samples: &std::collections::VecDeque<(std::time::Instant, f32, f32)>,
    now: std::time::Instant,
) -> (f32, f32) {
    let win = std::time::Duration::from_millis(VEL_WINDOW_MS);
    let pts: Vec<(f64, f64, f64)> = samples
        .iter()
        .filter_map(|(t, x, y)| {
            if *t > now {
                return None;
            }
            let age = now.duration_since(*t);
            if age > win {
                return None;
            }
            Some((-age.as_secs_f64(), *x as f64, *y as f64))
        })
        .collect();
    if pts.len() < 3 {
        return (0.0, 0.0);
    }
    let span = pts.last().map(|p| p.0).unwrap_or(0.0) - pts.first().map(|p| p.0).unwrap_or(0.0);
    if span < 0.015 {
        return (0.0, 0.0);
    }
    let n = pts.len() as f64;
    let mt = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let mx = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.2).sum::<f64>() / n;
    let mut stt = 0.0;
    let mut stx = 0.0;
    let mut sty = 0.0;
    for (t, x, y) in &pts {
        let dt = t - mt;
        stt += dt * dt;
        stx += dt * (x - mx);
        sty += dt * (y - my);
    }
    if stt < 1e-6 {
        return (0.0, 0.0);
    }
    let vx = stx / stt;
    let vy = sty / stt;
    if (vx * vx + vy * vy).sqrt() < V_NOISE as f64 {
        (0.0, 0.0)
    } else {
        (vx as f32, vy as f32)
    }
}

/// 速度在“朝向该屏幕边缘”法向上的分量（px/s，正值表示朝边缘冲，负值表示往屏幕内部回拉）
fn toward_velocity(edge: Edge, vx: f32, vy: f32) -> f32 {
    match edge {
        Edge::Left => -vx,
        Edge::Right => vx,
        Edge::Top => -vy,
        Edge::Bottom => vy,
    }
}

/// 速度沿屏幕边缘方向的分量（px/s）
fn along_velocity(edge: Edge, vx: f32, vy: f32) -> f32 {
    if edge.vertical() { vy } else { vx }
}

/// 光标到边缘触发基准线的垂直距离（px）：左/上量到物理边，右量到 mr，底边量到工作区底 wb（任务栏上沿）
fn edge_distance(edge: Edge, sx: f32, sy: f32, mon: (i32, i32, i32, i32), wb: i32) -> f32 {
    match edge {
        Edge::Left => sx - mon.0 as f32,
        Edge::Right => mon.2 as f32 - sx,
        Edge::Top => sy - mon.1 as f32,
        Edge::Bottom => wb as f32 - sy,
    }
}

/// 松手/目标预测落点（屏幕坐标）：沿边预推不超过 D_PRED_MAX(60px)，且整体夹在屏幕有效范围内
fn predict_drop_point(
    sx: f32,
    sy: f32,
    vx: f32,
    vy: f32,
    horizon_ms: f32,
    edge: Edge,
    mon: (i32, i32, i32, i32),
    wb: i32,
) -> (f32, f32) {
    let dt = (horizon_ms / 1000.0).max(0.0);
    let mut px = sx + vx * dt;
    let mut py = sy + vy * dt;
    let shift = if edge.vertical() { py - sy } else { px - sx };
    let clamped = shift.clamp(-D_PRED_MAX, D_PRED_MAX);
    if edge.vertical() {
        py = sy + clamped;
    } else {
        px = sx + clamped;
    }
    px = px.clamp(mon.0 as f32, (mon.2 - 1) as f32);
    let bot = if edge == Edge::Bottom { wb as f32 } else { (mon.3 - 1) as f32 };
    py = py.clamp(mon.1 as f32, bot);
    (px, py)
}

/// 是否触发防误发红线：保护区（d_edge <=210px，含球与侧边标签）内一律不取消；
/// 走出保护区后，离边 >300px 或持续背离边缘（away_ms >=250ms，调用方保证仅在保护区外累计）才取消
fn cancel_redline(_edge: Edge, d_edge: f32, away_ms: u64) -> bool {
    if d_edge <= EXPANDED_ZONE_PX {
        return false;
    }
    d_edge > D_CANCEL_FAR_PX || away_ms >= T_BACK_CANCEL_MS
}

/// 预测悬停决策（纯函数）：光标直接压在球上立即高亮；否则按预测落点 60px 内最近球做防抖切换
fn decide_hover(
    cur_hover: i32,
    cur_cand: i32,
    cur_since: Option<std::time::Instant>,
    direct: i32,
    pred_hit: i32,
    now: std::time::Instant,
) -> (i32, i32, Option<std::time::Instant>) {
    if direct >= 0 {
        return (direct, -1, None);
    }
    if pred_hit < 0 {
        return (-1, -1, None);
    }
    if cur_hover == pred_hit {
        return (cur_hover, -1, None);
    }
    let need_ms = if cur_hover < 0 { T_STICKY_FIRST_MS } else { T_STICKY_SWITCH_MS };
    if cur_cand != pred_hit {
        return (cur_hover, pred_hit, Some(now));
    }
    let elapsed = cur_since.map(|t| now.saturating_duration_since(t).as_millis() as u64).unwrap_or(0);
    if elapsed >= need_ms {
        (pred_hit, -1, None)
    } else {
        (cur_hover, cur_cand, cur_since)
    }
}
// ---------------------------------------------------------------- 绘制

struct Surface {
    mem: HDC,
    dib: HBITMAP,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Surface {
    unsafe fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(std::ptr::null_mut());
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        let mem = CreateCompatibleDC(screen);
        ReleaseDC(std::ptr::null_mut(), screen);
        if dib.is_null() || mem.is_null() || bits.is_null() {
            if !mem.is_null() {
                DeleteDC(mem);
            }
            if !dib.is_null() {
                DeleteObject(dib as _);
            }
            return None;
        }
        SelectObject(mem, dib);
        Some(Surface { mem, dib, bits: bits as *mut u8, w, h })
    }

    unsafe fn clear(&mut self) {
        std::ptr::write_bytes(self.bits, 0, (self.w * self.h * 4) as usize);
    }

    /// 根据"圆 + 圆角矩形"的形状算 alpha，顺手预乘颜色（分层窗口要预乘）
    /// 贴边 10px 补一层 alpha=1 的隐形像素：保证拖放一定能撞上窗口，又完全不挡桌面图标。
    unsafe fn edge_anchor(&mut self, edge: Edge) {
        let band = 10;
        for y in 0..self.h {
            for x in 0..self.w {
                let inside = match edge {
                    Edge::Right => x >= self.w - band,
                    Edge::Left => x < band,
                    Edge::Bottom => y >= self.h - band,
                    Edge::Top => y < band,
                };
                if inside {
                    let base = ((y * self.w + x) * 4) as usize;
                    if *self.bits.add(base + 3) == 0 {
                        *self.bits.add(base + 3) = 1;
                    }
                }
            }
        }
    }

    /// 展开态把整块矩形 alpha 兜底为 1（RGB 仍为 0，预乘 alpha 下只挡 1/255 亮度，肉眼完全看不见）。
    /// 原因：分层窗口 alpha=0 的像素会被 WindowFromPoint 穿透；球外沿与贴边隐形带之间有缝隙，
    /// 鼠标一移进缝隙 OLE 就收到别的窗口而发来 DragLeave，造成毫秒级反复 DragEnter/DragLeave。
    unsafe fn fill_alpha_one(&mut self) {
        for i in 0..(self.w * self.h) as usize {
            let a = self.bits.add(i * 4 + 3);
            if *a == 0 {
                *a = 1;
            }
        }
    }
    unsafe fn commit(&self, hwnd: HWND, x: i32, y: i32) {
        let mut pt_dst = POINT { x, y };
        let size = SIZE { cx: self.w, cy: self.h };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        let screen = GetDC(std::ptr::null_mut());
        let ok = UpdateLayeredWindow(
            hwnd,
            screen,
            &mut pt_dst,
            &size,
            self.mem,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );
        if ok == 0 {
            crate::tray::log_line(&format!(
                "[球] UpdateLayeredWindow 失败 err={}",
                windows_sys::Win32::Foundation::GetLastError()
            ));
        }
        ReleaseDC(std::ptr::null_mut(), screen);
    }

    unsafe fn drop(self) {
        DeleteDC(self.mem);
        DeleteObject(self.dib as _);
    }
}

// ---------------------------------------------------------------- 高清内嵌图标与 GDI+ 玻璃质感绘制

const PX_FORMAT_32BPP_ARGB: i32 = 0x26200A; // PixelFormat32bppARGB（直 alpha，内存序 B,G,R,A，已实测）

fn ensure_gdip() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut token: usize = 0;
        // GDI+ 允许重复 Startup（内部引用计数）；与项目 gp.rs 的动态加载并存安全，进程退出时系统回收。
        GdiplusStartup(&mut token, &input, std::ptr::null_mut());
    });
}

struct GpIcon {
    img: *mut GpImage,
    // GdipCreateBitmapFromScan0 不拷贝像素，底层像素缓冲必须与 GpImage 同寿命存活
    _buf: Box<[u8]>,
}

struct GpLabelFont {
    font: *mut GpFont,
    format: *mut GpStringFormat,
}

thread_local! {
    static GP_ICON_CACHE: std::cell::RefCell<std::collections::HashMap<String, GpIcon>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static GP_LABEL_FONT: std::cell::RefCell<Option<GpLabelFont>> =
        std::cell::RefCell::new(None);
}

fn icon_source_b64(kind: &str) -> &'static str {
    match kind {
        "phone" => crate::ball_icons_data::ICON_PHONE,
        "tablet" => crate::ball_icons_data::ICON_TABLET,
        // 局域网发现中真实 Windows 电脑的 kind 为 "computer"（discovery.rs），与模拟/旧值 "pc" 共用显示器图标
        "computer" | "pc" => crate::ball_icons_data::ICON_PC,
        "mac" => crate::ball_icons_data::ICON_MAC,
        "searching" => crate::ball_icons_data::ICON_SEARCHING,
        _ => crate::ball_icons_data::ICON_DEVICE,
    }
}

/// 官方风图标：源位图为白色描边 + 48% 白内屏（直 alpha BGRA）。
/// 深色主题直接用白色；浅色磨砂球下改用深石板色 RGB(30,36,48) 描边，alpha 保持不变避免白压白。
unsafe fn load_gp_icon(kind: &str, dark: bool) -> *mut GpImage {
    ensure_gdip();
    let key = format!("{kind}:{}", if dark { "dark" } else { "light" });
    GP_ICON_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(entry) = map.get(&key) {
            return entry.img;
        }
        use base64::Engine;
        let Ok(mut bytes) = base64::engine::general_purpose::STANDARD.decode(icon_source_b64(kind)) else {
            return std::ptr::null_mut();
        };
        if bytes.len() != 64 * 64 * 4 {
            return std::ptr::null_mut();
        }
        if !dark {
            for px in bytes.chunks_exact_mut(4) {
                if px[3] == 0 {
                    continue;
                }
                // BGRA 顺序：B=48, G=36, R=30
                px[0] = 48;
                px[1] = 36;
                px[2] = 30;
            }
        }
        let boxed = bytes.into_boxed_slice();
        let mut bmp: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(64, 64, 64 * 4, PX_FORMAT_32BPP_ARGB, boxed.as_ptr(), &mut bmp) != 0
            || bmp.is_null()
        {
            return std::ptr::null_mut();
        }
        let img = bmp as *mut GpImage;
        map.insert(key, GpIcon { img, _buf: boxed });
        img
    })
}

fn clear_icon_cache() {
    GP_ICON_CACHE.with(|cache| unsafe {
        let mut map = cache.borrow_mut();
        for e in map.values() {
            if !e.img.is_null() {
                GdipDisposeImage(e.img);
            }
        }
        map.clear();
    });
}

fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

fn with_alpha(argb_color: u32, factor: f32) -> u32 {
    let a0 = ((argb_color >> 24) & 0xFF) as f32;
    let a = (a0 * factor.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u32;
    (argb_color & 0x00FF_FFFF) | (a << 24)
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u8
}

fn lerp_argb(c1: u32, c2: u32, t: f32) -> u32 {
    let a = lerp_u8((c1 >> 24) as u8, (c2 >> 24) as u8, t);
    let r = lerp_u8((c1 >> 16) as u8, (c2 >> 16) as u8, t);
    let g = lerp_u8((c1 >> 8) as u8, (c2 >> 8) as u8, t);
    let bl = lerp_u8(c1 as u8, c2 as u8, t);
    argb(a, r, g, bl)
}

unsafe fn gp_solid(argb_color: u32) -> *mut GpBrush {
    let mut b: *mut GpSolidFill = std::ptr::null_mut();
    GdipCreateSolidFill(argb_color, &mut b);
    b as *mut GpBrush
}

unsafe fn gp_vgrad(x: f32, y: f32, w: f32, h: f32, top: u32, bot: u32) -> *mut GpBrush {
    let rc = RectF { X: x, Y: y, Width: w, Height: h };
    let mut b: *mut GpLineGradient = std::ptr::null_mut();
    GdipCreateLineBrushFromRect(&rc, top, bot, LinearGradientModeVertical, WrapModeTile, &mut b);
    b as *mut GpBrush
}

unsafe fn gp_pen(argb_color: u32, width: f32) -> *mut GpPen {
    let mut p: *mut GpPen = std::ptr::null_mut();
    GdipCreatePen1(argb_color, width, UnitPixel, &mut p);
    p
}

unsafe fn gp_grad_pen(brush: *mut GpBrush, width: f32) -> *mut GpPen {
    let mut p: *mut GpPen = std::ptr::null_mut();
    GdipCreatePen2(brush, width, UnitPixel, &mut p);
    p
}

unsafe fn round_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut p: *mut GpPath = std::ptr::null_mut();
    GdipCreatePath(FillModeAlternate, &mut p);
    if p.is_null() {
        return p;
    }
    let d = (r * 2.0).min(w).min(h);
    if d <= 0.0 || w <= 0.0 || h <= 0.0 {
        GdipDeletePath(p);
        return std::ptr::null_mut();
    }
    GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(p, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(p, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(p, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(p);
    p
}

unsafe fn with_label_font<R>(
    hdc: HDC,
    f: impl FnOnce(*mut GpFont, *mut GpStringFormat) -> R,
) -> Option<R> {
    ensure_gdip();
    let size_px = px(12);
    GP_LABEL_FONT.with(|cell| {
        let need_new = {
            let cur = cell.borrow();
            match cur.as_ref() {
                Some(lf) => lf.font.is_null() || lf.format.is_null(),
                None => true,
            }
        };
        if need_new {
            let mut slot = cell.borrow_mut();
            if let Some(prev) = slot.take() {
                if !prev.font.is_null() {
                    GdipDeleteFont(prev.font);
                }
                if !prev.format.is_null() {
                    GdipDeleteStringFormat(prev.format);
                }
            }
            let hf = crate::ui::font::ui(size_px, 400);
            if hf.is_null() {
                return None;
            }
            let mut lfw: LOGFONTW = std::mem::zeroed();
            GetObjectW(hf, std::mem::size_of::<LOGFONTW>() as i32, &mut lfw as *mut _ as *mut c_void);
            DeleteObject(hf);
            let mut font: *mut GpFont = std::ptr::null_mut();
            if GdipCreateFontFromLogfontW(hdc, &lfw, &mut font) != 0 || font.is_null() {
                return None;
            }
            let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
            GdipCreateStringFormat(StringFormatFlagsNoWrap | StringFormatFlagsLineLimit, 0, &mut fmt);
            if !fmt.is_null() {
                GdipSetStringFormatAlign(fmt, StringAlignmentCenter);
                GdipSetStringFormatLineAlign(fmt, StringAlignmentCenter);
                GdipSetStringFormatTrimming(fmt, StringTrimmingEllipsisCharacter);
            }
            *slot = Some(GpLabelFont { font, format: fmt });
        }
        let cur = cell.borrow();
        let lf = cur.as_ref()?;
        Some(f(lf.font, lf.format))
    })
}

/// 把待机 OLE 接收盘画成整片 alpha=1 像素（RGB=0，亮度仅被乘 254/255，肉眼完全不可见）并提交到窗口。
/// OLE 跨进程 WindowFromPoint 只看窗口可见 + 无 WS_EX_TRANSPARENT + alpha>=1，因此能在这里被找到。
unsafe fn paint_catch_strip(dock: &Dock) {
    let (x, y, w, h) = win_rect(dock);
    if let Some(mut surface) = Surface::new(w, h) {
        surface.clear();
        for i in 0..(w * h) as usize {
            *surface.bits.add(i * 4 + 3) = 1;
        }
        surface.commit(dock.hwnd, x, y);
        surface.drop();
    }
}

unsafe fn paint(dock: &mut Dock) {
    let (x, y, w, h) = win_rect(dock);
    let Some(mut surface) = Surface::new(w, h) else {
        return;
    };
    surface.clear();

    let all_zero = dock.springs.iter().all(|s| s.x.abs() < 0.003);
    if !dock.open && all_zero {
        // 仅在左键按住期间保留供 OLE 识别的 112px 接收盘像素；左键松开立即 alpha=0 并隐藏窗口。
        // 普通鼠标命中走 WM_NCHITTEST（!dock.open 返回 HTTRANSPARENT）100% 穿透给下层应用。
        let lbtn = (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0;
        if lbtn {
            paint_catch_strip(dock);
        } else {
            surface.commit(dock.hwnd, x, y);
            ShowWindow(dock.hwnd, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE);
        }
        surface.drop();
        return;
    }

    ensure_gdip();
    let mut graphics: *mut GpGraphics = std::ptr::null_mut();
    if GdipCreateFromHDC(surface.mem, &mut graphics) != 0 || graphics.is_null() {
        surface.edge_anchor(dock.edge);
        for i in 0..(w * h) as usize {
            *surface.bits.add(i * 4 + 3) = 1;
        }
        surface.commit(dock.hwnd, x, y);
        surface.drop();
        return;
    }
    GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
    GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
    GdipSetPixelOffsetMode(graphics, PixelOffsetModeHighQuality);

    let count = dock.devices.len();
    let dark = crate::ui::theme::dark();
    let text_argb = crate::gp::colorref_to_argb(crate::ui::theme::MAIN());
    let r = px(BALL) as f32 / 2.0; // 半径 24（球径 48），保持正圆不拉伸

    struct LabelJob {
        lx: f32,
        ly: f32,
        lw: f32,
        lh: f32,
        text: String,
        alpha: f32,
    }

    let shown = if count == 0 { 1 } else { count.min(8) };
    let mut labels: Vec<LabelJob> = Vec::with_capacity(2);

    for i in 0..shown {
        let sx = dock.springs[i].x;
        if sx <= 0.001 {
            continue;
        }
        let (cx, cy) = ball_pos(dock, i, w, h);
        if cx + r + 6.0 < 0.0 || cx - r - 6.0 > w as f32 || cy + r + 6.0 < 0.0 || cy - r - 6.0 > h as f32 {
            continue;
        }
        let hovered = count > 0 && dock.hover == i as i32;
        let label_a = dock.label_a.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        // 悬停态用 label_a 平滑插值（悬停进入/离开光晕柔和过渡，非悬停球恒为 0，不亮光环、不弹标签）
        let hover_t = if hovered || label_a > 0.01 { label_a } else { 0.0 };

        // 柔和外阴影（范围限制在 4.5px 内，不会搭到相邻球）
        for &(expand, sa) in &[(4.5f32, 12u8), (3.1, 16), (1.9, 20), (0.8, 24)] {
            let rr = r + expand;
            let sb = gp_solid(argb(sa, 0, 0, 0));
            if !sb.is_null() {
                GdipFillEllipse(graphics, sb, cx - rr, cy - rr + 2.0, rr * 2.0, rr * 2.0);
                GdipDeleteBrush(sb);
            }
        }

        // 到位白光外晕（画在球体下方）：8 层平滑衰减纯白细环，柔和不夸张，不带任何彩色
        if hover_t > 0.01 {
            for k in 0..8u32 {
                let t = k as f32 / 7.0;
                let rr = r + 0.6 + t * 5.4;
                let falloff = (1.0 - t) * (1.0 - t);
                let a = (60.0 * falloff * hover_t).round() as u8;
                if a == 0 {
                    continue;
                }
                let p = gp_pen(argb(a, 255, 255, 255), 1.5);
                if !p.is_null() {
                    GdipDrawEllipse(graphics, p, cx - rr, cy - rr, rr * 2.0, rr * 2.0);
                    GdipDeletePen(p);
                }
            }
        }

        // 半透明磨砂玻璃球体（到位仅提亮为中性白/浅灰白，不带蓝色色偏）
        let (c_top, c_bot) = if dark {
            (lerp_argb(argb(132, 62, 74, 100), argb(158, 86, 96, 116), hover_t),
             lerp_argb(argb(122, 36, 44, 64), argb(146, 54, 64, 82), hover_t))
        } else {
            (lerp_argb(argb(150, 255, 255, 255), argb(186, 255, 255, 255), hover_t),
             lerp_argb(argb(136, 234, 241, 252), argb(172, 250, 250, 252), hover_t))
        };
        let body_br = gp_vgrad(cx - r, cy - r, r * 2.0, r * 2.0, c_top, c_bot);
        if !body_br.is_null() {
            GdipFillEllipse(graphics, body_br, cx - r, cy - r, r * 2.0, r * 2.0);
            GdipDeleteBrush(body_br);
        }

        // 玻璃边缘高光渐变描边（顶亮底柔，不粗重）
        let rim_top = if dark { argb(175, 255, 255, 255) } else { argb(235, 255, 255, 255) };
        let rim_bot = if dark { argb(72, 255, 255, 255) } else { argb(140, 135, 160, 195) };
        let rim_br = gp_vgrad(cx - r, cy - r, r * 2.0, r * 2.0, rim_top, rim_bot);
        if !rim_br.is_null() {
            let rp = gp_grad_pen(rim_br, 1.2);
            if !rp.is_null() {
                GdipDrawEllipse(graphics, rp, cx - r + 0.6, cy - r + 0.6, r * 2.0 - 1.2, r * 2.0 - 1.2);
                GdipDeletePen(rp);
            }
            GdipDeleteBrush(rim_br);
        }

        // 到位纯白细环（替换原蓝色 accent 光环）
        if hover_t > 0.01 {
            let hp = gp_pen(argb((225.0 * hover_t).round() as u8, 255, 255, 255), 1.6);
            if !hp.is_null() {
                GdipDrawEllipse(graphics, hp, cx - r + 1.0, cy - r + 1.0, r * 2.0 - 2.0, r * 2.0 - 2.0);
                GdipDeletePen(hp);
            }
        }

        // 官方风图标：手机维持 42px 不变；横向宽图标（平板/显示器/笔记本）缩小到 31px、通用设备与搜索 32px，
        // 使图标外框与球缘保持充足呼吸间距（手机外框半高约 13px，缩后平板半宽约 13.6px、笔记本底座半宽约 14.9px）。
        let kind = if count == 0 { "searching" } else { dock.devices[i].kind.as_str() };
        let icon_size = match kind {
            "phone" => px(42),
            "tablet" | "computer" | "pc" | "mac" => px(31),
            _ => px(32),
        };
        // 笔记本外轮廓几何中心略偏上（含底座在下方偏 0.75u），下移 1px 做光学居中
        let icon_dy = if kind == "mac" { 1.0f32 } else { 0.0f32 };
        let icon = load_gp_icon(kind, dark);
        if !icon.is_null() {
            GdipDrawImageRectI(
                graphics,
                icon,
                (cx - icon_size as f32 / 2.0).round() as i32,
                (cy + icon_dy - icon_size as f32 / 2.0).round() as i32,
                icon_size,
                icon_size,
            );
        }

        // 名称标签任务：只在悬停命中该球（label_a > 0.01）时收集，延后到所有球画完后统一绘制
        if label_a > 0.01 {
            let name = if count == 0 {
                "搜索中".to_string()
            } else {
                let raw = crate::config::label_for(&dock.devices[i]);
                let raw = if raw.trim().is_empty() { dock.devices[i].name.clone() } else { raw };
                crate::ui::text::truncate(&raw, 16).to_string()
            };
            let lh = px(LABEL_H);
            let max_label_w = px(124);
            let text: Vec<u16> = name.encode_utf16().collect();
            let measured_w = with_label_font(surface.mem, |font, _fmt| unsafe {
                let layout = RectF { X: 0.0, Y: 0.0, Width: 1200.0, Height: 100.0 };
                let mut bbox = RectF { X: 0.0, Y: 0.0, Width: 0.0, Height: 0.0 };
                let mut fit = 0i32;
                let mut lines = 0i32;
                GdipMeasureString(
                    graphics, text.as_ptr(), text.len() as i32, font,
                    &layout, std::ptr::null(), &mut bbox, &mut fit, &mut lines,
                );
                bbox.Width
            }).unwrap_or(40.0);
            let label_w = (measured_w.ceil() as i32 + px(12)).clamp(px(36), max_label_w) as f32;
            // 左/右：侧边标签（Left 球右、Right 球左，朝屏幕内侧）；Top：球下方保持当前；Bottom：球上方朝内侧
            let (bx, by, bw, bh) = label_rect_for(dock.edge, cx, cy, label_w, w, h);
            let emerge = 1.0 - label_a;
            let lx = match dock.edge {
                Edge::Left | Edge::Right => bx - emerge * 3.0,
                Edge::Top | Edge::Bottom => bx,
            };
            let ly = match dock.edge {
                Edge::Left | Edge::Right => by,
                Edge::Top => by - emerge * 5.0,
                Edge::Bottom => by + emerge * 3.0,
            };
            labels.push(LabelJob {
                lx: lx.round(),
                ly: ly.round(),
                lw: bw,
                lh: bh,
                text: name,
                alpha: label_a,
            });
        }
    }

    // 绘制玻璃胶囊标签（圆角抗锯齿 + 渐变底 + 白/中性细边 + 抗锯齿文字带省略号裁剪）
    for job in &labels {
        let path = round_rect_path(job.lx, job.ly, job.lw, job.lh, job.lh / 2.0);
        if path.is_null() {
            continue;
        }
        let (lt, lb, border_col) = if dark {
            (argb(226, 48, 56, 75), argb(222, 28, 33, 46), with_alpha(argb(255, 255, 255, 255), 0.42 * job.alpha))
        } else {
            (argb(236, 255, 255, 255), argb(236, 236, 242, 252), argb((80.0 * job.alpha).round() as u8, 70, 80, 96))
        };
        let bg = gp_vgrad(job.lx, job.ly, job.lw, job.lh, with_alpha(lt, job.alpha), with_alpha(lb, job.alpha));
        if !bg.is_null() {
            GdipFillPath(graphics, bg, path);
            GdipDeleteBrush(bg);
        }
        let bp = gp_pen(border_col, 1.0);
        if !bp.is_null() {
            GdipDrawPath(graphics, bp, path);
            GdipDeletePen(bp);
        }
        GdipDeletePath(path);

        let text_br = gp_solid(with_alpha(text_argb, job.alpha));
        if !text_br.is_null() {
            let layout = RectF { X: job.lx + 4.0, Y: job.ly - 0.5, Width: job.lw - 8.0, Height: job.lh };
            let wide: Vec<u16> = job.text.encode_utf16().collect();
            GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAlias);
            let _ = with_label_font(surface.mem, |font, fmt| unsafe {
                GdipDrawString(
                    graphics, wide.as_ptr(), wide.len() as i32, font,
                    &layout, fmt, text_br as *const GpBrush,
                );
            });
            GdipDeleteBrush(text_br);
        }
    }

    GdipDeleteGraphics(graphics);
    // 直接保留 GDI+ 合成后的预乘 alpha（不再用几何形状重写像素 alpha，图标边缘抗锯齿与阴影完整保留）
    surface.edge_anchor(dock.edge);
    if dock.open || dock.from_drag {
        surface.fill_alpha_one();
    }
    surface.commit(dock.hwnd, x, y);
    surface.drop();
}
// ---------------------------------------------------------------- 展开 / 收起

unsafe fn refresh_devices(dock: &mut Dock) {
    let view = peers::view();
    dock.devices = view
        .peers
        .into_iter()
        .filter(|p| peers::online(p))
        .take(8)
        .collect();
    if dock.hover >= 0 && dock.hover as usize >= dock.devices.len() {
        dock.hover = -1;
    }
}

/// 只把窗口摆到指定几何（一次到位），动画期间不再动窗口
unsafe fn place_window(dock: &Dock, expanded: bool) {
    let (x, y, w, h) = geom(dock.edge, expanded);
    SetWindowPos(dock.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
}

unsafe fn expand(dock: &mut Dock, from_drag: bool) {
    dock.from_drag = from_drag;
    set_click_through(dock.hwnd, false);
    KillTimer(dock.hwnd, TIMER_IDLE_CHECK);
    refresh_devices(dock);
    let now = std::time::Instant::now();
    if !dock.open {
        dock.open = true;
        dock.anim_t0 = now;
        dock.last_tick = now;
        place_window(dock, true);
        ShowWindow(dock.hwnd, SW_SHOWNOACTIVATE);
    } else {
        // 已开着又触发：不重置弹簧位置、不重置锚点，直接保持目标为展开
        dock.anim_t0 = now - std::time::Duration::from_millis(400);
        dock.last_tick = now;
    }
    if from_drag {
        KillTimer(dock.hwnd, TIMER_HIDE);
    } else {
        let (_, _, ew, eh) = geom(dock.edge, true);
        let mid = clamp_anchor(dock.edge, along_mid(dock.edge, ew, eh), dock.devices.len(), ew, eh);
        dock.anchor = mid;
        dock.anchor_target = mid;
        SetTimer(dock.hwnd, TIMER_HIDE, 6000, None);
    }
    SetTimer(dock.hwnd, TIMER_ANIM, 10, None);
    paint(dock);
}

unsafe fn collapse(dock: &mut Dock) {
    dock.hover = -1;
    dock.from_drag = false;
    dock.ole_inside = false;
    dock.drag_has_files = false;
    dock.pre_opened = false;
    dock.leave_t0 = None;
    dock.away_since = None;
    dock.hover_cand = -1;
    dock.hover_cand_since = None;
    dock.samples.clear();
    KillTimer(dock.hwnd, TIMER_HIDE);
    // 收起动画一启动就 100% 鼠标穿透：视觉上顺滑收回，物理点击绝不落到圆球窗口上
    set_click_through(dock.hwnd, true);
    if !dock.open {
        return; // 已经在收起了
    }
    dock.open = false;
    // 修掉 anchor 在收起时不更新导致 settled 永远为 false 的卡死：收起目标锚点直接对齐当前锚点
    dock.anchor_target = dock.anchor;
    dock.anim_t0 = std::time::Instant::now();
    dock.last_tick = dock.anim_t0;
    SetTimer(dock.hwnd, TIMER_ANIM, 10, None);
}


unsafe fn finish_idle(dock: &mut Dock) {
    KillTimer(dock.hwnd, TIMER_ANIM);
    KillTimer(dock.hwnd, TIMER_HIDE);
    KillTimer(dock.hwnd, TIMER_IDLE_CHECK);
    dock.hover = -1;
    dock.from_drag = false;
    dock.ole_inside = false;
    dock.drag_has_files = false;
    dock.pre_opened = false;
    dock.leave_t0 = None;
    dock.away_since = None;
    dock.hover_cand = -1;
    dock.hover_cand_since = None;
    dock.samples.clear();
    for s in dock.springs.iter_mut() {
        s.x = 0.0;
        s.v = 0.0;
    }
    dock.label_a = [0.0; 8];
    if dock.sim_mock {
        dock.sim_mock = false;
        refresh_devices(dock);
    }
    dock.anchor_target = dock.anchor;
    place_window(dock, false);
    set_click_through(dock.hwnd, true);
    paint(dock);
    ShowWindow(dock.hwnd, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE);
}

unsafe fn step(dock: &mut Dock) {
    let now = std::time::Instant::now();
    // 用真实流逝时间积分（最多追 120ms），再细分为 <=4ms 的子步，绝不"僵住后瞬移"
    let dt_real = (now - dock.last_tick).as_secs_f32().clamp(0.0005, 0.12);
    dock.last_tick = now;
    let since = now.duration_since(dock.anim_t0).as_secs_f32();

    // 收敛弹簧：展开接近临界阻尼（过冲 <2%，不来回弹跳）；收起顺滑退回边缘（不瞬消）
    let (k, c) = if dock.open { (340.0, 29.0) } else { (380.0, 30.0) };
    let target = if dock.open { 1.0 } else { 0.0 };
    let shown = if dock.devices.is_empty() { 1 } else { dock.devices.len().min(8) };
    let substeps = ((dt_real / 0.004) as usize).max(1).min(32);
    let h = dt_real / substeps as f32;
    let mut since_t = since - dt_real;
    for _ in 0..substeps {
        since_t += h;
        for i in 0..8 {
            let delay = if dock.open && i < shown { i as f32 * 0.012 } else { 0.0 };
            let goal = if since_t >= delay { target } else { 0.0 };
            let s = &mut dock.springs[i];
            // 辛欧拉积分：先更新速度再更新位置
            let acc = k * (goal - s.x) - c * s.v;
            s.v += acc * h;
            s.x += s.v * h;
        }
    }
    let label_rate = 1.0 - (-16.0 * dt_real).exp();
    for i in 0..8 {
        let goal_a = if dock.open && dock.hover == i as i32 { 1.0 } else { 0.0 };
        let a = &mut dock.label_a[i];
        *a += (goal_a - *a) * label_rate;
        if (goal_a - *a).abs() < 0.01 {
            *a = goal_a;
        }
    }
    if dock.open {
        let diff = dock.anchor_target - dock.anchor;
        if diff.abs() > 0.4 {
            dock.anchor += diff * (1.0 - (-14.0 * dt_real).exp());
        } else {
            dock.anchor = dock.anchor_target;
        }
    }
    let mut settled = (dock.anchor_target - dock.anchor).abs() <= 0.5;
    for i in 0..shown {
        let goal = if dock.open { 1.0 } else { 0.0 };
        let s = &dock.springs[i];
        if (goal - s.x).abs() >= 0.0025 || s.v.abs() >= 0.05 {
            settled = false;
        }
    }
    for i in 0..8 {
        let goal_a = if dock.open && dock.hover == i as i32 { 1.0 } else { 0.0 };
        if (goal_a - dock.label_a[i]).abs() > 0.005 {
            settled = false;
        }
    }
    if settled || (!dock.open && since as f32 * 1000.0 >= COLLAPSE_HARD_TIMEOUT_MS as f32) {
        if dock.open {
            for i in 0..shown {
                dock.springs[i].x = 1.0;
                dock.springs[i].v = 0.0;
            }
            for i in 0..8 {
                dock.label_a[i] = if i < shown && dock.hover == i as i32 { 1.0 } else { 0.0 };
            }
            KillTimer(dock.hwnd, TIMER_ANIM);
            paint(dock);
        } else {
            finish_idle(dock);
        }
    } else {
        paint(dock);
    }
}
// ---------------------------------------------------------------- IDropTarget

#[repr(C)]
struct DropVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    drag_enter:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> i32,
    drag_over: unsafe extern "system" fn(*mut c_void, u32, POINTL, *mut u32) -> i32,
    drag_leave: unsafe extern "system" fn(*mut c_void) -> i32,
    drop: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> i32,
}

unsafe extern "system" fn drop_qi(ptr: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    if out.is_null() || iid.is_null() {
        return -2147467261; // E_POINTER
    }
    let iid = *iid;
    let same = |a: &GUID, b: &GUID| {
        a.data1 == b.data1
            && a.data2 == b.data2
            && a.data3 == b.data3
            && a.data4 == b.data4
    };
    if same(&iid, &IID_IUNKNOWN) || same(&iid, &IID_IDROP_TARGET) {
        dock_ref(ptr).refs.fetch_add(1, Ordering::Relaxed);
        *out = ptr;
        0
    } else {
        *out = std::ptr::null_mut();
        -2147467262 // E_NOINTERFACE
    }
}

unsafe extern "system" fn drop_add_ref(ptr: *mut c_void) -> u32 {
    dock_ref(ptr).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn drop_release(ptr: *mut c_void) -> u32 {
    dock_ref(ptr).refs.fetch_sub(1, Ordering::Release) - 1
}

/// 进入边缘时的锚点与展开（必须在 expand 之前设好 anchor，首帧就在鼠标位置画出，不闪中点）
unsafe fn enter_at(dock: &mut Dock, sx: i32, sy: i32) {
    refresh_devices(dock);
    let was_open = dock.open;
    // 沿边长度在待机/展开两种几何下相同（geom 只改垂直于边缘的厚度），直接用当前矩形算即可
    let (wx, wy, w, h) = win_rect(dock);
    let raw = if dock.edge.vertical() { (sy - wy) as f32 } else { (sx - wx) as f32 };
    let tgt = clamp_anchor(dock.edge, raw, dock.devices.len(), w, h);
    dock.anchor_target = tgt;
    if !was_open {
        dock.anchor = tgt;
    }
    expand(dock, true);
    if !was_open {
        crate::tray::log_line(&format!("[球] 边缘拖入展开 raw={:.0} -> anchor={:.0}（沿边范围限制在带宽内）", raw, dock.anchor));
    }
}

/// 采样 + 速度方向估计 + 锚点预推 + 目标高亮预测 + 取消红线（sim 与真实 OLE 共用同一核心）
unsafe fn apply_drag_prediction(dock: &mut Dock, sx: i32, sy: i32, now: std::time::Instant) -> bool {
    let (wx, wy, w, h) = win_rect(dock);
    while let Some(front) = dock.samples.front() {
        if now.saturating_duration_since(front.0).as_millis() > 120 {
            dock.samples.pop_front();
        } else {
            break;
        }
    }
    let push_ok = dock.samples.back().map(|(t, _, _)| now.saturating_duration_since(*t).as_millis() >= 2).unwrap_or(true);
    if push_ok {
        dock.samples.push_back((now, sx as f32, sy as f32));
        while dock.samples.len() > 32 {
            dock.samples.pop_front();
        }
    }
    let (vx, vy) = estimate_velocity(&dock.samples, now);
    let mut changed = false;

    if dock.open {
        let raw_now = if dock.edge.vertical() { (sy - wy) as f32 } else { (sx - wx) as f32 };
        let v_along = along_velocity(dock.edge, vx, vy);
        let raw_pred = raw_now + (v_along * T_ANCHOR_PRED_MS / 1000.0).clamp(-D_PRED_MAX, D_PRED_MAX);
        if (raw_pred - dock.anchor_target).abs() > ANCHOR_DEADZONE {
            let tgt = clamp_anchor(dock.edge, raw_pred, dock.devices.len(), w, h);
            if (tgt - dock.anchor_target).abs() > 0.5 {
                dock.anchor_target = tgt;
                changed = true;
            }
        }

        let mon = monitor_rect();
        let wb = work_area().3;
        let (ppx, ppy) = predict_drop_point(sx as f32, sy as f32, vx, vy, T_TARGET_PRED_MS, dock.edge, mon, wb);
        let direct = hit_test(dock, sx - wx, sy - wy, w, h);
        let pred_hit = nearest_ball_within(dock, ppx - wx as f32, ppy - wy as f32, w, h, SNAP_RADIUS_PX);
        let (nh, nc, ns) = decide_hover(dock.hover, dock.hover_cand, dock.hover_cand_since, direct, pred_hit, now);
        if nh != dock.hover {
            changed = true;
        }
        dock.hover = nh;
        dock.hover_cand = nc;
        dock.hover_cand_since = ns;

        if !dock.sim_mock {
            let d_edge = edge_distance(dock.edge, sx as f32, sy as f32, mon, wb);
            let v_perp = toward_velocity(dock.edge, vx, vy);
            // 只在投放保护区（>210px 以外）内累计背离时长：球与侧边标签区域内清零，杜绝移向标签被误收
            if d_edge <= EXPANDED_ZONE_PX || v_perp > -V_BACK_CANCEL {
                dock.away_since = None;
            } else if dock.away_since.is_none() {
                dock.away_since = Some(now);
            }
            let away_ms = dock.away_since.map(|t| now.saturating_duration_since(t).as_millis() as u64).unwrap_or(0);
            if cancel_redline(dock.edge, d_edge, away_ms) {
                crate::tray::log_line(&format!(
                    "[球] 触发取消红线：d_edge={d_edge:.0}px，v_perp={v_perp:.0}px/s，背离持续={away_ms}ms，收起不发送"
                ));
                collapse(dock);
                paint(dock);
                return true;
            }
        }
    }

    if changed {
        dock.last_tick = now;
        SetTimer(dock.hwnd, TIMER_ANIM, 10, None);
        paint(dock);
    }
    changed
}

/// 拖动过程中的沿边与目标预测更新（OLE DragOver 与自检 SIM_OVER 均走这里）
unsafe fn move_drag_at(dock: &mut Dock, sx: i32, sy: i32) {
    apply_drag_prediction(dock, sx, sy, std::time::Instant::now());
}

unsafe extern "system" fn drop_enter(
    ptr: *mut c_void,
    data: *mut c_void,
    _keys: u32,
    pt: POINTL,
    effect: *mut u32,
) -> i32 {
    let dock = dock_ref(ptr);
    let has_files = hdrop_count(data) > 0;
    dock.drag_has_files = has_files;
    if !has_files {
        // 非文件拖拽（如选中文字/非文件对象）：明确拒绝且不抢占落点
        if !effect.is_null() {
            *effect = DROPEFFECT_NONE;
        }
        dock.ole_inside = false;
        if dock.pre_opened {
            collapse(dock);
        }
        return 0;
    }
    if !effect.is_null() {
        *effect = DROPEFFECT_COPY;
    }
    crate::discovery::request_nudge(crate::discovery::Nudge::Float);
    dock.sim_mock = false;
    dock.ole_inside = true;
    dock.pre_opened = false;
    dock.leave_t0 = None;
    dock.away_since = None;
    enter_at(dock, pt.x, pt.y);
    move_drag_at(dock, pt.x, pt.y);
    0
}

unsafe extern "system" fn drop_over(
    ptr: *mut c_void,
    _keys: u32,
    pt: POINTL,
    effect: *mut u32,
) -> i32 {
    let dock = dock_ref(ptr);
    if !dock.drag_has_files {
        if !effect.is_null() {
            *effect = DROPEFFECT_NONE;
        }
        return 0;
    }
    if !effect.is_null() {
        *effect = DROPEFFECT_COPY;
    }
    dock.ole_inside = true;
    dock.leave_t0 = None;
    move_drag_at(dock, pt.x, pt.y);
    0
}

unsafe extern "system" fn drop_leave(ptr: *mut c_void) -> i32 {
    let dock = dock_ref(ptr);
    dock.ole_inside = false;
    if dock.open {
        // 宽限 220ms 内保持窗口展开（不立即收起），甩出窗口稍往回拉或短暂过冲仍可由 OLE 原生投递 Drop
        dock.leave_t0 = Some(std::time::Instant::now());
        SetTimer(dock.hwnd, TIMER_ANIM, 10, None);
    }
    0
}

unsafe extern "system" fn drop_drop(
    ptr: *mut c_void,
    data: *mut c_void,
    _keys: u32,
    pt: POINTL,
    effect: *mut u32,
) -> i32 {
    let dock = dock_ref(ptr);
    // 已取消收起中、或自检模拟态：绝不发送，并明确告知 OLE 未接收（防止源文件被当作移动删除）
    if !dock.open || dock.sim_mock || !dock.drag_has_files {
        if !effect.is_null() {
            *effect = DROPEFFECT_NONE;
        }
        if dock.sim_mock {
            collapse(dock);
        }
        return 0;
    }
    if !effect.is_null() {
        *effect = DROPEFFECT_NONE;
    }
    let now = std::time::Instant::now();
    while let Some(front) = dock.samples.front() {
        if now.saturating_duration_since(front.0).as_millis() > 120 {
            dock.samples.pop_front();
        } else {
            break;
        }
    }
    dock.samples.push_back((now, pt.x as f32, pt.y as f32));
    let (vx, vy) = estimate_velocity(&dock.samples, now);
    let (wx, wy, w, h) = win_rect(dock);
    let mon = monitor_rect();
    let wb = work_area().3;
    let d_edge = edge_distance(dock.edge, pt.x as f32, pt.y as f32, mon, wb);
    let away_ms = dock.away_since.map(|t| now.saturating_duration_since(t).as_millis() as u64).unwrap_or(0);

    let (ppx, ppy) = predict_drop_point(pt.x as f32, pt.y as f32, vx, vy, T_RELEASE_PRED_MS, dock.edge, mon, wb);
    let hit = if cancel_redline(dock.edge, d_edge, away_ms) {
        -1
    } else {
        nearest_ball_within(dock, ppx - wx as f32, ppy - wy as f32, w, h, SNAP_RADIUS_PX)
    };
    let files = hdrop_paths(data);
    let dist_info = if hit >= 0 {
        let (cx, cy) = ball_pos(dock, hit as usize, w, h);
        let dx = (ppx - wx as f32) - cx;
        let dy = (ppy - wy as f32) - cy;
        format!("预测点距球心 {:.1}px", (dx * dx + dy * dy).sqrt())
    } else {
        "超出 60px 吸附范围或触发取消红线".to_string()
    };
    collapse(dock);
    if hit < 0 || files.is_empty() {
        crate::tray::log_line(&format!(
            "[球] 松手未发送：{dist_info}，松手点=({},{})，预测落点=({ppx:.0},{ppy:.0})",
            pt.x, pt.y
        ));
        return 0;
    }
    let Some(peer) = dock.devices.get(hit as usize).cloned() else {
        return 0;
    };
    if !effect.is_null() {
        *effect = DROPEFFECT_COPY;
    }
    crate::tray::log_line(&format!(
        "[球] 松手预测吸附到 {}（{dist_info}，松手点=({},{}) 预测落点=({ppx:.0},{ppy:.0})），发送 {} 个文件",
        peer.name, pt.x, pt.y, files.len()
    ));
    let name = crate::tray::device_name();
    std::thread::spawn(move || match crate::dispatch::send_to(peer, files, name) {
        Ok(_) => {}
        Err(e) => crate::tray::alert("发送失败", &e),
    });
    0
}

// ---------------------------------------------------------------- 边缘 OLE 接收盘显隐与收起看门狗（不做未触边鼠标猜测预弹出）

fn exstyle_with_click_through(cur: isize, transparent: bool) -> isize {
    const WS_EX_TRANSPARENT: isize = 0x0000_0020;
    if transparent {
        cur | WS_EX_TRANSPARENT
    } else {
        cur & !WS_EX_TRANSPARENT
    }
}

unsafe fn set_click_through(hwnd: HWND, transparent: bool) {
    const GWL_EXSTYLE: i32 = -20;
    let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let next = exstyle_with_click_through(cur, transparent);
    if next != cur {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
    }
}

unsafe fn tick_prediction(host_hwnd: HWND) {
    let now = std::time::Instant::now();
    if PREDICT_INTERVAL_MS.swap(25, Ordering::Relaxed) != 25 {
        SetTimer(host_hwnd, TIMER_PREDICT, 25, None);
    }
    let list = DOCKS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let lbtn_down = (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0;
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);

    for &addr in &list {
        let dock = &mut *(addr as *mut Dock);
        if dock.sim_mock {
            continue;
        }
        if !dock.open {
            let all_zero = dock.springs.iter().all(|s| s.x.abs() < 0.003);
            if !all_zero {
                // 收起动画途中：强制鼠标穿透，最多 600ms 硬性收尾隐藏，绝不卡在大展开矩形
                set_click_through(dock.hwnd, true);
                if now.saturating_duration_since(dock.anim_t0).as_millis() >= COLLAPSE_HARD_TIMEOUT_MS {
                    finish_idle(dock);
                }
                continue;
            }
            if lbtn_down {
                // 仅左键按住期间显示 112px OLE 接收盘：左键按下瞬间窗口处于隐藏态，点击与抬起都由下层应用捕获；
                // 是否展开完全交给 OLE drop_enter 的 CF_HDROP 校验，普通左键点击/驻留/框选永不展开。
                if windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock.hwnd) == 0 {
                    place_window(dock, false);
                    set_click_through(dock.hwnd, false);
                    paint(dock);
                    ShowWindow(dock.hwnd, SW_SHOWNOACTIVATE);
                    paint(dock);
                }
            } else if windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock.hwnd) != 0 {
                finish_idle(dock);
            }
            continue;
        }

        // dock.open == true：真实 OLE 文件拖入展开（from_drag=true）或托盘双击手动展开
        set_click_through(dock.hwnd, false);
        if windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock.hwnd) == 0 {
            ShowWindow(dock.hwnd, SW_SHOWNOACTIVATE);
        }
        if !dock.from_drag {
            continue; // 手动唤起由 TIMER_HIDE 6 秒自动收起
        }
        if dock.ole_inside {
            apply_drag_prediction(dock, pt.x, pt.y, now);
            if !lbtn_down && dock.leave_t0.is_none() {
                dock.leave_t0 = Some(now);
            }
        } else if dock.leave_t0.is_none() {
            dock.leave_t0 = Some(now);
        }
        if let Some(t0) = dock.leave_t0 {
            if now.saturating_duration_since(t0).as_millis() as u64 >= T_LEAVE_GRACE_MS {
                collapse(dock);
            }
        }
    }
}
static DROP_VTBL: DropVtbl = DropVtbl {
    query_interface: drop_qi,
    add_ref: drop_add_ref,
    release: drop_release,
    drag_enter: drop_enter,
    drag_over: drop_over,
    drag_leave: drop_leave,
    drop: drop_drop,
};

// ---------------------------------------------------------------- IDataObject 取文件

const E_POINTER: i32 = -2147467261;

type GetDataFn = unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> i32;

unsafe fn get_hdrop(data: *mut c_void) -> Option<STGMEDIUM> {
    if data.is_null() {
        return None;
    }
    let vtbl = *(data as *mut *const *const c_void);
    let get_data: GetDataFn = std::mem::transmute(*vtbl.add(3));
    let fmt = FORMATETC {
        cfFormat: CF_HDROP,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL as u32,
    };
    let mut medium: STGMEDIUM = std::mem::zeroed();
    let hr = get_data(data, &fmt, &mut medium);
    if hr < 0 {
        return None;
    }
    Some(medium)
}

unsafe fn hdrop_count(data: *mut c_void) -> u32 {
    match get_hdrop(data) {
        Some(mut medium) => {
            let handle = medium.u.hGlobal;
            let count = DragQueryFileW(handle as _, u32::MAX, std::ptr::null_mut(), 0);
            ReleaseStgMedium(&mut medium);
            count
        }
        None => 0,
    }
}

unsafe fn hdrop_paths(data: *mut c_void) -> Vec<std::path::PathBuf> {
    let Some(mut medium) = get_hdrop(data) else {
        return Vec::new();
    };
    let handle = medium.u.hGlobal;
    let count = DragQueryFileW(handle as _, u32::MAX, std::ptr::null_mut(), 0);
    let mut out = Vec::new();
    for i in 0..count {
        let len = DragQueryFileW(handle as _, i, std::ptr::null_mut(), 0);
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u16; len as usize + 1];
        let written = DragQueryFileW(handle as _, i, buf.as_mut_ptr(), buf.len() as u32);
        if written > 0 {
            out.push(std::path::PathBuf::from(String::from_utf16_lossy(
                &buf[..written as usize],
            )));
        }
    }
    ReleaseStgMedium(&mut medium);
    out
}

// ---------------------------------------------------------------- 窗口过程

unsafe extern "system" fn dock_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut c_void;
    match msg {
        // 待机接收盘及预测态穿透下层鼠标；OLE 拖放跨进程 WindowFromPoint 只看窗口可见/非 WS_EX_TRANSPARENT/alpha>=1，
        // 不看 HTTRANSPARENT（本机跨进程探针实测验证）。
        windows_sys::Win32::UI::WindowsAndMessaging::WM_NCHITTEST => {
            if !ptr.is_null() {
                let dock = dock_ref(ptr);
                // 待机窄条，以及预测提前弹出但尚未被 OLE 确认为文件拖放时，普通鼠标事件 100% 穿透下层
                if !dock.open || (dock.pre_opened && !dock.ole_inside) {
                    return windows_sys::Win32::UI::WindowsAndMessaging::HTTRANSPARENT as LRESULT;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ANIM => {
            if !ptr.is_null() {
                step(dock_ref(ptr));
            }
            0
        }
        windows_sys::Win32::UI::WindowsAndMessaging::WM_TIMER => {
            if wparam == TIMER_PREDICT {
                tick_prediction(hwnd);
            } else if wparam == TIMER_ANIM && !ptr.is_null() {
                step(dock_ref(ptr));
            } else if wparam == TIMER_HIDE && !ptr.is_null() {
                collapse(dock_ref(ptr));
            } else if wparam == TIMER_IDLE_CHECK && !ptr.is_null() {
                let dock = dock_ref(ptr);
                if !dock.open {
                    KillTimer(dock.hwnd, TIMER_IDLE_CHECK);
                    place_window(dock, false);
                    paint(dock);
                }
            }
            0
        }
        WM_BALLS_SIM_ENTER => {
            if !ptr.is_null() {
                let dock = dock_ref(ptr);
                let sx = (lparam & 0xFFFF) as i32;
                let sy = ((lparam >> 16) & 0xFFFF) as i32;
                dock.sim_mock = false;
                enter_at(dock, sx, sy);
                dock.ole_inside = true;
                dock.pre_opened = false;
                dock.drag_has_files = true;
                dock.leave_t0 = None;
                // 自检专用：wparam 传 1..=8 时用内存模拟设备补足展示；OLE 正常拖放不会走这里
                let want = wparam.min(8) as usize;
                if want > dock.devices.len() {
                    seed_sim_devices(dock, want);
                    dock.sim_mock = true;
                    let (wx, wy, w, h) = win_rect(dock);
                    let raw = if dock.edge.vertical() { (sy - wy) as f32 } else { (sx - wx) as f32 };
                    let a = clamp_anchor(dock.edge, raw, dock.devices.len(), w, h);
                    dock.anchor = a;
                    dock.anchor_target = a;
                    paint(dock);
                }
            }
            0
        }
        WM_BALLS_SIM_OVER => {
            if !ptr.is_null() {
                let sx = (lparam & 0xFFFF) as i32;
                let sy = ((lparam >> 16) & 0xFFFF) as i32;
                move_drag_at(dock_ref(ptr), sx, sy);
            }
            0
        }
        WM_BALLS_SIM_LEAVE => {
            if !ptr.is_null() {
                let dock = dock_ref(ptr);
                collapse(dock);
                // 自检模式下同步清光标位置（测试用的虚拟光标不在真实鼠标处，直接测试无鼠标遮挡路径）
                if !dock.open {
                    KillTimer(dock.hwnd, TIMER_ANIM);
                    KillTimer(dock.hwnd, TIMER_IDLE_CHECK);
                    for s in dock.springs.iter_mut() { s.x = 0.0; s.v = 0.0; }
                    dock.label_a = [0.0; 8];
                    dock.hover = -1;
                    dock.ole_inside = false;
                    dock.drag_has_files = false;
                    dock.pre_opened = false;
                    dock.leave_t0 = None;
                    dock.away_since = None;
                    dock.hover_cand = -1;
                    dock.hover_cand_since = None;
                    dock.samples.clear();
                    dock.sim_mock = false;
                    refresh_devices(dock);
                    place_window(dock, false);
                    paint(dock);
                }
            }
            0
        }
        WM_BALLS_SIM_IDLE => {
            if ptr.is_null() {
                return 0;
            }
            let dock = dock_ref(ptr);
            let rect_is_idle = |hwnd: HWND| {
                let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if GetWindowRect(hwnd, &mut r) == 0 {
                    return false;
                }
                // 待机窄条沿法向厚度 ≤28px（横向窄条是 1920×28，纵向窄条是 28×1080）
                let w = r.right - r.left;
                let h = r.bottom - r.top;
                w.min(h) <= px(IDLE_STRIP)
            };
            if wparam == 2 {
                // 复现曾导致永久卡死的“收起瞬间 anchor 与 anchor_target 偏差大且弹簧未归零”场景
                // 全程保持窗口隐藏（place_window 仅 SetWindowPos 改尺寸，不 SW_SHOW），测完必须回到 28px 且隐藏
                dock.sim_mock = true;
                dock.open = true;
                dock.from_drag = true;
                place_window(dock, true);
                let mut big_r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
                let _ = GetWindowRect(dock.hwnd, &mut big_r);
                let was_expanded_size = (big_r.right - big_r.left).max(big_r.bottom - big_r.top) > px(IDLE_STRIP) + 20;
                dock.anchor = 300.0;
                dock.anchor_target = 520.0;
                for s in dock.springs.iter_mut() { s.x = 0.6; s.v = 0.2; }
                collapse(dock);
                let during_passthrough = (GetWindowLongPtrW(dock.hwnd, -20) & 0x20) != 0;
                dock.anim_t0 = std::time::Instant::now() - std::time::Duration::from_millis(700);
                dock.last_tick = std::time::Instant::now() - std::time::Duration::from_millis(50);
                step(dock);
                let hidden_after = windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock.hwnd) == 0;
                let ok = !dock.open && hidden_after && rect_is_idle(dock.hwnd) && during_passthrough && was_expanded_size;
                dock.sim_mock = true;
                finish_idle(dock);
                dock.sim_mock = false;
                return if ok { 1 } else { 0 };
            }
            finish_idle(dock);
            let hidden = windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock.hwnd) == 0;
            let r_ok = rect_is_idle(dock.hwnd);
            if hidden && r_ok { 11 } else { 0 }
        }
        WM_BALLS_SIM_CATCH => {
            if ptr.is_null() {
                return 0;
            }
            let dock = dock_ref(ptr);
            if wparam == 1 {
                // 复刻 tick_prediction 中左键按下时的接收盘显示步骤；sim_mock=true 避免自检期间被定时器自动收起
                finish_idle(dock);
                dock.sim_mock = true;
                place_window(dock, false);
                set_click_through(dock.hwnd, false);
                paint_catch_strip(dock);
                ShowWindow(dock.hwnd, SW_SHOWNOACTIVATE);
                let ex = GetWindowLongPtrW(dock.hwnd, -20);
                let vis = windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock.hwnd) != 0;
                return if vis && (ex & 0x20) == 0 { 1 } else { 0 };
            }
            finish_idle(dock);
            let ex = GetWindowLongPtrW(dock.hwnd, -20);
            let vis = windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(dock.hwnd) != 0;
            if !vis && !dock.sim_mock && (ex & 0x20) != 0 { 1 } else { 0 }
        }
        WM_BALLS_SIM_PREDICT => {
            if ptr.is_null() {
                return 0;
            }
            let dock = dock_ref(ptr);
            if wparam == 2 {
                // 场景2：复现真实误杀轨迹（球行 -> 标签带 133~190px 高速来回）并验证真实 !sim_mock 取消红线不误收；
                // 随后验证真正拉回离边 >300px 时取消红线仍会收起。全程只调 apply_drag_prediction，不经 OLE、不发文件。
                dock.sim_mock = true;
                dock.open = true;
                dock.from_drag = true;
                dock.ole_inside = true;
                dock.pre_opened = false;
                dock.drag_has_files = true;
                let (_, _, ew, eh) = geom(dock.edge, true);
                place_window(dock, true);
                refresh_devices(dock);
                if dock.devices.len() < 4 {
                    seed_sim_devices(dock, 4);
                }
                let a_mid = along_mid(dock.edge, ew, eh);
                let anchor = clamp_anchor(dock.edge, a_mid, 4, ew, eh);
                dock.anchor = anchor;
                dock.anchor_target = anchor;
                dock.samples.clear();
                dock.hover = -1;
                dock.away_since = None;
                for s in dock.springs.iter_mut() { s.x = 1.0; s.v = 0.0; }
                let (wx, wy, _, _) = win_rect(dock);
                let (b2x, b2y) = ball_rest_center(dock.edge, 2, 4, ew, eh, anchor);
                let s_screen = if dock.edge.vertical() { (wy + b2y.round() as i32) } else { (wx + b2x.round() as i32) };
                let mon = monitor_rect();
                let wb = work_area().3;
                // 打开真实取消红线分支（纯内存函数计算，没有 OLE drop_drop 调用链，不可能发送文件）
                dock.sim_mock = false;
                let mut label_kept_open = true;
                let mut last_t = std::time::Instant::now();
                let total_a = 30usize;
                for k in 0..total_a {
                    let ahead_ms = ((total_a - 1 - k) as u64) * 12;
                    let tk = last_t - std::time::Duration::from_millis(ahead_ms);
                    let d_target = if k < 10 {
                        42.0 + (k as f32) * 14.3 // 120ms 内从球行 42px 冲到标签带 171px（约 1190px/s 背离边缘）
                    } else if k % 4 == 0 {
                        133.0
                    } else if k % 4 == 2 {
                        190.0
                    } else {
                        162.0 // 其余拍在 162px，标签带内来回摆，摆速 >4000px/s 的旧判据必触发
                    };
                    let (sx, sy) = match dock.edge {
                        Edge::Left => (mon.0 + d_target.round() as i32, s_screen),
                        Edge::Right => (mon.2 - d_target.round() as i32, s_screen),
                        Edge::Top => (s_screen, mon.1 + d_target.round() as i32),
                        Edge::Bottom => (s_screen, wb - d_target.round() as i32),
                    };
                    apply_drag_prediction(dock, sx, sy, tk);
                    if !dock.open || !dock.drag_has_files {
                        label_kept_open = false;
                    }
                }
                // Part B：从标签带继续拉回桌面深处（离边 162px -> 330px，超过 300px 红线），应当触发取消收起
                for k in 0..12usize {
                    let ahead_ms = ((11 - k) as u64) * 12;
                    let tk = last_t - std::time::Duration::from_millis(ahead_ms);
                    let d_t = 162.0 + (k as f32) * 15.3;
                    let (sx, sy) = match dock.edge {
                        Edge::Left => (mon.0 + d_t.round() as i32, s_screen),
                        Edge::Right => (mon.2 - d_t.round() as i32, s_screen),
                        Edge::Top => (s_screen, mon.1 + d_t.round() as i32),
                        Edge::Bottom => (s_screen, wb - d_t.round() as i32),
                    };
                    apply_drag_prediction(dock, sx, sy, tk);
                    if !dock.open {
                        break;
                    }
                }
                let far_retreat_collapsed = !dock.open;
                crate::tray::log_line(&format!(
                    "[自检] SIM_PREDICT_LABEL edge={:?} label_kept_open={} far_retreat_collapsed={}（期望都 true）",
                    dock.edge, label_kept_open, far_retreat_collapsed
                ));
                // 复原到干净待机窄条与真实设备列表
                dock.sim_mock = true;
                dock.ole_inside = false;
                dock.drag_has_files = false;
                finish_idle(dock);
                dock.sim_mock = false;
                refresh_devices(dock);
                paint(dock);
                return (label_kept_open as LRESULT) * 10 + (far_retreat_collapsed as LRESULT);
            }
            // 准备 4 台模拟设备并固定锚点（绝不真发文件）
            dock.sim_mock = true;
            dock.open = true;
            dock.from_drag = true;
            dock.ole_inside = true;
            dock.pre_opened = false;
            dock.drag_has_files = true;
            let (_, _, ew, eh) = geom(dock.edge, true);
            place_window(dock, true);
            ShowWindow(dock.hwnd, SW_SHOWNOACTIVATE);
            refresh_devices(dock);
            if dock.devices.len() < 4 {
                seed_sim_devices(dock, 4);
            }
            dock.sim_mock = true;
            let a_mid = along_mid(dock.edge, ew, eh);
            let anchor = clamp_anchor(dock.edge, a_mid, 4, ew, eh);
            dock.anchor = anchor;
            dock.anchor_target = anchor;
            dock.samples.clear();
            dock.hover = -1;
            dock.hover_cand = -1;
            dock.hover_cand_since = None;
            dock.away_since = None;
            for s in dock.springs.iter_mut() { s.x = 1.0; s.v = 0.0; }

            let (wx, wy, w, h) = win_rect(dock);
            // 球 2 的静止球心（局部）
            let (b2x, b2y) = ball_rest_center(dock.edge, 2, 4, w, h, anchor);
            let perp_ball = if dock.edge.vertical() { b2x } else { b2y };
            let s_ball2 = if dock.edge.vertical() { b2y } else { b2x };
            // 光标在靠屏幕内侧 78px 处朝边缘/球行快速甩动（远离所有球 60px 圈），模拟速度前推使预测落点落到球 2
            let inward_sign = match dock.edge {
                Edge::Left | Edge::Top => 1.0f32,
                Edge::Right | Edge::Bottom => -1.0f32,
            };
            let steps = 20usize;
            let dt_ms = 12u64;
            let t_last = std::time::Instant::now();
            let mut last_local = (0.0f32, 0.0f32);
            for k in 0..steps {
                // 距离最末采样还差 (steps-1-k)*12ms，保证所有样本时间戳 <= now
                let ahead_ms = ((steps - 1 - k) as u64) * dt_ms;
                let tk = t_last - std::time::Duration::from_millis(ahead_ms);
                // 末点光标距球行 66px（仍在所有球 60px 圈外，raw60=-1）；法向每步 20px/12ms（1667px/s）朝球行甩动，
                // 60ms 预测前推 100px，使预测落点从 k=15 起连续进入球2 的 60px 圈、到 k=19 累计 48ms >= 40ms 防抖阈值
                let perp_k = perp_ball + inward_sign * (66.0 + ((steps - 1 - k) as f32) * 20.0);
                let along_k = s_ball2 - 6.0;
                let (lx, ly) = if dock.edge.vertical() { (perp_k, along_k) } else { (along_k, perp_k) };
                last_local = (lx, ly);
                apply_drag_prediction(dock, wx + lx.round() as i32, wy + ly.round() as i32, tk);
            }
            let raw_hit28 = hit_test(dock, last_local.0.round() as i32, last_local.1.round() as i32, w, h);
            let raw_snap60 = nearest_ball_within(dock, last_local.0, last_local.1, w, h, SNAP_RADIUS_PX);
            crate::tray::log_line(&format!(
                "[自检] SIM_PREDICT edge={:?} final_hover={} 光标局部=({:.0},{:.0}) raw28={} raw60={}（目标应为球2，raw60应为-1）",
                dock.edge, dock.hover, last_local.0, last_local.1, raw_hit28, raw_snap60
            ));
            dock.last_tick = t_last;
            SetTimer(dock.hwnd, TIMER_ANIM, 10, None);
            paint(dock);
            return dock.hover as LRESULT;
        }
        WM_BALLS_REFRESH => {
            if !ptr.is_null() {
                let dock = dock_ref(ptr);
                if dock.open {
                    refresh_devices(dock);
                    dock.last_tick = std::time::Instant::now();
                    SetTimer(dock.hwnd, TIMER_ANIM, 10, None);
                    paint(dock);
                }
            }
            0
        }
        WM_BALLS_REPAINT => {
            if !ptr.is_null() {
                clear_icon_cache();
                paint(dock_ref(ptr));
            }
            0
        }
        WM_BALLS_RELAYOUT => {
            if !ptr.is_null() {
                let dock = dock_ref(ptr);
                let (_, _, ew, eh) = geom(dock.edge, dock.open);
                let a = clamp_anchor(dock.edge, dock.anchor, dock.devices.len(), ew, eh);
                dock.anchor = a;
                dock.anchor_target = a;
                place_window(dock, dock.open || !dock.springs.iter().all(|s| s.x.abs() < 0.003));
                paint(dock);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
/// 自检专用：内存里构造不同设备类型的示例设备用于核对多设备排布与标签（绝不落盘、绝不作为真实发送目标）
fn seed_sim_devices(dock: &mut Dock, want: usize) {
    let samples = [
        ("Mate 60 Pro", "phone"),
        ("MatePad Pro", "tablet"),
        ("MateBook X Pro", "pc"),
        ("MacBook Air", "mac"),
        ("iPhone 15 Pro", "phone"),
        ("客厅平板", "tablet"),
        ("书房台式机", "pc"),
        ("备用手机", "phone"),
    ];
    let target = want.min(8);
    while dock.devices.len() < target {
        let i = dock.devices.len();
        let (name, kind) = samples[i % samples.len()];
        dock.devices.push(PeerInfo {
            id: format!("sim-ball-{i}"),
            name: name.to_string(),
            host: format!("192.0.2.{}", 10 + i),
            port: 1,
            kind: kind.to_string(),
            seen: std::time::Instant::now(),
            gap: std::time::Duration::from_secs(1),
            accepts: true,
        });
    }
    dock.hover = -1;
}

unsafe fn create_dock(edge: Edge) -> Option<*mut Dock> {
    let class = wide("HiShareBalls");
    let now = std::time::Instant::now();
    let (_, _, cw, ch) = geom(edge, false);
    let mid_anchor = along_mid(edge, cw, ch);
    let dock = Box::into_raw(Box::new(Dock {
        vtbl: &DROP_VTBL,
        refs: AtomicU32::new(1),
        hwnd: std::ptr::null_mut(),
        edge,
        devices: Vec::new(),
        hover: -1,
        from_drag: false,
        open: false,
        springs: [Spring { x: 0.0, v: 0.0 }; 8],
        label_a: [0.0; 8],
        sim_mock: false,
        anim_t0: now,
        last_tick: now,
        anchor: mid_anchor,
        anchor_target: mid_anchor,
        samples: std::collections::VecDeque::new(),
        ole_inside: false,
        drag_has_files: false,
        pre_opened: false,
        pre_t0: now,
        leave_t0: None,
        away_since: None,
        hover_cand: -1,
        hover_cand_since: None,
    }));

    let (x, y, w, h) = geom(edge, false);
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        class.as_ptr(),
        std::ptr::null(),
        WS_POPUP,
        x,
        y,
        w,
        h,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        GetModuleHandleW(std::ptr::null()),
        std::ptr::null(),
    );
    if hwnd.is_null() {
        drop(Box::from_raw(dock));
        return None;
    }
    (*dock).hwnd = hwnd;
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, dock as isize);
    set_click_through(hwnd, true);
    paint(&mut *dock);
    ShowWindow(hwnd, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE);

    let hr = RegisterDragDrop(hwnd, dock as *mut c_void);
    if hr < 0 {
        crate::tray::log_line(&format!("[球] RegisterDragDrop 失败 hr={hr:#x}（{edge:?}）"));
    }
    Some(dock)
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 安装四条边的感应条（程序启动时调用一次）
pub fn install() {
    if ENABLED.swap(1, Ordering::SeqCst) == 1 {
        return;
    }
    unsafe {
        // 拖放需要 OLE
        OleInitialize(std::ptr::null());
        #[link(name = "winmm")]
        extern "system" {
            fn timeBeginPeriod(period: u32) -> u32;
        }
        timeBeginPeriod(1);
        let class = wide("HiShareBalls");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(dock_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(std::ptr::null()),
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let mut list = DOCKS.lock().unwrap_or_else(|e| e.into_inner());
        for edge in Edge::all() {
            if let Some(dock) = create_dock(edge) {
                list.push(dock as usize);
            }
        }
        // 启动全局速度预测协调定时器（挂在第一条 Dock 窗口上，空闲 25ms 单次采样左键状态，开销极低）
        if let Some(&first) = list.first() {
            SetTimer((*(first as *mut Dock)).hwnd, TIMER_PREDICT, 25, None);
        }
        crate::tray::log_line(&format!("[球] 已安装 {} 条边缘感应条", list.len()));
        // 调试用：HISHARE_BALLS_OPEN=1 时启动就直接展开，方便截图核对视觉效果
        if std::env::var_os("HISHARE_BALLS_OPEN").is_some() {
            for &addr in list.iter() {
                let dock = &mut *(addr as *mut Dock);
                expand(dock, false);
                KillTimer(dock.hwnd, TIMER_HIDE);
            }
        }
    }
    start_watch();
}

/// 手动展开（冷启动 / 双击托盘 / 重复启动唤起）：展开离当前光标最近的那条边（不再写死右边缘），
/// 沿边锚点对齐光标位置；6 秒无拖放自动收起并严格缩回统一的 28px 待机窄条。
pub fn toggle() {
    let (cx, cy) = crate::float::cursor();
    let (wl, wt, wr, wb) = work_area();
    let dists = [
        (Edge::Left, (cx - wl).abs()),
        (Edge::Right, (wr - cx).abs()),
        (Edge::Top, (cy - wt).abs()),
        (Edge::Bottom, (wb - cy).abs()),
    ];
    let mut best_edge = Edge::Left;
    let mut best_d = i32::MAX;
    for (e, d) in dists {
        if d < best_d {
            best_d = d;
            best_edge = e;
        }
    }
    unsafe {
        let list = DOCKS.lock().map(|l| l.clone()).unwrap_or_default();
        for addr in list {
            let dock = &mut *(addr as *mut Dock);
            if dock.edge != best_edge {
                continue;
            }
            let (ex, ey, ew, eh) = geom(dock.edge, true);
            let raw = if dock.edge.vertical() { (cy - ey) as f32 } else { (cx - ex) as f32 };
            let n = dock.devices.len().max(1);
            let a = clamp_anchor(dock.edge, raw, n, ew, eh);
            dock.anchor = a;
            dock.anchor_target = a;
            expand(dock, false);
        }
    }
}

/// 设备列表变了：发消息回 UI 线程重画（不跨线程直接改 Dock）
pub fn refresh() {
    unsafe {
        let list = DOCKS.lock().map(|l| l.clone()).unwrap_or_default();
        for addr in list {
            PostMessageW((*(addr as *mut Dock)).hwnd, WM_BALLS_REFRESH, 0, 0);
        }
    }
}

fn start_watch() {
    std::thread::spawn(|| {
        let mut since = peers::revision();
        loop {
            let next = peers::wait_change(since, std::time::Duration::from_millis(500));
            if next != since {
                since = next;
                refresh();
            }
        }
    });
}

/// 系统主题切换后重画
pub fn repaint() {
    unsafe {
        crate::ui::theme::refresh();
        let list = DOCKS.lock().map(|l| l.clone()).unwrap_or_default();
        for addr in list {
            PostMessageW((*(addr as *mut Dock)).hwnd, WM_BALLS_REPAINT, 0, 0);
        }
    }
}

/// 让感应条跟着分辨率/DPI 变化重新贴边
pub fn relayout() {
    unsafe {
        let list = DOCKS.lock().map(|l| l.clone()).unwrap_or_default();
        for addr in list {
            PostMessageW((*(addr as *mut Dock)).hwnd, WM_BALLS_RELAYOUT, 0, 0);
        }
    }
}
#[allow(dead_code)]
fn unused_e_pointer() -> i32 {
    E_POINTER
}

#[allow(dead_code)]
fn unused_destroy(hwnd: HWND) {
    unsafe { DestroyWindow(hwnd) };
}

#[allow(dead_code)]
fn unused_message_loop() {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod anchor_tests {
    use super::*;

    fn make_devices(cnt: usize) -> Vec<PeerInfo> {
        let now = std::time::Instant::now();
        (0..cnt)
            .map(|i| PeerInfo {
                id: format!("t{i}"),
                name: format!("设备{i}"),
                host: "192.0.2.1".into(),
                port: 1,
                kind: "phone".into(),
                seen: now,
                gap: std::time::Duration::from_secs(1),
                accepts: true,
            })
            .collect()
    }

    fn make_test_dock(edge: Edge, cnt: usize, hover: i32, anchor: f32) -> Dock {
        let now = std::time::Instant::now();
        Dock {
            vtbl: &DROP_VTBL,
            refs: AtomicU32::new(1),
            hwnd: std::ptr::null_mut(),
            edge,
            devices: make_devices(cnt),
            hover,
            from_drag: true,
            open: true,
            springs: [Spring { x: 1.0, v: 0.0 }; 8],
            label_a: [1.0; 8],
            sim_mock: true,
            anim_t0: now,
            last_tick: now,
            anchor,
            anchor_target: anchor,
            samples: std::collections::VecDeque::new(),
            ole_inside: true,
            drag_has_files: true,
            pre_opened: false,
            pre_t0: now,
            leave_t0: None,
            away_since: None,
            hover_cand: -1,
            hover_cand_since: None,
        }
    }

    #[test]
    fn anchor_clamps_within_band_and_step() {
        let near_top = clamp_anchor(Edge::Right, 0.0, 1, 136, 1032);
        assert!(near_top >= 1032.0 * ANCHOR_BAND_LO, "near_top={near_top}");
        assert!((near_top - 1032.0 * ANCHOR_BAND_LO).abs() < 0.01, "贴顶应停在带下边界 144.48，实际 {near_top}");
        let mid_in = clamp_anchor(Edge::Right, 310.0, 1, 136, 1032);
        assert_eq!(mid_in, 320.0, "310 应取整到 320，实际 {mid_in}");
        let near_bottom = clamp_anchor(Edge::Right, 2000.0, 1, 136, 1032);
        assert!(near_bottom <= 1032.0 * ANCHOR_BAND_HI, "near_bottom={near_bottom}");
        assert!(near_top < 200.0 && near_bottom > 850.0);
    }

    #[test]
    fn anchor_many_devices_stays_inside_screen() {
        for &cnt in &[4usize, 6, 8] {
            for &raw in &[-500.0, 0.0, 200.0, 520.0, 900.0, 1500.0] {
                let v = clamp_anchor(Edge::Right, raw, cnt, 136, 1032);
                let n = cnt.min(8) as f32;
                let step = (BALL + GAP) as f32;
                let half_ext = (n - 1.0) * step / 2.0 + BALL as f32 / 2.0 + 10.0;
                assert!(v - half_ext >= 0.0, "cnt={cnt} raw={raw} v={v} half_ext={half_ext} 上端越界");
                assert!(v + half_ext <= 1032.0, "cnt={cnt} raw={raw} v={v} half_ext={half_ext} 下端越界");
            }
        }
    }

    #[test]
    fn anchor_horizontal_edge_uses_x() {
        let v = clamp_anchor(Edge::Bottom, 600.0, 2, 1920, 136);
        assert_eq!(v, 600.0);
        let left = clamp_anchor(Edge::Bottom, 30.0, 2, 1920, 136);
        assert!(left >= 1920.0 * ANCHOR_BAND_LO);
        let right = clamp_anchor(Edge::Bottom, 1919.0, 2, 1920, 136);
        assert!(right <= 1920.0 * ANCHOR_BAND_HI);
        assert!(right < 1700.0);
    }

    #[test]
    fn idle_strips_uniform_catch_width_and_bottom_above_taskbar() {
        assert!(IDLE_STRIP >= 96, "待机接收盘宽度应保持 >=96px 以支持提前出现，当前 IDLE_STRIP={IDLE_STRIP}");
        let (_, _, _, wb) = work_area();
        for edge in Edge::all() {
            let (x, y, w, h) = geom(edge, false);
            if edge.vertical() {
                assert_eq!(w, IDLE_STRIP, "{edge:?} idle width != IDLE_STRIP");
            } else {
                assert_eq!(h, IDLE_STRIP, "{edge:?} idle height != IDLE_STRIP");
            }
            if edge == Edge::Bottom {
                assert_eq!(y + h, wb, "Bottom idle strip must sit on desktop bottom (above taskbar)");
            }
            let (ex, ey, ew, eh) = geom(edge, true);
            if edge.vertical() {
                assert_eq!(ey, y, "{edge:?} along-edge origin y must not change on expand");
                assert_eq!(ew, EXPANDED_SIDE_W, "{edge:?} expanded width must fit side label");
            } else {
                assert_eq!(ex, x, "{edge:?} along-edge origin x must not change on expand");
            }
            assert!(ew >= w && eh >= h);
        }
    }

    #[test]
    fn layout_multi_device_no_overlap_and_nearest_hit() {
        for edge in Edge::all() {
            let (_, _, ew, eh) = geom(edge, true);
            let step = (BALL + GAP) as f32;
            for &cnt in &[1usize, 2, 4, 6, 8] {
                let anchor = clamp_anchor(edge, along_mid(edge, ew, eh), cnt, ew, eh);
                let dock = make_test_dock(edge, cnt, -1, anchor);
                let centers: Vec<(f32, f32)> = (0..cnt).map(|i| ball_pos(&dock, i, ew, eh)).collect();
                for i in 0..cnt {
                    let (cx, cy) = centers[i];
                    assert!(cx >= BALL as f32 / 2.0 && cx <= ew as f32 - BALL as f32 / 2.0, "{edge:?} i={i} cx={cx}");
                    assert!(cy >= BALL as f32 / 2.0 && cy <= eh as f32 - BALL as f32 / 2.0, "{edge:?} i={i} cy={cy}");
                    assert_eq!(hit_test(&dock, cx.round() as i32, cy.round() as i32, ew, eh), i as i32);
                    if i + 1 < cnt {
                        let (nx, ny) = centers[i + 1];
                        let dist = ((nx - cx).powi(2) + (ny - cy).powi(2)).sqrt();
                        assert!((dist - step).abs() < 0.01, "{edge:?} pitch {dist} != {step}");
                    }
                }
                if cnt >= 2 {
                    let mx = (centers[0].0 + centers[1].0) / 2.0;
                    let my = (centers[0].1 + centers[1].1) / 2.0;
                    assert_eq!(hit_test(&dock, mx.round() as i32, my.round() as i32, ew, eh), -1, "28px hover circle keeps seam");
                    let snap = nearest_ball_within(&dock, mx, my, ew, eh, SNAP_RADIUS_PX);
                    assert!(snap == 0 || snap == 1, "60px predictive snap must cover midpoint seam, got {snap}");
                }
            }
        }
    }

    #[test]
    fn label_positions_side_top_bottom_and_no_squeeze() {
        let r = BALL as f32 / 2.0;
        let step = (BALL + GAP) as f32;
        for edge in Edge::all() {
            let (_, _, ew, eh) = geom(edge, true);
            let cnt = 4usize;
            let anchor = clamp_anchor(edge, 520.0, cnt, ew, eh);
            // 任意悬停球下，所有球心位置完全一致（间距恒 60，下方挤出已撤除）
            let base_centers: Vec<(f32, f32)> = {
                let d0 = make_test_dock(edge, cnt, -1, anchor);
                (0..cnt).map(|i| ball_pos(&d0, i, ew, eh)).collect()
            };
            for h_idx in 0..cnt {
                let dock = make_test_dock(edge, cnt, h_idx as i32, anchor);
                for i in 0..cnt {
                    let p = ball_pos(&dock, i, ew, eh);
                    assert!((p.0 - base_centers[i].0).abs() < 0.001 && (p.1 - base_centers[i].1).abs() < 0.001,
                        "{edge:?} hover={h_idx} moved ball {i} (squeeze not removed)");
                    if i + 1 < cnt {
                        let (nx, ny) = base_centers[i + 1];
                        let dist = ((nx - p.0).powi(2) + (ny - p.1).powi(2)).sqrt();
                        assert!((dist - step).abs() < 0.01, "{edge:?} pitch {dist} != 60 when hover={h_idx}");
                    }
                }
                for &lw in &[36.0f32, 80.0, 124.0] {
                    let (cx, cy) = base_centers[h_idx];
                    let (lx, ly, bw, bh) = label_rect_for(edge, cx, cy, lw, ew, eh);
                    assert!(lx >= 3.9 && lx + bw <= ew as f32 - 3.9, "{edge:?} label x out: lx={lx} bw={bw} ew={ew}");
                    assert!(ly >= 3.9 && ly + bh <= eh as f32 - 3.9, "{edge:?} label y out: ly={ly} bh={bh} eh={eh}");
                    // 所有球共享同一垂直（横边）或水平（竖边）中心线，因此对中心线的区间净距即可证明不与任何球重叠
                    match edge {
                        Edge::Left => {
                            assert!(lx >= cx + r + px(LABEL_SIDE_GAP) as f32 - 0.1, "Left label must be on right side: lx={lx}");
                            assert!((ly + bh / 2.0 - cy).abs() < 0.6, "Left label vertically centered: ly={ly} cy={cy}");
                        }
                        Edge::Right => {
                            assert!(lx + bw <= cx - r - px(LABEL_SIDE_GAP) as f32 + 0.1, "Right label must be on left side: lx_end={}", lx + bw);
                            assert!((ly + bh / 2.0 - cy).abs() < 0.6, "Right label vertically centered");
                        }
                        Edge::Top => {
                            assert!(ly >= cy + r + px(LABEL_TOP_GAP) as f32 - 0.1, "Top label must be below ball (keep current)");
                        }
                        Edge::Bottom => {
                            assert!(ly + bh <= cy - r - px(LABEL_TOP_GAP) as f32 + 0.1, "Bottom label must be above ball: ly_end={} ball_top={}", ly + bh, cy - r);
                            assert!(eh as f32 - (cy + r) >= 16.0, "Bottom ball must stay well above taskbar: ball_bottom={} eh={}", cy + r, eh);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn velocity_regression_and_noise_gate() {
        let now = std::time::Instant::now();
        let mut s = std::collections::VecDeque::new();
        for (dt_ms, x) in [(50u64, 0.0f32), (30, 20.0), (10, 40.0)] {
            s.push_back((now - std::time::Duration::from_millis(dt_ms), x, 100.0));
        }
        let (vx, vy) = estimate_velocity(&s, now);
        assert!((vx - 1000.0).abs() < 30.0, "vx={vx} expected ~1000");
        assert!(vy.abs() < 1.0, "vy={vy}");
        // 低于 V_NOISE(40px/s) 的微动视为静止
        let mut slow = std::collections::VecDeque::new();
        for (dt_ms, x) in [(50u64, 0.0f32), (30, 0.4), (10, 0.8)] {
            slow.push_back((now - std::time::Duration::from_millis(dt_ms), x, 0.0));
        }
        assert_eq!(estimate_velocity(&slow, now), (0.0, 0.0));
    }

    #[test]
    fn predict_drop_point_clamps_and_bounds() {
        let mon = (0, 0, 1920, 1080);
        let (px, py) = predict_drop_point(40.0, 500.0, -2000.0, 2000.0, 60.0, Edge::Left, mon, 1032);
        assert_eq!(px, 0.0, "must clamp to physical left screen edge");
        assert!((py - 560.0).abs() < 0.01, "along shift must clamp to 60px, got py={py}");
        // 底边预测点不能穿进任务栏
        let (_bx, by) = predict_drop_point(500.0, 1020.0, 0.0, 1000.0, 100.0, Edge::Bottom, mon, 1032);
        assert_eq!(by, 1032.0);
    }

    #[test]
    fn click_through_exstyle_preserves_other_bits() {
        let base: isize = WS_EX_LAYERED as isize | WS_EX_TOPMOST as isize | 0x0008_0080;
        let ct = exstyle_with_click_through(base, true);
        assert_eq!(ct & 0x20, 0x20, "穿透时必须带 WS_EX_TRANSPARENT");
        assert_eq!(ct & !0x20, base, "除 WS_EX_TRANSPARENT 外其余扩展样式一位不能变");
        assert_eq!(exstyle_with_click_through(ct, false), base, "恢复后必须精确还原原样式");
    }

    #[test]
    fn release_snap_60px_rule_and_unpopped_guard() {
        let edge = Edge::Left;
        let (_, _, ew, eh) = geom(edge, true);
        let anchor = clamp_anchor(edge, 520.0, 4, ew, eh);
        let mut dock = make_test_dock(edge, 4, -1, anchor);
        let (cx1, cy1) = ball_pos(&dock, 1, ew, eh);
        assert_eq!(nearest_ball_within(&dock, cx1 + 50.0, cy1, ew, eh, SNAP_RADIUS_PX), 1);
        assert_eq!(nearest_ball_within(&dock, cx1 + 59.0, cy1, ew, eh, SNAP_RADIUS_PX), 1);
        assert_eq!(nearest_ball_within(&dock, cx1 + 65.0, cy1, ew, eh, SNAP_RADIUS_PX), -1);
        dock.springs[1].x = 0.1;
        assert_ne!(nearest_ball_within(&dock, cx1, cy1, ew, eh, SNAP_RADIUS_PX), 1, "unpopped ball cannot be target");
    }

    #[test]
    fn predictive_release_recovers_early_flick_miss() {
        // 模拟快速甩向球 1 时提前 50ms 松手：松手点距球心 sqrt(50^2+40^2)=64px > 60px（直接判会丢发），
        // 但按当前速度前推 50ms 后恰好落回球心附近 <=60px -> 吸附到正确球 1。
        let edge = Edge::Left;
        let (_, _, ew, eh) = geom(edge, true);
        let anchor = clamp_anchor(edge, 520.0, 4, ew, eh);
        let dock = make_test_dock(edge, 4, -1, anchor);
        let (cx1, cy1) = ball_pos(&dock, 1, ew, eh);
        let (wx, wy) = match geom(edge, true) {
            (x, y, _, _) => (x, y),
        };
        let sx = wx as f32 + cx1 - 50.0;
        let sy = wy as f32 + cy1 + 40.0;
        let d_to_b1 = ((sx - wx as f32 - cx1).powi(2) + (sy - wy as f32 - cy1).powi(2)).sqrt();
        assert!(d_to_b1 > SNAP_RADIUS_PX, "early release point must still be outside ball 1's 60px circle");
        let raw_hit = nearest_ball_within(&dock, sx - wx as f32, sy - wy as f32, ew, eh, SNAP_RADIUS_PX);
        assert_eq!(raw_hit, 2, "without velocity direction, raw nearest-snap picks wrong neighbor ball 2");
        let (ppx, ppy) = predict_drop_point(sx, sy, 1000.0, -800.0, T_RELEASE_PRED_MS, edge, (0, 0, 1920, 1080), 1032);
        let pred_hit = nearest_ball_within(&dock, ppx - wx as f32, ppy - wy as f32, ew, eh, SNAP_RADIUS_PX);
        assert_eq!(pred_hit, 1, "velocity-predicted release must recover target ball 1");
    }

    #[test]
    fn decide_hover_sticky_and_direct() {
        let t0 = std::time::Instant::now();
        assert_eq!(decide_hover(-1, -1, None, 2, 1, t0), (2, -1, None));
        // 初次亮起：40ms 后生效
        let (h1, c1, s1) = decide_hover(-1, -1, None, -1, 1, t0);
        assert_eq!((h1, c1), (-1, 1));
        assert_eq!(decide_hover(h1, c1, s1, -1, 1, t0 + std::time::Duration::from_millis(39)).0, -1);
        let (h2, _, _) = decide_hover(h1, c1, s1, -1, 1, t0 + std::time::Duration::from_millis(40));
        assert_eq!(h2, 1);
        // 切换已锁定目标：70ms 防抖
        let (ha, ca, sa) = decide_hover(1, -1, None, -1, 2, t0);
        assert_eq!((ha, ca), (1, 2));
        assert_eq!(decide_hover(ha, ca, sa, -1, 2, t0 + std::time::Duration::from_millis(60)).0, 1);
        assert_eq!(decide_hover(ha, ca, sa, -1, 2, t0 + std::time::Duration::from_millis(70)).0, 2);
        // 候选抖动重置计时：不会误切到中途闪过的 2
        let (hb, cb, sb) = decide_hover(1, -1, None, -1, 3, t0 + std::time::Duration::from_millis(30));
        assert_eq!((hb, cb), (1, 3));
        assert_eq!(decide_hover(hb, cb, sb, -1, 3, t0 + std::time::Duration::from_millis(75)).0, 1);
        // 离开预测区域清空高亮
        assert_eq!(decide_hover(1, -1, None, -1, -1, t0), (-1, -1, None));
    }

    #[test]
    fn cancel_redline_guard_thresholds() {
        // 保护区（<=210px，含侧边标签 74~198px）内无论速度/持续多久都绝不取消
        assert!(!cancel_redline(Edge::Left, 133.0, 9999));
        assert!(!cancel_redline(Edge::Left, 190.0, 9999));
        assert!(!cancel_redline(Edge::Top, 80.0, 9999));
        assert!(!cancel_redline(Edge::Bottom, 80.0, 9999));
        assert!(!cancel_redline(Edge::Right, 210.0, 9999));
        // 走出保护区后：持续背离 >=250ms 取消；离边 >300px 直接取消
        assert!(!cancel_redline(Edge::Left, 220.0, 249));
        assert!(cancel_redline(Edge::Left, 220.0, 250));
        assert!(cancel_redline(Edge::Top, 301.0, 0));
        assert!(!cancel_redline(Edge::Bottom, 299.0, 0));
    }
}