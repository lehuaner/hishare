use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use rand::RngCore;
use serde_json::Value;

use crate::{Error, Result};

pub const PORT: u16 = 5684;

pub const MULTICAST: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 1);

/// 入口催一把的强度。菜单要最快（用户正盯着），浮窗次之，其余走常态节拍。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nudge {
    /// 托盘菜单 / 右键子菜单 / picker 打开
    Menu,
    /// 边缘浮窗展开
    Float,
    /// 一次普通的手动重扫
    Idle,
}

impl Nudge {
    /// 提速持续多久
    pub fn window(self) -> Duration {
        match self {
            Nudge::Menu => Duration::from_millis(2000),
            Nudge::Float => Duration::from_millis(1500),
            Nudge::Idle => Duration::from_millis(800),
        }
    }

    fn code(self) -> u8 {
        match self {
            Nudge::Idle => 1,
            Nudge::Float => 2,
            Nudge::Menu => 3,
        }
    }

    fn from_code(code: u8) -> Option<Nudge> {
        match code {
            1 => Some(Nudge::Idle),
            2 => Some(Nudge::Float),
            3 => Some(Nudge::Menu),
            _ => None,
        }
    }
}

static SCAN_NOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static NUDGE_LEVEL: AtomicU8 = AtomicU8::new(0);
static WAKE_LOCK: Mutex<()> = Mutex::new(());
static WAKE_CV: Condvar = Condvar::new();

/// 兼容旧调用：等同于一次普通的重新扫描
pub fn request_scan() {
    request_nudge(Nudge::Idle);
}

pub fn request_nudge(level: Nudge) {
    NUDGE_LEVEL.fetch_max(level.code(), Ordering::Relaxed);
    SCAN_NOW.store(true, Ordering::Relaxed);
    WAKE_CV.notify_all();
}

/// 广播线程的睡眠点：要么自然睡够，要么被催办立刻叫醒
pub fn wait_nudge(timeout: Duration) -> Option<Nudge> {
    if let Some(level) = take_nudge() {
        return Some(level);
    }
    match WAKE_LOCK.lock() {
        Ok(guard) => {
            let _ = WAKE_CV.wait_timeout(guard, timeout);
        }
        Err(_) => std::thread::sleep(timeout),
    }
    take_nudge()
}

/// 取走当前最高的催办级别（广播线程每轮开头调一次）
pub fn take_nudge() -> Option<Nudge> {
    if !SCAN_NOW.swap(false, Ordering::Relaxed) {
        return None;
    }
    Nudge::from_code(NUDGE_LEVEL.swap(0, Ordering::Relaxed))
}

pub fn take_scan_request() -> bool {
    SCAN_NOW.swap(false, Ordering::Relaxed)
}
pub const SHARE_CAPABILITY_BIT: u64 = 256;

#[derive(Debug, Clone)]
pub struct Peer {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub name: String,
    pub brand: String,
    pub kind: String,
    pub last_seen: Instant,

    pub accepts: bool,
}

pub fn is_discovery_packet(data: &[u8]) -> bool {
    data.len() >= 32 && data.windows(15).any(|w| w == b"device_discover")
}

pub fn discovery_beacon(local_ip: &str, port: u16, identity: &str, profile: &crate::config::Profile, discovering: bool) -> Vec<u8> {

    let seq_no = (rand::random::<u16>()) as u32;
    let device_id = format!(r#"{{"UDID":"{identity}"}}"#);
    let mode = if discovering { 1 } else { 10 };
    let name = profile.name.as_str();
    let device_type = profile.device_type;
    let os_type = profile.os_type;
    let abl = profile.abl;
    let b_type = profile.b_type;

    let mut json = if discovering {
        format!(
            concat!(
                r#"{{"deviceId":{},"devicename":{},"type":{},"hicomversion":"","mode":{},"#,
                r#""deviceHash":"","serviceData":"port:{},","extendServiceData":"summary:{},nbVer:9,OH:1,icon:1,abl:{},rssi:-58","#,
                r#""wlanIp":"{}","capabilityBitmap":[{}],"bType":{},"seqNo":{}"#
            ),
            json_string(&device_id),
            json_string(crate::clip_chars(name, 60)),
            device_type,
            mode,
            port,
            summary_hex(identity),
            abl,
            local_ip,
            CAPABILITY_BITS,
            b_type,
            seq_no
        )
    } else {
        format!(
            concat!(
                r#"{{"deviceId":{},"devicename":{},"type":{},"hicomversion":"","mode":{},"#,
                r#""deviceHash":"","serviceData":"port:{},","extendServiceData":"osType:{},nbVer:9,rssi:-58,abl:{}","#,
                r#""wlanIp":"{}","capabilityBitmap":[{}],"bType":{},"seqNo":{}"#
            ),
            json_string(&device_id),
            json_string(crate::clip_chars(name, 60)),
            device_type,
            mode,
            port,
            os_type,
            abl,
            local_ip,
            CAPABILITY_BITS,
            b_type,
            seq_no
        )
    };
    json.push('}');

    let mut out = Vec::with_capacity(32 + json.len());
    if discovering {
        out.extend_from_slice(&[0x50, 0x02]);
        out.extend_from_slice(&(rand::random::<u16>()).to_be_bytes());
        push_option(&mut out, 3, local_ip.as_bytes());
        push_option(&mut out, 8, b"device_discover");
        out.push(0xFF);
    } else {
        let mut token = [0u8; 4];
        rand::rngs::OsRng.fill_bytes(&mut token);
        out.extend_from_slice(&[0x42, 0x02]);
        out.extend_from_slice(&token);
        out.extend_from_slice(&[0xBD, 0x02]);
        out.extend_from_slice(b"device_discover");
        out.extend_from_slice(&[0x11, 0x32]);
        out.push(0xFF);
    }
    out.extend_from_slice(json.as_bytes());
    crate::trace::discovery_build(local_ip, port, name, device_type);
    out
}

fn push_option(out: &mut Vec<u8>, delta: u8, value: &[u8]) {
    let len = value.len();
    if len < 13 {
        out.push((delta << 4) | len as u8);
    } else {
        out.push((delta << 4) | 13);
        out.push((len - 13) as u8);
    }
    out.extend_from_slice(value);
}

pub fn advertisement_query_harmony(local_ip: &str, port: u16, identity: &str, profile: &crate::config::Profile) -> Vec<u8> {
    let mut token = [0u8; 4];
    rand::rngs::OsRng.fill_bytes(&mut token);
    let seq_no = (rand::random::<u16>()) as u32;
    let device_id = format!(r#"{{"UDID":"{identity}"}}"#);
    let json = format!(
        concat!(
            r#"{{"deviceId":{},"devicename":{},"type":{},"hicomversion":"","mode":1,"#,
            r#""deviceHash":"","serviceData":"port:{},","extendServiceData":"osType:{},nbVer:9,rssi:-58,abl:{}","#,
            r#""wlanIp":"{}","capabilityBitmap":[{}],"bType":{},"seqNo":{},"#,
            r#""coapUri":"coap://{}/device_discover""#
        ),
        json_string(&device_id),
        json_string(crate::clip_chars(&profile.name, 60)),
        profile.device_type,
        port,
        profile.os_type,
        profile.abl,
        local_ip,
        CAPABILITY_BITS,
        profile.b_type,
        seq_no,
        local_ip
    ) + "}";

    let mut out = Vec::with_capacity(32 + json.len());
    out.extend_from_slice(&[0x42, 0x02]);
    out.extend_from_slice(&token);
    out.extend_from_slice(&[0xBD, 0x02]);
    out.extend_from_slice(b"device_discover");
    out.extend_from_slice(&[0x11, 0x32]);
    out.push(0xFF);
    out.extend_from_slice(json.as_bytes());
    out
}

fn summary_hex(identity: &str) -> String {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(identity.as_bytes());
    hasher.finalize().iter().map(|b| format!("{b:02X}")).collect()
}

const CAPABILITY_BITS: u64 = 455;

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn parse_options(data: &[u8]) -> Result<(usize, HashMap<u64, Vec<u8>>)> {
    let mut offset = 0usize;
    let mut number = 0u64;
    let mut options: HashMap<u64, Vec<u8>> = HashMap::new();

    let read_extended = |nibble: u8, offset: &mut usize| -> Result<u64> {
        match nibble {
            n if n < 13 => Ok(n as u64),
            13 => {
                if *offset >= data.len() {
                    return Err(Error::Truncated);
                }
                let v = data[*offset] as u64 + 13;
                *offset += 1;
                Ok(v)
            }
            14 => {
                if *offset + 2 > data.len() {
                    return Err(Error::Truncated);
                }
                let v = u16::from_be_bytes([data[*offset], data[*offset + 1]]) as u64 + 269;
                *offset += 2;
                Ok(v)
            }
            _ => Err(Error::Format),
        }
    };

    while offset < data.len() && data[offset] != 0xFF {
        let initial = data[offset];
        offset += 1;
        number += read_extended(initial >> 4, &mut offset)?;
        let length = read_extended(initial & 0x0F, &mut offset)? as usize;
        if offset + length > data.len() || options.len() >= 16 {
            return Err(Error::Truncated);
        }
        options.insert(number, data[offset..offset + length].to_vec());
        offset += length;
    }
    Ok((offset, options))
}

pub fn discovery_ack(message_id: [u8; 2]) -> [u8; 4] {
    [0x60, 0x00, message_id[0], message_id[1]]
}

pub fn parse_discovery_beacon(
    data: &[u8],
    host: &str,
    lans: &[crate::net::Nic],
) -> Result<(Peer, bool, [u8; 2])> {
    let src: Ipv4Addr = host.parse().map_err(|_| Error::Format)?;
    if lans.iter().any(|nic| nic.ip == src) {
        return Err(Error::Protocol("本机自己的广播".into()));
    }
    if !lans.iter().any(|nic| nic.contains(src)) {
        return Err(Error::Protocol("源地址不在本网段".into()));
    }
    if data.len() < 4 || data[0] >> 6 != 1 || (data[0] & 0x0F) > 8 {
        return Err(Error::Format);
    }
    let message_type = (data[0] >> 4) & 3;
    let token_size = (data[0] & 0x0F) as usize;
    if message_type > 1 || data[1] != 2 || 4 + token_size > data.len() {
        return Err(Error::Format);
    }

    let mut offset = 4 + token_size;
    let (payload_marker, options) = parse_options(&data[offset..])?;
    offset += payload_marker;

    match options.get(&11) {
        Some(v) if v == b"device_discover" => {}
        _ => return Err(Error::Format),
    }
    if offset >= data.len() {
        return Err(Error::Truncated);
    }
    let mut payload = &data[offset + 1..];
    if payload.last() == Some(&0) {
        payload = &payload[..payload.len() - 1];
    }

    let value: Value = serde_json::from_slice(payload).map_err(|_| Error::Format)?;
    let obj = value.as_object().ok_or(Error::Format)?;

    if obj.get("wlanIp").and_then(|v| v.as_str()) != Some(host) {
        return Err(Error::Protocol("广播地址与源 IP 不一致".into()));
    }
    if obj.get("bType").and_then(|v| v.as_u64()) != Some(5) {
        return Err(Error::Format);
    }

    let caps = obj
        .get("capabilityBitmap")
        .and_then(|v| v.as_array())
        .ok_or(Error::Format)?;
    if caps.is_empty() || caps.len() > 4 {
        return Err(Error::Format);
    }
    let first_cap = caps[0].as_u64().unwrap_or(0);

    let kind = match obj.get("type").and_then(|v| v.as_u64()) {
        Some(12) => "computer",
        Some(14) => "phone",
        Some(17) => "tablet",
        _ => "unknown",
    };

    let accepts = first_cap & SHARE_CAPABILITY_BIT != 0;

    let service = obj.get("serviceData").and_then(|v| v.as_str()).unwrap_or("");
    let port = service
        .split(',')
        .find_map(|item| item.trim().strip_prefix("port:"))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(Error::Format)?;

    let name = obj.get("devicename").and_then(|v| v.as_str()).unwrap_or("Huawei").to_string();

    let device_id = obj
        .get("deviceId")
        .and_then(|v| v.as_str())
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.get("UDID").and_then(|u| u.as_str()).map(|s| s.trim().to_string()))
        .unwrap_or_default();

    let peer = Peer {
        id: device_id,
        host: host.to_string(),
        port,
        name,
        brand: "Huawei".to_string(),
        kind: kind.to_string(),
        last_seen: Instant::now(),
        accepts,
    };

    let confirmable = message_type == 0;
    let message_id = [data[2], data[3]];
    crate::trace::discovery_rx(&peer);
    Ok((peer, confirmable, message_id))
}

fn unicast_target(target: &str) -> Result<Ipv4Addr> {
    target.parse().map_err(|_| Error::Argument)
}

pub struct DiscoverySocket {
    socket: UdpSocket,
}

impl DiscoverySocket {
    pub fn bind() -> Result<Self> {
        let socket = UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), PORT))
            .map_err(|e| Error::Io(format!("绑定 0.0.0.0:{PORT} 失败: {e}")))?;
        socket
            .set_broadcast(true)
            .map_err(|e| Error::Io(format!("开启广播失败: {e}")))?;
        socket
            .set_read_timeout(Some(Duration::from_millis(400)))
            .map_err(|e| Error::Io(e.to_string()))?;
        let _ = socket.join_multicast_v4(&MULTICAST, &Ipv4Addr::UNSPECIFIED);
        Ok(Self { socket })
    }

    /// 复制一份句柄：收包线程与广播线程各持一份，互不阻塞
    pub fn try_clone(&self) -> Result<Self> {
        self.socket
            .try_clone()
            .map(|socket| Self { socket })
            .map_err(|e| Error::Io(format!("复制 UDP 句柄失败: {e}")))
    }

    pub fn send(&self, dst: Ipv4Addr, data: &[u8]) -> Result<()> {
        self.socket
            .send_to(data, SocketAddr::new(IpAddr::V4(dst), PORT))
            .map_err(|e| Error::Io(format!("发送到 {dst} 失败: {e}")))?;
        crate::trace::discovery_tx(&dst.to_string(), data);
        Ok(())
    }

    pub fn transmit(&self, target: &str, data: &[u8]) -> Result<()> {
        self.send(unicast_target(target)?, data)
    }

    pub fn recv(&self) -> Option<(String, Vec<u8>)> {
        let mut buf = vec![0u8; 8192];
        match self.socket.recv_from(&mut buf) {
            Ok((n, addr)) => {
                buf.truncate(n);
                crate::trace::discovery_rx_raw(&addr.ip().to_string(), &buf);
                Some((addr.ip().to_string(), buf))
            }
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> crate::config::Profile {
        crate::config::Profile {
            name: name.to_string(),
            ..crate::config::Profile::default()
        }
    }

    #[test]
    fn keepalive_packet_is_not_discovery() {

        assert!(!is_discovery_packet(&[0x60, 0x00, 0xF5, 0x8E]));
        assert!(!is_discovery_packet(&[]));

        let pkt = discovery_beacon("192.168.1.5", 41234, "AABB", &profile("PC"), true);
        assert!(is_discovery_packet(&pkt));
        let answer = discovery_beacon("192.168.1.5", 41234, "AABB", &profile("PC"), false);
        assert!(is_discovery_packet(&answer));

        assert!(!is_discovery_packet(&vec![0u8; 100]));
    }

    #[test]
    fn advertisement_shape() {

        let query = discovery_beacon("192.168.1.5", 41234, "AABBCCDDEEFF", &profile("我的电脑"), true);
        assert_eq!(&query[0..2], &[0x50, 0x02]);
        assert!(query.windows(15).any(|w| w == b"device_discover"));
        assert_eq!(*query.last().unwrap(), b'}');
        let text = String::from_utf8_lossy(&query);
        assert!(text.contains(r#""wlanIp":"192.168.1.5""#));
        assert!(text.contains(r#""mode":1"#));
        assert!(text.contains("summary:"));

        assert!(text.contains(r#""type":12"#));

        let answer = discovery_beacon("192.168.1.5", 41234, "AABBCCDDEEFF", &profile("我的电脑"), false);
        assert_eq!(&answer[0..2], &[0x42, 0x02]);
        let text = String::from_utf8_lossy(&answer);
        assert!(text.contains(r#""mode":10"#));
        assert!(text.contains("osType:2"));
    }

    #[test]
    fn profile_fields_land_in_the_packet() {
        let p = crate::config::Profile {
            name: "书房的电脑".to_string(),
            device_type: 13,
            os_type: 0,
            ..crate::config::Profile::default()
        };
        let answer = discovery_beacon("10.0.0.2", 5684, "AABB", &p, false);
        let text = String::from_utf8_lossy(&answer);
        assert!(text.contains(r#""type":13"#), "{text}");
        assert!(text.contains("osType:0"), "{text}");
        assert!(text.contains("书房的电脑"), "{text}");

        let query = advertisement_query_harmony("10.0.0.2", 5684, "AABB", &p);
        let text = String::from_utf8_lossy(&query);
        assert!(text.contains(r#""type":13"#), "{text}");
        assert!(text.contains("书房的电脑"), "{text}");
    }

    #[test]
    fn json_escaping() {
        assert_eq!(json_string(r#"a"b"#), r#""a\"b""#);
    }

    #[test]
    fn ack_frame_shape() {

        let ack = discovery_ack([0xD8, 0x3C]);
        assert_eq!(ack, [0x60, 0x00, 0xD8, 0x3C]);
        assert_eq!((ack[0] >> 4) & 3, 2);
        assert_eq!(ack[1], 0x00);
    }

    fn lans() -> Vec<crate::net::Nic> {
        let row = |ip: &str, mask: &str| -> (u32, u32) {
            let ip: Ipv4Addr = ip.parse().unwrap();
            let mask: Ipv4Addr = mask.parse().unwrap();
            (
                u32::from_ne_bytes(ip.octets()),
                u32::from_ne_bytes(mask.octets()),
            )
        };
        crate::net::nics_from_rows(&[
            row("192.168.123.3", "255.255.255.0"),
            row("10.8.3.4", "255.255.0.0"),
        ])
    }

    #[test]
    fn transmit_takes_only_a_real_ip() {
        assert_eq!(
            unicast_target("192.168.123.7").unwrap(),
            Ipv4Addr::new(192, 168, 123, 7)
        );
        assert!(unicast_target("broadcast").is_err(), "不许再走全局广播");
        assert!(unicast_target("multicast").is_err(), "不许再走组播发送");
    }

    #[test]
    fn phone_on_either_nic_is_accepted() {
        for ip in ["192.168.123.7", "10.8.9.7"] {
            let pkt = discovery_beacon(ip, 41234, "AABB", &profile("nova"), false);
            let got = parse_discovery_beacon(&pkt, ip, &lans());
            assert!(got.is_ok(), "{ip} 应当被接受：{got:?}");
        }
    }

    #[test]
    fn own_broadcast_is_dropped() {
        let ip = "192.168.123.3";
        let pkt = discovery_beacon(ip, 41234, "AABB", &profile("PC"), true);
        let err = parse_discovery_beacon(&pkt, ip, &lans()).unwrap_err();
        assert!(err.to_string().contains("本机"), "自己的广播会被回环收到，必须丢：{err}");
    }

    #[test]
    fn foreign_subnet_is_dropped() {
        let ip = "172.16.0.9";
        let pkt = discovery_beacon(ip, 41234, "AABB", &profile("nova"), false);
        let err = parse_discovery_beacon(&pkt, ip, &lans()).unwrap_err();
        assert!(err.to_string().contains("网段"), "{err}");
    }
}
