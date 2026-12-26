//! Phần mạng dùng chung: HTTP nội bộ, dò cổng, Wake-on-LAN.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use serde_json::Value;
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

use crate::Result;

const MAX_BODY: usize = 4_000_000;

pub fn client() -> Result<reqwest::Client> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .no_proxy() // tivi luôn ở mạng nội bộ
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(1500))
        .timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| format!("Không khởi tạo được phần mạng: {e}"))
}

/// Gửi yêu cầu và đọc JSON; None nếu hỏng ở bất kỳ bước nào.
pub async fn json(req: reqwest::RequestBuilder) -> Option<Value> {
    let mut res = req.send().await.ok()?.error_for_status().ok()?;
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if body.len() + chunk.len() > MAX_BODY {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

pub async fn is_open(ip: Ipv4Addr, port: u16) -> bool {
    matches!(timeout(Duration::from_millis(900), TcpStream::connect((ip, port))).await, Ok(Ok(_)))
}

/// IP của máy này trong mạng nội bộ. `connect` của UDP không gửi gói tin nào.
pub async fn local_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    s.connect((Ipv4Addr::new(10, 255, 255, 255), 9)).await.ok()?;
    match s.local_addr().ok()? {
        SocketAddr::V4(a) if a.ip().is_private() => Some(*a.ip()),
        _ => None,
    }
}

/// Đưa MAC về dạng `aa:bb:cc:dd:ee:ff`.
pub fn norm_mac(raw: &str) -> Option<String> {
    let parts: Vec<u8> =
        raw.split([':', '-']).map(|p| u8::from_str_radix(p, 16)).collect::<std::result::Result<_, _>>().ok()?;
    (parts.len() == 6 && parts.iter().any(|b| *b != 0))
        .then(|| parts.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"))
}

pub fn magic_packet(mac: &str) -> Option<Vec<u8>> {
    let mac: Vec<u8> = norm_mac(mac)?.split(':').filter_map(|p| u8::from_str_radix(p, 16).ok()).collect();
    Some([vec![0xff; 6], mac.repeat(16)].concat())
}

/// `macs`: một hoặc nhiều địa chỉ, cách nhau dấu phẩy.
pub async fn wake_on_lan(macs: Option<&str>, ip: Ipv4Addr) -> Result<()> {
    let packets: Vec<_> = macs.unwrap_or_default().split(',').filter_map(magic_packet).collect();
    if packets.is_empty() {
        return Err("Tivi không trả lời và chưa biết địa chỉ MAC nên không bật từ xa được.".into());
    }
    let fail = |_| "Máy này không cho gửi tín hiệu bật tivi.".to_string();
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.map_err(fail)?;
    s.set_broadcast(true).map_err(fail)?;
    let [a, b, c, _] = ip.octets();
    let mut sent = false;
    for dest in [Ipv4Addr::BROADCAST, Ipv4Addr::new(a, b, c, 255)] {
        for packet in &packets {
            sent |= s.send_to(packet, SocketAddrV4::new(dest, 9)).await.is_ok();
        }
    }
    // iOS chặn gói quảng bá nếu app chưa được Apple cấp quyền multicast
    sent.then_some(()).ok_or_else(|| "Máy này không cho gửi tín hiệu bật tivi. Hãy bật bằng remote.".into())
}

/// Tìm nhanh IP thiết bị trả lời SSDP (M-SEARCH) trong mạng nội bộ.
/// Không bao giờ trả lỗi: nếu mạng chặn multicast thì trả về danh sách rỗng để vẫn quét /24.
pub async fn ssdp_discover() -> Vec<Ipv4Addr> {
    const MSG: &[u8] = b"M-SEARCH * HTTP/1.1\r\n\
HOST: 239.255.255.250:1900\r\n\
MAN: \"ssdp:discover\"\r\n\
MX: 1\r\n\
ST: ssdp:all\r\n\r\n";
    let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else {
        return Vec::new();
    };
    let dest = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
    if sock.send_to(MSG, dest).await.is_err() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut buf = [0u8; 2048];
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1200);
    loop {
        match tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await {
            Ok(Ok((_, SocketAddr::V4(addr)))) => {
                let ip = *addr.ip();
                if (ip.is_private() || ip.is_link_local()) && !found.contains(&ip) {
                    found.push(ip);
                }
            }
            Ok(Ok(_)) => continue,
            _ => break,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac() {
        assert_eq!(norm_mac("02:AB:cd:5:10:F4").as_deref(), Some("02:ab:cd:05:10:f4"));
        for bad in ["", "none", "00:00:00:00:00:00", "1:2:3:4:5", "zz:1:2:3:4:5"] {
            assert_eq!(norm_mac(bad), None, "{bad}");
        }
        let p = magic_packet("01-02-03-04-05-06").unwrap();
        assert_eq!((p.len(), &p[..8]), (102, &[255, 255, 255, 255, 255, 255, 1, 2][..]));
    }
}
