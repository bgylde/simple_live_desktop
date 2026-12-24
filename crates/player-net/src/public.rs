//! 站点媒体专用。检查的就是交给连接器的地址，禁止检查后按主机名二次解析。
use crate::{INVALID, NetError, Reject};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

pub(crate) struct PublicDns;

// 按 IANA 特殊用途地址表排除内网、共享、测试、保留、组播和过渡地址。
// NAT64 的标准前缀和 IPv4 映射地址都必须检查其中的 IPv4。
fn public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => !matches!(
            v4.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(v6) => match v6.segments() {
            [0x64, 0xff9b, 0, 0, 0, 0, _, _] => public_ip(IpAddr::V4((v6.to_bits() as u32).into())),
            [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..] => false,
            [0x2000..=0x3fff, ..] => true,
            _ => false,
        },
    }
}

fn external(addrs: impl Iterator<Item = SocketAddr>, local: &[IpAddr]) -> Result<Addrs, NetError> {
    let checked: Vec<_> = addrs
        .filter(|addr| public_ip(addr.ip()) && !local.contains(&addr.ip().to_canonical()))
        .collect();
    if checked.is_empty() {
        return Err(INVALID);
    }
    Ok(Box::new(checked.into_iter()))
}

fn local_ips() -> std::io::Result<Vec<IpAddr>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .map(|iface| iface.ip().to_canonical())
        .collect())
}

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            tokio::task::spawn_blocking(
                move || -> Result<Addrs, Box<dyn std::error::Error + Send + Sync>> {
                    let addrs = (name.as_str(), 0).to_socket_addrs()?;
                    Ok(external(addrs, &local_ips()?)?)
                },
            )
            .await?
        })
    }
}

pub(crate) fn check_host(url: &reqwest::Url) -> Result<(), Reject> {
    if let Some(host) = url.domain() {
        if !host.contains('.') || host.ends_with(".localhost") || host.split('.').any(str::is_empty)
        {
            return Err(Reject::Domain);
        }
    } else {
        // IP 字面量绕过 HTTP 连接器的 DNS 回调，需在发送前单独检查。
        let ip: IpAddr = url
            .host_str()
            .ok_or(Reject::Domain)?
            .trim_matches(['[', ']'])
            .parse()
            .map_err(|_| Reject::Domain)?;
        if !public_ip(ip)
            || local_ips()
                .map_err(|_| Reject::Domain)?
                .contains(&ip.to_canonical())
        {
            return Err(Reject::Domain);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_special_addresses_including_embedded_ipv4() {
        for ip in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.31.255.255",
            "192.168.0.1",
            "198.18.0.1",
            "192.0.2.2",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "::ffff:192.168.1.2",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "2001:db8::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "2606:4700:4700::1111", "64:ff9b::808:808"] {
            assert!(public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn connector_only_receives_checked_nonlocal_dns_answers() {
        let local = "1.1.1.1:443".parse::<SocketAddr>().unwrap();
        let internal = "127.0.0.1:443".parse().unwrap();
        let external_ip = "8.8.8.8:443".parse().unwrap();
        let mixed = [local, external_ip, internal];
        let allowed = external(mixed.into_iter(), &[local.ip()]).unwrap();
        assert_eq!(allowed.collect::<Vec<_>>(), [external_ip]);
        assert!(external([internal, local].into_iter(), &[local.ip()]).is_err());
    }
}
