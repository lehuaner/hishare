//! 华为 HarmonyOS Symbol 官方符号图标兜底资源（来自 developer.huawei.com 官方 HMSymbol.ttf + layer_config.json）。
//!
//! 当系统 IShellItemImageFactory 在 SIIGBF_THUMBNAILONLY 模式下无法提供真实缩略图时，
//! 按文件扩展名类别返回对应官方 HarmonyOS Symbol 分层图标。分层覆盖/透明度已离线烘焙在 hm_icons.bin 的 alpha 通道中，
//! 运行期按当前系统主题正文色（COLORREF）重映射为单色分层预乘 BGRA：与卡片文字同色、随主题自动深浅切换，零联网零字体解码。

use std::path::Path;

pub const ICON_PX: i32 = 128;
const ICON_BYTES: usize = (ICON_PX * ICON_PX * 4) as usize;
pub const CATEGORY_COUNT: usize = 17;

static ICON_BIN: &[u8] = include_bytes!("hm_icons.bin");

pub const CATEGORY_NAMES: [&str; CATEGORY_COUNT] = ["Pic", "Video", "Audio", "Txt", "Doc", "Pdf", "Sheet", "Ppt", "Zip", "Code", "App", "Font", "Disk", "Mail", "Link", "Folder", "File"];

/// 按路径所在目录/扩展名（不区分大小写）匹配对应的官方 HarmonyOS Symbol 类别索引。
pub fn category_for_path(path: &Path) -> usize {
    if path.is_dir() {
        return 15;
    }
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    category_for_ext(&ext)
}

/// 纯扩展名映射（便于单元测试）：返回 0..CATEGORY_COUNT 的类别索引，未知扩展名归默认文档图标。
pub fn category_for_ext(ext: &str) -> usize {
    match ext {
        "jpg" | "jpeg" | "jpe" | "png" | "gif" | "bmp" | "webp" | "heic" | "heif" | "tif" | "tiff" | "ico" | "icns" | "avif" | "svg" | "psd" | "raw" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "xcf" | "jxl" => 0, // Pic
        "mp4" | "m4v" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm" | "ts" | "m2ts" | "mts" | "3gp" | "3g2" | "mpg" | "mpeg" | "rm" | "rmvb" | "vob" | "ogv" | "dat" | "divx" | "asf" => 1, // Video
        "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "wma" | "ape" | "aiff" | "aif" | "mid" | "midi" | "amr" | "m4b" => 2, // Audio
        "txt" | "text" | "md" | "markdown" | "nfo" | "me" | "asc" | "rst" | "log" => 3, // Txt
        "doc" | "docx" | "docm" | "dot" | "dotx" | "rtf" | "wps" | "odt" | "fodt" | "pages" | "tex" | "ltx" => 4, // Doc
        "pdf" => 5, // Pdf
        "xls" | "xlsx" | "xlsm" | "xlsb" | "xlt" | "xltx" | "csv" | "tsv" | "et" | "ods" | "fods" | "numbers" => 6, // Sheet
        "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "ppsm" | "pot" | "potx" | "dps" | "odp" | "key" => 7, // Ppt
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "tbz" | "tbz2" | "xz" | "txz" | "zst" | "lz4" | "cab" | "arj" | "lzh" | "lha" | "ace" | "gz2" => 8, // Zip
        "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "java" | "kt" | "kts" | "swift" | "go" | "rb" | "php" | "cs" | "vb" | "lua" | "pl" | "pm" | "r" | "scala" | "dart" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "bat" | "cmd" | "vbs" | "sql" | "html" | "htm" | "css" | "scss" | "sass" | "less" | "json" | "json5" | "jsonc" | "yaml" | "yml" | "xml" | "toml" | "ini" | "cfg" | "conf" | "env" | "proto" | "graphql" | "vue" | "svelte" | "asm" | "s" => 9, // Code
        "exe" | "msi" | "msix" | "msixbundle" | "apk" | "aab" | "hap" | "app" | "appimage" | "deb" | "rpm" | "pkg" | "dll" | "com" | "ipa" => 10, // App
        "ttf" | "otf" | "ttc" | "otc" | "woff" | "woff2" | "eot" => 11, // Font
        "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "qcow2" | "flp" | "ima" | "dmg" | "bin" | "cue" => 12, // Disk
        "eml" | "msg" | "mbox" | "pst" | "ost" => 13, // Mail
        "url" | "lnk" | "webloc" | "alias" => 14, // Link
        _ => 16, // 默认通用文档图标
    }
}

/// 取出指定类别按目标主题色（Win32 COLORREF = r | (g<<8) | (b<<16)）单色分层渲染的 128×128 预乘 BGRA。
/// hm_icons.bin 每个图形的分层 alpha 已完整保留在像素 alpha 通道（0..16 与 17..33 几何一致，取前 17 块即可），
/// 因此只需按 a 线性缩放目标 RGB 得到预乘像素，各层透明层次与官方 hierarchical 模式完全一致。
pub fn icon_bgra(colorref: u32, category: usize) -> Vec<u8> {
    let cat = category.min(CATEGORY_COUNT - 1);
    let start = cat * ICON_BYTES;
    let src = &ICON_BIN[start..start + ICON_BYTES];
    let r0 = (colorref & 0xFF) as u32;
    let g0 = ((colorref >> 8) & 0xFF) as u32;
    let b0 = ((colorref >> 16) & 0xFF) as u32;
    let mut out = vec![0u8; ICON_BYTES];
    for i in 0..(ICON_PX * ICON_PX) as usize {
        let a = src[i * 4 + 3] as u32;
        if a > 0 {
            out[i * 4] = ((b0 * a + 127) / 255) as u8;
            out[i * 4 + 1] = ((g0 * a + 127) / 255) as u8;
            out[i * 4 + 2] = ((r0 * a + 127) / 255) as u8;
            out[i * 4 + 3] = a as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_mapping_covers_common_types() {
        assert_eq!(category_for_ext("jpg"), CATEGORY_NAMES.iter().position(|&n| n == "Pic").unwrap());
        assert_eq!(category_for_ext("mp4"), CATEGORY_NAMES.iter().position(|&n| n == "Video").unwrap());
        assert_eq!(category_for_ext("flac"), CATEGORY_NAMES.iter().position(|&n| n == "Audio").unwrap());
        assert_eq!(category_for_ext("txt"), CATEGORY_NAMES.iter().position(|&n| n == "Txt").unwrap());
        assert_eq!(category_for_ext("docx"), CATEGORY_NAMES.iter().position(|&n| n == "Doc").unwrap());
        assert_eq!(category_for_ext("pdf"), CATEGORY_NAMES.iter().position(|&n| n == "Pdf").unwrap());
        assert_eq!(category_for_ext("xlsx"), CATEGORY_NAMES.iter().position(|&n| n == "Sheet").unwrap());
        assert_eq!(category_for_ext("pptx"), CATEGORY_NAMES.iter().position(|&n| n == "Ppt").unwrap());
        assert_eq!(category_for_ext("zip"), CATEGORY_NAMES.iter().position(|&n| n == "Zip").unwrap());
        assert_eq!(category_for_ext("7z"), CATEGORY_NAMES.iter().position(|&n| n == "Zip").unwrap());
        assert_eq!(category_for_ext("rs"), CATEGORY_NAMES.iter().position(|&n| n == "Code").unwrap());
        assert_eq!(category_for_ext("exe"), CATEGORY_NAMES.iter().position(|&n| n == "App").unwrap());
        assert_eq!(category_for_ext("ttf"), CATEGORY_NAMES.iter().position(|&n| n == "Font").unwrap());
        assert_eq!(category_for_ext("iso"), CATEGORY_NAMES.iter().position(|&n| n == "Disk").unwrap());
        assert_eq!(category_for_ext("eml"), CATEGORY_NAMES.iter().position(|&n| n == "Mail").unwrap());
        assert_eq!(category_for_ext("url"), CATEGORY_NAMES.iter().position(|&n| n == "Link").unwrap());
        assert_eq!(category_for_ext("unknown_xyz"), CATEGORY_NAMES.iter().position(|&n| n == "File").unwrap());
        assert_eq!(category_for_ext(""), CATEGORY_NAMES.iter().position(|&n| n == "File").unwrap());
    }

    #[test]
    fn embedded_blocks_all_have_opaque_symbol_pixels() {
        for (colorref, label) in [(0x001A_1A1A_u32, "light"), (0x00F2_F2F2_u32, "dark")] {
            for cat in 0..CATEGORY_COUNT {
                let b = icon_bgra(colorref, cat);
                assert_eq!(b.len(), ICON_BYTES);
                let opaque = b.iter().skip(3).step_by(4).filter(|&&a| a > 128).count();
                assert!(opaque > 200, "{label} cat={cat} has too few opaque pixels: {opaque}");
            }
        }
    }

    #[test]
    fn icon_bgra_tints_monochrome_premultiplied() {
        // 深色正文白 #F2F2F2（COLORREF 0x00F2F2F2）：预乘后各通道相等且 <= alpha，完全无蓝色残留
        let light_bg_colorref = 0x00F2_F2F2u32;
        let b = icon_bgra(light_bg_colorref, 5);
        for px in b.chunks_exact(4) {
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
            assert!(px[0] <= px[3], "premultiplied channel {} exceeds alpha {}", px[0], px[3]);
        }
        // 非对称色验证 COLORREF 通道顺序：红色 #FF0000 -> COLORREF 0x000000FF（r 在低位字节） -> out B=0, G=0, R=a
        let red = icon_bgra(0x0000_00FF, 8);
        for px in red.chunks_exact(4) {
            assert_eq!(px[0], 0);
            assert_eq!(px[1], 0);
            assert_eq!(px[2], px[3]);
        }
    }
}
