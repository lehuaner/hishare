use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

static DEST: Mutex<Option<(Option<SystemTime>, PathBuf)>> = Mutex::new(None);

const CHUNK_MIN: usize = 512;
const CHUNK_MAX: usize = 65535;

const FOLDER_NAME: &str = "Huawei Share";

pub fn default_dest() -> PathBuf {
    dest_under(&downloads_dir())
}

fn dest_under(downloads: &Path) -> PathBuf {
    downloads.join(FOLDER_NAME)
}

#[cfg(windows)]
fn downloads_dir() -> PathBuf {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Downloads};

    unsafe {
        let mut raw: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut raw);
        if hr >= 0 && !raw.is_null() {
            let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
            let path = PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(raw, len)));
            CoTaskMemFree(raw as *const core::ffi::c_void);
            if !path.as_os_str().is_empty() {
                return path;
            }
        }
    }
    fallback_downloads()
}

#[cfg(not(windows))]
fn downloads_dir() -> PathBuf {
    fallback_downloads()
}

fn fallback_downloads() -> PathBuf {
    let base = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Downloads")
}

fn config_path() -> PathBuf {
    crate::store::path("config.json")
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn parse_object(text: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
    let value: serde_json::Value = serde_json::from_str(strip_bom(text)).ok()?;
    value.as_object().cloned()
}

fn parse_dest(text: &str) -> Option<PathBuf> {
    let object = parse_object(text)?;
    let dest = object.get("dest")?.as_str()?.trim().to_string();
    if dest.is_empty() {
        None
    } else {
        Some(PathBuf::from(dest))
    }
}

fn load_from_disk() -> Option<PathBuf> {
    parse_dest(&std::fs::read_to_string(config_path()).ok()?)
}

fn config_mtime() -> Option<SystemTime> {
    std::fs::metadata(config_path()).ok()?.modified().ok()
}

pub fn current() -> PathBuf {
    let mtime = config_mtime();
    if let Ok(slot) = DEST.lock() {
        if let Some((cached, path)) = slot.as_ref() {
            if *cached == mtime {
                return path.clone();
            }
        }
    }
    let loaded = load_from_disk().unwrap_or_else(default_dest);
    if let Ok(mut slot) = DEST.lock() {
        *slot = Some((mtime, loaded.clone()));
    }
    loaded
}

fn parse_chunk(text: &str) -> Option<usize> {
    let object = parse_object(text)?;
    let n = object.get("chunk")?.as_u64()? as usize;
    (CHUNK_MIN..=CHUNK_MAX).contains(&n).then_some(n)
}

pub fn chunk() -> Option<usize> {
    parse_chunk(&std::fs::read_to_string(config_path()).ok()?)
}

fn parse_auto_accept(text: &str) -> Option<bool> {
    let object = parse_object(text)?;
    object.get("auto_accept")?.as_bool()
}

pub fn auto_accept() -> bool {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|text| parse_auto_accept(&text))
        .unwrap_or(false)
}

pub fn set_auto_accept(on: bool) -> std::io::Result<()> {
    write_key("auto_accept", serde_json::Value::Bool(on))
}

static WRITE_LOCK: Mutex<()> = Mutex::new(());
static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn write_key(key: &str, value: serde_json::Value) -> std::io::Result<()> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = config_path();
    if let Some(dir) = cfg.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut object = std::fs::read_to_string(&cfg)
        .ok()
        .and_then(|text| parse_object(&text))
        .unwrap_or_default();
    object.insert(key.to_string(), value);

    let text = serde_json::Value::Object(object).to_string();
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = cfg.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &cfg).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn write_config(dest: &str) -> std::io::Result<()> {
    write_key("dest", serde_json::Value::String(dest.to_string()))
}

pub fn set_dest(path: &Path) -> std::io::Result<()> {
    let result = write_config(&path.display().to_string());

    if let Ok(mut slot) = DEST.lock() {
        *slot = Some((config_mtime(), path.to_path_buf()));
    }
    result
}

// ── 设备标识（手机端看到的本机身份） ──────────────────────────────
//
// 手机端的「Mac / Windows / 电脑」标签不是名字，而是它按广播里的
// type + osType 渲染出来的。这里把这两组常量变成可配置项：
// 用标签预设给普通人用，保留裸数字给排查用。

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// 手机端显示的本机名字（广播里的 devicename）
    pub name: String,
    /// 广播里的 "type"：12=电脑（默认），13/15 等为备用试验值
    pub device_type: u32,
    /// extendServiceData 里的 osType：0/1/2/3
    pub os_type: u32,
    /// extendServiceData 里的 abl（发现能力位，默认 8）
    pub abl: u32,
    /// 广播里的 bType（默认 5）
    pub b_type: u32,
}

pub const DEFAULT_NAME: &str = "Windows PC";

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: DEFAULT_NAME.to_string(),
            device_type: 12,
            os_type: 2,
            abl: 8,
            b_type: 5,
        }
    }
}

impl Profile {
    /// 越界值一律回落到默认，避免一个坏配置让本机从手机上消失
    fn sanitized(mut self) -> Self {
        let def = Profile::default();
        self.name = self.name.trim().to_string();
        if self.name.is_empty() {
            self.name = def.name;
        }
        if !(1..=99).contains(&self.device_type) {
            self.device_type = def.device_type;
        }
        if self.os_type > 9 {
            self.os_type = def.os_type;
        }
        if self.abl > 255 {
            self.abl = def.abl;
        }
        if !(1..=9).contains(&self.b_type) {
            self.b_type = def.b_type;
        }
        self
    }
}

fn parse_profile(text: &str) -> Option<Profile> {
    let object = parse_object(text)?;
    let raw = object.get("profile")?.as_object()?;
    let def = Profile::default();
    Some(
        Profile {
            name: raw
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or(def.name),
            device_type: raw
                .get("type")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(def.device_type),
            os_type: raw
                .get("os_type")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(def.os_type),
            abl: raw
                .get("abl")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(def.abl),
            b_type: raw
                .get("b_type")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(def.b_type),
        }
        .sanitized(),
    )
}

pub fn profile() -> Profile {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|text| parse_profile(&text))
        .unwrap_or_default()
}

fn profile_value(p: &Profile) -> serde_json::Value {
    serde_json::json!({
        "name": p.name,
        "type": p.device_type,
        "os_type": p.os_type,
        "abl": p.abl,
        "b_type": p.b_type,
    })
}

pub fn set_profile(p: &Profile) -> std::io::Result<()> {
    write_key("profile", profile_value(&p.clone().sanitized()))
}

// ── 雷达节拍 ────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Radar {
    /// 广播周期（毫秒）
    pub broadcast_ms: u64,
    /// 主动查询周期（毫秒）
    pub query_ms: u64,
    /// 在线窗口下限（秒）：设备停止广播后至少保留这么久
    pub online_floor_s: u64,
}

impl Default for Radar {
    fn default() -> Self {
        Self {
            broadcast_ms: 900,
            query_ms: 1200,
            online_floor_s: 8,
        }
    }
}

fn parse_radar(text: &str) -> Option<Radar> {
    let object = parse_object(text)?;
    let raw = object.get("radar")?.as_object()?;
    let def = Radar::default();
    let pick = |key: &str, fallback: u64, lo: u64, hi: u64| -> u64 {
        raw.get(key)
            .and_then(|v| v.as_u64())
            .filter(|v| (lo..=hi).contains(v))
            .unwrap_or(fallback)
    };
    Some(Radar {
        broadcast_ms: pick("broadcast_ms", def.broadcast_ms, 300, 10_000),
        query_ms: pick("query_ms", def.query_ms, 500, 30_000),
        online_floor_s: pick("online_floor_s", def.online_floor_s, 4, 60),
    })
}

pub fn radar() -> Radar {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|text| parse_radar(&text))
        .unwrap_or_default()
}

// ── 设备标签 ────────────────────────────────────────────────────
//
// 华为的广播里没有"机型"，拿不到具体型号就只能用类型图标 + 自定义标签。
// 标签按「设备 id 优先、退回 IP」存，这样同一台手机换 IP 也认得出。

pub fn labels() -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let Some(text) = std::fs::read_to_string(config_path()).ok() else {
        return out;
    };
    let Some(object) = parse_object(&text) else {
        return out;
    };
    let Some(map) = object.get("labels").and_then(|v| v.as_object()) else {
        return out;
    };
    for (key, value) in map {
        if let Some(text) = value.as_str() {
            out.insert(key.clone(), text.to_string());
        }
    }
    out
}

pub fn set_label(key: &str, label: &str) -> std::io::Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(());
    }
    let mut map = serde_json::Map::new();
    for (k, v) in labels() {
        if k != key {
            map.insert(k, serde_json::Value::String(v));
        }
    }
    let label = label.trim();
    if !label.is_empty() {
        map.insert(key.to_string(), serde_json::Value::String(label.to_string()));
    }
    write_key("labels", serde_json::Value::Object(map))
}

/// 广播里 type=12/14/17 → 人类可读的类型名
pub fn type_text(kind: &str) -> &'static str {
    match kind {
        "phone" => "手机",
        "tablet" => "平板",
        "computer" => "电脑",
        _ => "设备",
    }
}

/// 菜单/界面里显示的名字：用户标签 > 对端自报名字 > 类型名
pub fn label_for(peer: &crate::peers::PeerInfo) -> String {
    let labels = labels();
    if let Some(text) = labels.get(&peer.id).filter(|t| !t.trim().is_empty()) {
        return text.clone();
    }
    if let Some(text) = labels.get(&peer.host).filter(|t| !t.trim().is_empty()) {
        return text.clone();
    }
    let name = peer.name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    type_text(&peer.kind).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_dest_reads_json() {
        assert_eq!(parse_dest(r#"{"dest":""}"#), None);
        assert_eq!(parse_dest("not json"), None);
    }

    #[test]
    fn profile_defaults_match_shipped_values() {
        let p = Profile::default();
        assert_eq!(p.name, "Windows PC");
        assert_eq!((p.device_type, p.os_type), (12, 2));
        assert_eq!((p.abl, p.b_type), (8, 5));
    }

    #[test]
    fn profile_parses_labels_and_numbers() {
        let p = parse_profile(
            r#"{"profile":{"name":"我的台式机","type":"13","os_type":1}}"#,
        )
        .unwrap();
        // "13" 是字符串，按默认值处理；os_type 数字生效
        assert_eq!(p.device_type, 12);
        assert_eq!(p.os_type, 1);
        assert_eq!(p.name, "我的台式机");

        let p = parse_profile(r#"{"profile":{"type":13,"os_type":0}}"#).unwrap();
        assert_eq!(p.device_type, 13);
        assert_eq!(p.os_type, 0);
    }

    #[test]
    fn profile_rejects_out_of_range_and_empty_name() {
        let p = parse_profile(r#"{"profile":{"name":"   ","type":999,"os_type":42}}"#).unwrap();
        assert_eq!(p.device_type, 12, "越界 type 必须回落默认");
        assert_eq!(p.os_type, 2, "越界 osType 必须回落默认");
        assert_eq!(p.name, "Windows PC", "空名字必须回落默认");
    }

    #[test]
    fn radar_defaults_are_the_new_baseline() {
        let r = Radar::default();
        assert_eq!(r.broadcast_ms, 900);
        assert_eq!(r.query_ms, 1200);
        assert_eq!(r.online_floor_s, 8);
    }

    #[test]
    fn radar_parses_and_clamps() {
        let r = parse_radar(r#"{"radar":{"broadcast_ms":600,"query_ms":100,"online_floor_s":12}}"#).unwrap();
        assert_eq!(r.broadcast_ms, 600);
        assert_eq!(r.query_ms, 1200, "500 ms 以下不接受");
        assert_eq!(r.online_floor_s, 12);
        assert!(parse_radar(r#"{"dest":"D:\\x"}"#).is_none());
    }
}
