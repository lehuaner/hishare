#![cfg(windows)]

//! 常驻实例与外部（右键扩展、托盘、CLI）之间的唯一通道。
//!
//! 为什么必须有它：右键扩展活在 Explorer 进程里，既不能自己收 UDP，
//! 也不能在里面跑长任务。它只做三件事 —— 读快照、催一次扫描、把
//! 「发这些文件给这台设备」丢过来。
//!
//! 报文：一行 JSON 请求 → 一行 JSON 响应，然后关连接。

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::time::Duration;

use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

pub const PIPE_NAME: &str = r"\\.\pipe\hishare-v1";

/// 单次请求的最大长度，防止别人往管道里灌垃圾
const MAX_REQUEST: usize = 64 * 1024;

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// 处理一条请求，返回一行 JSON。
///
/// 只做三件事：催扫描 / 给快照 / 发起发送。发送本身是异步的
/// （dispatch 自己起线程），所以这里不会把管道堵住。
pub fn handle(line: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return r#"{"ok":false,"error":"bad json"}"#.to_string();
    };
    let cmd = value.get("cmd").and_then(|c| c.as_str()).unwrap_or_default();

    match cmd {
        "ping" => format!(r#"{{"ok":true,"pid":{}}}"#, std::process::id()),

        // 退出常驻实例（没有托盘图标之后，这是唯一的正常退出入口）
        "quit" => {
            crate::tray::log_line("[退出] 收到 IPC quit，进程退出");
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(150));
                std::process::exit(0);
            });
            r#"{"ok":true}"#.to_string()
        }

        // 退出常驻实例（没有托盘图标之后，这是唯一的正常退出入口）
        "quit" => {
            crate::tray::log_line("[退出] 收到 IPC quit，进程退出");
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(150));
                std::process::exit(0);
            });
            r#"{"ok":true}"#.to_string()
        }

        "nudge" => {
            let level = match value.get("level").and_then(|l| l.as_str()) {
                Some("float") => crate::discovery::Nudge::Float,
                Some("idle") => crate::discovery::Nudge::Idle,
                _ => crate::discovery::Nudge::Menu,
            };
            crate::discovery::request_nudge(level);
            format!(
                r#"{{"ok":true,"revision":{}}}"#,
                crate::peers::revision()
            )
        }

        // 快照：菜单先用它秒开，再去 nudge
        "snapshot" => crate::peers::snapshot_json(),

        // 右键扩展（Explorer 进程内的 COM）专用：一行一台在线设备，
        // 字段用 \t 分隔。在 Explorer 里解 JSON 不值得，直接给成品文本。
        "lines" => {
            // 顺手催一次扫描：菜单要打开的那一刻，手机刚亮屏也能进来
            crate::discovery::request_nudge(crate::discovery::Nudge::Menu);
            let mut out = String::new();
            for peer in crate::peers::view().peers.iter() {
                if !crate::peers::online(peer) {
                    continue;
                }
                let target = if peer.id.is_empty() {
                    peer.host.clone()
                } else {
                    peer.id.clone()
                };
                let mut label = crate::config::label_for(peer);
                if label.trim().is_empty() {
                    label = peer.host.clone();
                }
                // 名称里不会有 \t 或换行；万一有，压成空格
                let label = label.replace(['\t', '\r', '\n'], " ");
                out.push_str(&target);
                out.push('\t');
                out.push_str(&label);
                out.push('\t');
                out.push_str(&peer.kind);
                out.push('\n');
            }
            out
        }

        // 右键「华为分享」被点击：常驻进程在光标处弹出设备列表，
        // 选中的话直接把文件发出去。菜单是在常驻进程里弹的，
        // 所以这里不会因为 DllHost 代理而拿不到设备。
        "pick" => {
            let files: Vec<std::path::PathBuf> = value
                .get("files")
                .and_then(|f| f.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|f| f.as_str())
                        .map(std::path::PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            if files.is_empty() {
                return r#"{"ok":false,"error":"没有文件"}"#.to_string();
            }
            let Some(target) = crate::tray::pick_device() else {
                return r#"{"ok":false,"error":"cancelled"}"#.to_string();
            };
            let Some(peer) = crate::peers::view()
                .peers
                .into_iter()
                .find(|p| p.id == target || p.host == target)
            else {
                return r#"{"ok":false,"error":"设备不在列表里"}"#.to_string();
            };
            match crate::dispatch::send_to(peer, files, crate::config::profile().name) {
                Ok(count) => format!(r#"{{"ok":true,"count":{count}}}"#),
                Err(e) => format!(
                    r#"{{"ok":false,"error":{}}}"#,
                    serde_json::Value::String(e)
                ),
            }
        }

        // 右键「华为分享」被点击：把文件交给 UI 线程，由它弹设备菜单。
        // 菜单要回文件清单，所以在 UI 线程里等用户选完再发；这里只负责投递。
        "pick" => {
            let files: Vec<std::path::PathBuf> = value
                .get("files")
                .and_then(|f| f.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|f| f.as_str())
                        .map(std::path::PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            if files.is_empty() {
                return r#"{"ok":false,"error":"没有文件"}"#.to_string();
            }
            if crate::tray::request_pick(files) {
                r#"{"ok":true,"count":0}"#.to_string()
            } else {
                r#"{"ok":false,"error":"托盘窗口未就绪"}"#.to_string()
            }
        }

        "send" => {
            let target = value
                .get("target")
                .and_then(|t| t.as_str())
                .unwrap_or_default()
                .to_string();
            let files: Vec<std::path::PathBuf> = value
                .get("files")
                .and_then(|f| f.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|f| f.as_str())
                        .map(std::path::PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            if target.is_empty() || files.is_empty() {
                return r#"{"ok":false,"error":"target/files 不能为空"}"#.to_string();
            }
            let Some(peer) = crate::peers::view()
                .peers
                .into_iter()
                .find(|p| p.id == target || p.host == target)
            else {
                return r#"{"ok":false,"error":"设备不在列表里"}"#.to_string();
            };
            match crate::dispatch::send_to(peer, files, crate::config::profile().name) {
                Ok(count) => format!(r#"{{"ok":true,"count":{count}}}"#),
                Err(e) => format!(
                    r#"{{"ok":false,"error":{}}}"#,
                    serde_json::Value::String(e)
                ),
            }
        }

        _ => r#"{"ok":false,"error":"unknown cmd"}"#.to_string(),
    }
}

/// 起管道服务线程。调用一次即可，重复调用只会多一个等待连接的实例。
pub fn serve() {
    let spawned = std::thread::Builder::new()
        .name("hishare-ipc".to_string())
        .spawn(|| {
            let name = wide(PIPE_NAME);
            loop {
                let pipe = unsafe {
                    CreateNamedPipeW(
                        name.as_ptr(),
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        PIPE_UNLIMITED_INSTANCES,
                        8 * 1024,
                        8 * 1024,
                        0,
                        std::ptr::null(),
                    )
                };
                if pipe == INVALID_HANDLE_VALUE {
                    // 起不来就退避重试，绝不 panic：这条线程挂了右键菜单会空着
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }

                // 阻塞等一个客户端。已连接时返回 0 也是正常的（ERROR_PIPE_CONNECTED）
                unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) };

                let mut file = unsafe { File::from_raw_handle(pipe as HANDLE) };
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    match file.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.contains(&b'\n') || buf.len() >= MAX_REQUEST {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }

                let text = String::from_utf8_lossy(&buf);
                let reply = handle(text.trim());
                let _ = file.write_all(reply.as_bytes());
                let _ = file.write_all(b"\n");
                let _ = file.flush();
                // drop 关闭句柄，下一个实例接着等
            }
        });

    if let Err(e) = spawned {
        crate::report::log(&format!("[IPC] 管道线程启动失败：{e}"));
    }
}

/// 客户端：等一小会儿，拿不到就返回 None（菜单据此降级读快照）。
pub fn call(request: &str, timeout_ms: u32) -> Option<String> {
    let name = wide(PIPE_NAME);
    if unsafe { WaitNamedPipeW(name.as_ptr(), timeout_ms) } == 0 {
        return None;
    }
    let pipe = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut file = unsafe { File::from_raw_handle(pipe as HANDLE) };
    file.write_all(request.as_bytes()).ok()?;
    file.write_all(b"\n").ok()?;
    file.flush().ok()?;
    let mut out = String::new();
    file.read_to_string(&mut out).ok()?;
    Some(out.trim().to_string())
}

/// 便捷封装：催一次扫描，最多等 timeout_ms 让设备进表。
pub fn nudge_and_wait(level: &str, timeout_ms: u32) -> Option<u64> {
    let before = crate::peers::revision();
    let request = format!(r#"{{"cmd":"nudge","level":"{level}"}}"#);
    call(&request, timeout_ms)?;
    Some(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_command_is_rejected_not_panicking() {
        let reply = handle(r#"{"cmd":"nope"}"#);
        assert!(reply.contains(r#""ok":false"#), "{reply}");
    }

    #[test]
    fn broken_json_is_rejected() {
        let reply = handle("not json");
        assert!(reply.contains("bad json"), "{reply}");
    }

    #[test]
    fn ping_reports_a_pid() {
        let reply = handle(r#"{"cmd":"ping"}"#);
        assert!(reply.contains(r#""ok":true"#), "{reply}");
        assert!(reply.contains("pid"), "{reply}");
    }

    #[test]
    fn send_requires_target_and_files() {
        let reply = handle(r#"{"cmd":"send","target":""}"#);
        assert!(reply.contains(r#""ok":false"#), "{reply}");
    }

    #[test]
    fn send_to_unknown_device_is_a_clean_error() {
        let reply = handle(r#"{"cmd":"send","target":"10.99.99.99","files":["C:\\x.txt"]}"#);
        assert!(reply.contains(r#""ok":false"#), "{reply}");
        assert!(reply.contains("设备"), "{reply}");
    }
}
