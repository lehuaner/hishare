#![cfg(windows)]

use crate::ui::text::wide;
use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type GpStatus = i32;
type GpGraphics = *mut c_void;
type GpPen = *mut c_void;

#[repr(C)]
struct StartupInput {
    version: u32,
    callback: *mut c_void,
    suppress_bg: i32,
    suppress_codecs: i32,
}

type FnStartup =
    unsafe extern "system" fn(*mut usize, *const StartupInput, *mut c_void) -> GpStatus;
type FnFromHdc = unsafe extern "system" fn(HDC, *mut GpGraphics) -> GpStatus;
type FnDeleteGraphics = unsafe extern "system" fn(GpGraphics) -> GpStatus;
type FnSetSmoothing = unsafe extern "system" fn(GpGraphics, i32) -> GpStatus;
type FnCreatePen = unsafe extern "system" fn(u32, f32, i32, *mut GpPen) -> GpStatus;
type FnDeletePen = unsafe extern "system" fn(GpPen) -> GpStatus;
type FnSetCap = unsafe extern "system" fn(GpPen, i32) -> GpStatus;
type FnDrawArc =
    unsafe extern "system" fn(GpGraphics, GpPen, f32, f32, f32, f32, f32, f32) -> GpStatus;

type FnFromFile = unsafe extern "system" fn(*const u16, *mut GpGraphics) -> GpStatus;
type FnGetDim = unsafe extern "system" fn(GpGraphics, *mut u32) -> GpStatus;
type FnDispose = unsafe extern "system" fn(GpGraphics) -> GpStatus;
type FnSetInterp = unsafe extern "system" fn(GpGraphics, i32) -> GpStatus;
// SDK gdiplusflat.h 权威签名（14 参数）：graphics, image, dstx, dsty, dstw, dsth, srcx, srcy, srcw, srch, srcUnit, imageAttributes, callback, callbackData
// 注意 C++ 包装类默认省略末尾 callback/callbackData，但扁平导出函数必须全部传入（传 NULL），否则 GDI+ 会调用栈垃圾指针崩溃
type FnDrawRectI = unsafe extern "system" fn(
    GpGraphics,
    GpGraphics,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    *const c_void,
    *mut c_void,
    *mut c_void,
) -> GpStatus;

struct Api {
    from_hdc: FnFromHdc,
    delete_graphics: FnDeleteGraphics,
    set_smoothing: FnSetSmoothing,
    create_pen: FnCreatePen,
    delete_pen: FnDeletePen,
    set_start_cap: FnSetCap,
    set_end_cap: FnSetCap,
    draw_arc: FnDrawArc,
    from_file: FnFromFile,
    get_width: FnGetDim,
    get_height: FnGetDim,
    dispose_image: FnDispose,
    set_interp: FnSetInterp,
    set_pixel_offset: FnSetInterp,
    draw_rect_rect_i: FnDrawRectI,
}

const SMOOTHING_ANTIALIAS: i32 = 4;
const LINE_CAP_ROUND: i32 = 2;
const UNIT_PIXEL: i32 = 2;

fn ansi(s: &str) -> Vec<u8> {
    s.bytes().chain(std::iter::once(0)).collect()
}

fn api() -> Option<&'static Api> {
    static CELL: OnceLock<Option<Api>> = OnceLock::new();
    CELL.get_or_init(|| unsafe { load() }).as_ref()
}

unsafe fn load() -> Option<Api> {
    let lib = LoadLibraryW(wide("gdiplus.dll").as_ptr());
    if lib.is_null() {
        return None;
    }
    let sym = |name: &str| GetProcAddress(lib, ansi(name).as_ptr());

    let startup: FnStartup = std::mem::transmute(sym("GdiplusStartup")?);
    let from_hdc: FnFromHdc = std::mem::transmute(sym("GdipCreateFromHDC")?);
    let delete_graphics: FnDeleteGraphics = std::mem::transmute(sym("GdipDeleteGraphics")?);
    let set_smoothing: FnSetSmoothing = std::mem::transmute(sym("GdipSetSmoothingMode")?);
    let create_pen: FnCreatePen = std::mem::transmute(sym("GdipCreatePen1")?);
    let delete_pen: FnDeletePen = std::mem::transmute(sym("GdipDeletePen")?);
    let set_start_cap: FnSetCap = std::mem::transmute(sym("GdipSetPenStartCap")?);
    let set_end_cap: FnSetCap = std::mem::transmute(sym("GdipSetPenEndCap")?);
    let draw_arc: FnDrawArc = std::mem::transmute(sym("GdipDrawArc")?);
    let from_file: FnFromFile = std::mem::transmute(sym("GdipCreateBitmapFromFile")?);
    let get_width: FnGetDim = std::mem::transmute(sym("GdipGetImageWidth")?);
    let get_height: FnGetDim = std::mem::transmute(sym("GdipGetImageHeight")?);
    let dispose_image: FnDispose = std::mem::transmute(sym("GdipDisposeImage")?);
    let set_interp: FnSetInterp = std::mem::transmute(sym("GdipSetInterpolationMode")?);
    let set_pixel_offset: FnSetInterp = std::mem::transmute(sym("GdipSetPixelOffsetMode")?);
    let draw_rect_rect_i: FnDrawRectI = std::mem::transmute(sym("GdipDrawImageRectRectI")?);

    let input = StartupInput {
        version: 1,
        callback: std::ptr::null_mut(),
        suppress_bg: 0,
        suppress_codecs: 0,
    };
    let mut token: usize = 0;
    if startup(&mut token, &input, std::ptr::null_mut()) != 0 {
        return None;
    }

    Some(Api {
        from_hdc,
        delete_graphics,
        set_smoothing,
        create_pen,
        delete_pen,
        set_start_cap,
        set_end_cap,
        draw_arc,
        from_file,
        get_width,
        get_height,
        dispose_image,
        set_interp,
        set_pixel_offset,
        draw_rect_rect_i,
    })
}

pub fn colorref_to_argb(c: u32) -> u32 {
    let r = c & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = (c >> 16) & 0xFF;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

#[allow(clippy::too_many_arguments)]
pub fn draw_arc_aa(
    hdc: HDC,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    start_deg: f32,
    sweep_deg: f32,
    width: i32,
    argb: u32,
) -> bool {
    let Some(a) = api() else { return false };
    unsafe {
        let mut g: GpGraphics = std::ptr::null_mut();
        if (a.from_hdc)(hdc, &mut g) != 0 {
            return false;
        }
        (a.set_smoothing)(g, SMOOTHING_ANTIALIAS);

        let mut pen: GpPen = std::ptr::null_mut();
        let ok = (a.create_pen)(argb, width as f32, UNIT_PIXEL, &mut pen) == 0;
        if ok {
            (a.set_start_cap)(pen, LINE_CAP_ROUND);
            (a.set_end_cap)(pen, LINE_CAP_ROUND);
            (a.draw_arc)(
                g,
                pen,
                x as f32,
                y as f32,
                w as f32,
                h as f32,
                start_deg,
                sweep_deg,
            );
            (a.delete_pen)(pen);
        }
        (a.delete_graphics)(g);
        ok
    }
}

/// 进程内直接用 GDI+ 解码常见本地图片（jpg/png/bmp/gif/tif），中心裁成正方形后缩放到 out_px×out_px。
/// 返回不透明预乘 BGRA（在纯白底上合成后强制 alpha=255，与 AlphaBlend AC_SRC_ALPHA 完全兼容）。
/// 用于替代 Shell 偶发返回蓝色“16:9”占位块的情况；不支持的格式（如 HEIC/WebP）返回 None 交由 Shell 处理。
pub fn decode_square_bgra(path_wide: &[u16], out_px: i32) -> Option<Vec<u8>> {
    if out_px <= 0 || path_wide.is_empty() {
        return None;
    }
    let a = api()?;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    const INTERP_HIGH_BICUBIC: i32 = 7; // InterpolationModeHighQualityBicubic
    const PIXEL_OFFSET_HIGH: i32 = 2; // PixelOffsetModeHighQuality
    const UNIT_PIXEL: i32 = 2;

    unsafe {
        let mut img: GpGraphics = std::ptr::null_mut();
        if (a.from_file)(path_wide.as_ptr(), &mut img) != 0 || img.is_null() {
            return None;
        }
        let mut iw: u32 = 0;
        let mut ih: u32 = 0;
        let ok_dim = (a.get_width)(img, &mut iw) == 0 && (a.get_height)(img, &mut ih) == 0;
        if !ok_dim || iw == 0 || ih == 0 {
            (a.dispose_image)(img);
            return None;
        }
        let side = iw.min(ih) as i32;
        let sx = ((iw as i32 - side) / 2).max(0);
        let sy = ((ih as i32 - side) / 2).max(0);

        // 目标自顶向下 32bpp DIB
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = out_px;
        bmi.bmiHeader.biHeight = -out_px;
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
        if hbm.is_null() || bits.is_null() {
            if !hbm.is_null() {
                let _ = DeleteObject(hbm);
            }
            (a.dispose_image)(img);
            return None;
        }
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            let _ = DeleteObject(hbm);
            (a.dispose_image)(img);
            return None;
        }
        let old = SelectObject(dc, hbm);
        // 先把 DIB 内存填成不透明白底，再用 GDI+ 在上方覆盖中心裁剪后的图片（透明 PNG 底色干净，alpha 恒为 255）
        let nbytes = (out_px * out_px * 4) as usize;
        let raw_bits = bits as *mut u8;
        for i in 0..(out_px * out_px) as usize {
            *raw_bits.add(i * 4) = 255;
            *raw_bits.add(i * 4 + 1) = 255;
            *raw_bits.add(i * 4 + 2) = 255;
            *raw_bits.add(i * 4 + 3) = 255;
        }
        let mut g: GpGraphics = std::ptr::null_mut();
        let mut drawn = false;
        if (a.from_hdc)(dc, &mut g) == 0 && !g.is_null() {
            (a.set_interp)(g, INTERP_HIGH_BICUBIC);
            (a.set_pixel_offset)(g, PIXEL_OFFSET_HIGH);
            drawn = (a.draw_rect_rect_i)(
                g,
                img,
                0,
                0,
                out_px,
                out_px,
                sx,
                sy,
                side,
                side,
                UNIT_PIXEL,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0;
            (a.delete_graphics)(g);
        }
        (a.dispose_image)(img);
        SelectObject(dc, old);
        DeleteDC(dc);
        if !drawn {
            let _ = DeleteObject(hbm);
            return None;
        }
        let mut bgra = std::slice::from_raw_parts(raw_bits, nbytes).to_vec();
        let _ = DeleteObject(hbm);
        // 先拷像素再删句柄；强制 alpha=255，保证预乘一致性
        for i in 0..(out_px * out_px) as usize {
            bgra[i * 4 + 3] = 255;
        }
        Some(bgra)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_square_bgra_decodes_bmp_center_crop() {
        // 构造一张 4×2 纯红 BMP（宽是高的 2 倍，中心方裁后应得到左右不裁上下铺满的正方形）
        let w = 4u32;
        let h = 2u32;
        let row_stride = (w * 3 + 3) & !3;
        let pixel_bytes = row_stride * h;
        let file_size = 54 + pixel_bytes;
        let mut bmp = Vec::with_capacity(file_size as usize);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&file_size.to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(w as i32).to_le_bytes());
        bmp.extend_from_slice(&(h as i32).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        for _ in 0..(w * h) {
            bmp.extend_from_slice(&[0, 0, 255]); // BGR = 红
        }
        while (bmp.len() as u32 - 54) % row_stride != 0 {
            bmp.push(0);
        }
        let path = std::env::temp_dir().join("hishare_gp_decode_test.bmp");
        std::fs::write(&path, &bmp).unwrap();
        let wpath = wide(path.to_str().unwrap());
        let out = decode_square_bgra(&wpath, 64).expect("BMP should decode");
        let _ = std::fs::remove_file(&path);
        assert_eq!(out.len(), 64 * 64 * 4);
        let center = (32 * 64 + 32) * 4;
        assert_eq!(out[center + 3], 255);
        assert!(out[center + 2] > 240, "red channel should be ~255: {}", out[center + 2]);
        assert!(out[center] < 15, "blue channel should be ~0: {}", out[center]);
    }
}
