use super::{Device, Devices, MAX_DEVICES, Profile, UDP_PORT};
use if_addrs::IfAddr;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::mpsc};

const LEGACY_PROBE: &[u8] = b"Who is SimpleLive?";

/// 多网卡时按各自的子网广播，避免默认路由将发现包全部发给虚拟网卡。
pub(super) fn interfaces() -> (Vec<Ipv4Addr>, Vec<SocketAddrV4>) {
    let mut addresses = Vec::new();
    let mut broadcasts = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        if !interface.is_oper_up() || interface.is_p2p {
            continue;
        }
        let IfAddr::V4(network) = interface.addr else {
            continue;
        };
        if !network.ip.is_private() {
            continue;
        }
        if !addresses.contains(&network.ip) {
            addresses.push(network.ip);
        }
        let dest = SocketAddrV4::new(network.ip | !network.netmask, UDP_PORT);
        if network.prefixlen < 31 && dest.ip().is_private() && !broadcasts.contains(&dest) {
            broadcasts.push(dest);
        }
    }
    (addresses, broadcasts)
}

pub(super) fn identity(id: &str, profile: &Profile, ascii_only: bool) -> Value {
    let name = if ascii_only {
        profile.udp_name()
    } else {
        profile.name.clone()
    };
    json!({"id": id, "type": profile.platform, "name": name})
}

pub(super) async fn listen(
    socket: UdpSocket,
    id: String,
    profile: Profile,
    devices: Devices,
    broadcasts: Vec<SocketAddrV4>,
    receiving: bool,
    mut refresh: mpsc::Receiver<()>,
) {
    let hello = json!({"id":id, "type":"hello"}).to_string();
    let info = identity(&id, &profile, true).to_string();
    let mut buffer = [0u8; 1025];
    let mut last_reply: Option<Instant> = None;
    loop {
        let packet = tokio::select! {
            signal = refresh.recv() => {
                if signal.is_none() {
                    break;
                }
                for target in &broadcasts {
                    let _ = socket.send_to(hello.as_bytes(), target).await;
                }
                continue;
            }
            packet = socket.recv_from(&mut buffer) => packet,
        };
        let Ok((len, SocketAddr::V4(source))) = packet else {
            // Windows 下 UDP 端口不可达时 recv_from 也可能返回连接重置。
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if !local(*source.ip()) || len == buffer.len() {
            continue;
        }
        if &buffer[..len] == LEGACY_PROBE {
            if receiving && last_reply.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
                last_reply = Some(Instant::now());
                let _ = socket.send_to(info.as_bytes(), source).await;
            }
            continue;
        }
        let Ok(data) = serde_json::from_slice::<Value>(&buffer[..len]) else {
            continue;
        };
        if data["id"] == id {
            continue;
        }
        if data["type"] == "hello" {
            if receiving && last_reply.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
                last_reply = Some(Instant::now());
                let _ = socket.send_to(info.as_bytes(), source).await;
            }
        } else if let Some(device) = Device::parse(*source.ip(), &data, false) {
            let mut devices = devices.lock().unwrap();
            if let Some(old) = devices.iter_mut().find(|d| d.address == device.address) {
                *old = device;
            } else if devices.len() < MAX_DEVICES {
                devices.push(device);
            }
        }
    }
}

pub(super) fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip == Ipv4Addr::LOCALHOST
}
