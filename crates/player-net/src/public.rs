//! 站点媒体专用。检查的就是交给连接器的地址，禁止检查后按主机名二次解析。
use crate::{NetError, Reject};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub(crate) struct PublicDns {
    initial_host: Arc<str>,
    learned: Arc<Mutex<Vec<ProxyPrefix>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProxyPrefix {
    V4 { network: u32, mask: u32 },
    V6 { network: u128, mask: u128 },
}

impl ProxyPrefix {
    fn v4(v4: Ipv4Addr, prefix: u32) -> Self {
        let mask = u32::MAX << (32 - prefix);
        Self::V4 {
            network: u32::from(v4) & mask,
            mask,
        }
    }

    fn v6(v6: Ipv6Addr, prefix: u32) -> Self {
        let mask = u128::MAX << (128 - prefix);
        Self::V6 {
            network: v6.to_bits() & mask,
            mask,
        }
    }

    fn from_ip(ip: IpAddr) -> Option<Self> {
        match ip.to_canonical() {
            IpAddr::V4(v4) => match v4.octets() {
                [100, 64..=127, ..] => Some(Self::v4(v4, 10)),
                [10, ..] | [172, 16..=31, ..] => Some(Self::v4(v4, 16)),
                _ => None,
            },
            IpAddr::V6(v6) => match v6.segments() {
                [0x64, 0xff9b, 1, ..] => Some(Self::v6(v6, 48)),
                [0xfc00, s1, ..] if (s1 & 0xc000) == 0 => Some(Self::v6(v6, 18)),
                [s0, ..] if (s0 & 0xfe00) == 0xfc00 => Some(Self::v6(v6, 48)),
                _ => None,
            },
        }
    }

    fn matches(self, ip: IpAddr) -> bool {
        match (self, ip.to_canonical()) {
            (Self::V4 { network, mask }, IpAddr::V4(v4)) => (u32::from(v4) & mask) == network,
            (Self::V6 { network, mask }, IpAddr::V6(v6)) => (v6.to_bits() & mask) == network,
            _ => false,
        }
    }
}

fn normalize_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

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

fn is_standard_fake_ip(ip: IpAddr) -> bool {
    matches!(ip.to_canonical(), IpAddr::V4(v4) if matches!(v4.octets(), [198, 18 | 19, ..]))
}

// 兼容代理 FakeIP、运营商/私网 DNS 与 RFC 8215 本地 NAT64；始终拒绝未指定、回环、链路本地和组播。
fn is_proxy_or_nat64_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => matches!(
            v4.octets(),
            [10, ..] | [100, 64..=127, ..] | [172, 16..=31, ..] | [192, 168, ..]
        ),
        IpAddr::V6(v6) => match v6.segments() {
            [0x64, 0xff9b, 1, ..] => true,
            [s0, ..] if (s0 & 0xfe00) == 0xfc00 => true,
            _ => false,
        },
    }
}

impl PublicDns {
    pub(crate) fn for_host(host: Option<&str>) -> Self {
        let normalized = host.map(normalize_host).unwrap_or_default();
        Self {
            initial_host: Arc::from(normalized),
            learned: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn filter_addrs(
        &self,
        host: &str,
        addrs: impl Iterator<Item = SocketAddr>,
        local: &[IpAddr],
    ) -> Result<Addrs, NetError> {
        let nonlocal: Vec<_> = addrs
            .filter(|addr| !local.contains(&addr.ip().to_canonical()))
            .collect();
        let public: Vec<_> = nonlocal
            .iter()
            .copied()
            .filter(|addr| public_ip(addr.ip()))
            .collect();
        if !public.is_empty() {
            return Ok(Box::new(public.into_iter()));
        }
        let is_initial =
            !self.initial_host.is_empty() && normalize_host(host) == *self.initial_host;
        if is_initial {
            let fallback: Vec<_> = nonlocal
                .into_iter()
                .filter(|addr| is_standard_fake_ip(addr.ip()) || is_proxy_or_nat64_ip(addr.ip()))
                .collect();
            if !fallback.is_empty() {
                if let Ok(mut learned) = self.learned.lock() {
                    for addr in &fallback {
                        if let Some(prefix) = ProxyPrefix::from_ip(addr.ip())
                            && !learned.contains(&prefix)
                        {
                            learned.push(prefix);
                        }
                    }
                }
                return Ok(Box::new(fallback.into_iter()));
            }
        } else {
            let learned = self
                .learned
                .lock()
                .ok()
                .map(|v| v.clone())
                .unwrap_or_default();
            let fallback: Vec<_> = nonlocal
                .into_iter()
                .filter(|addr| {
                    is_standard_fake_ip(addr.ip())
                        || learned.iter().any(|prefix| prefix.matches(addr.ip()))
                })
                .collect();
            if !fallback.is_empty() {
                return Ok(Box::new(fallback.into_iter()));
            }
        }
        Err(NetError::rejected_address())
    }
}

fn local_ips() -> Vec<IpAddr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|iface| iface.ip().to_canonical())
        .collect()
}

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        let dns = self.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(
                move || -> Result<Addrs, Box<dyn std::error::Error + Send + Sync>> {
                    let addrs = (name.as_str(), 0).to_socket_addrs()?;
                    Ok(dns.filter_addrs(name.as_str(), addrs, &local_ips())?)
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
        if !public_ip(ip) || local_ips().contains(&ip.to_canonical()) {
            return Err(Reject::Domain);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addrs(list: &[&str]) -> Vec<SocketAddr> {
        list.iter()
            .map(|ip| SocketAddr::new(ip.parse().unwrap(), 443))
            .collect()
    }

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
        let dns = PublicDns::for_host(Some("live.site.invalid"));
        let allowed = dns
            .filter_addrs(
                "live.site.invalid",
                [local, external_ip, internal].into_iter(),
                &[local.ip()],
            )
            .unwrap();
        assert_eq!(allowed.collect::<Vec<_>>(), [external_ip]);
        assert_eq!(
            dns.filter_addrs(
                "live.site.invalid",
                [internal, local].into_iter(),
                &[local.ip()],
            )
            .err(),
            Some(NetError::rejected_address())
        );
    }

    #[test]
    fn prefers_public_ips_without_learning_proxy_prefixes() {
        let dns = PublicDns::for_host(Some("live.site.invalid"));
        let mixed = addrs(&["10.0.0.5", "8.8.8.8", "198.18.0.2"]);
        let resolved: Vec<_> = dns
            .filter_addrs("LIVE.SITE.INVALID.", mixed.into_iter(), &[])
            .unwrap()
            .collect();
        assert_eq!(resolved, addrs(&["8.8.8.8"]));
        // 公网命中不学习 10.0.0.0/16，跳转主机仍拒绝私网地址。
        assert_eq!(
            dns.filter_addrs("edge.cdn.invalid", addrs(&["10.0.0.6"]).into_iter(), &[])
                .err(),
            Some(NetError::rejected_address())
        );
    }

    #[test]
    fn allows_standard_fake_ip_for_initial_and_redirect_but_blocks_literals_and_local_ips() {
        let dns = PublicDns::for_host(Some("live.site.invalid"));
        // 即使初始主机走公网 IP，跳转主机走 198.18.0.0/15（分流规则）也应放行。
        assert_eq!(
            dns.filter_addrs("live.site.invalid", addrs(&["8.8.8.8"]).into_iter(), &[])
                .unwrap()
                .collect::<Vec<_>>(),
            addrs(&["8.8.8.8"])
        );
        assert_eq!(
            dns.filter_addrs(
                "edge.cdn.invalid",
                addrs(&["198.18.0.1", "198.19.255.2"]).into_iter(),
                &["198.18.0.1".parse().unwrap()],
            )
            .unwrap()
            .collect::<Vec<_>>(),
            addrs(&["198.19.255.2"])
        );
        assert_eq!(
            dns.filter_addrs("live.site.invalid", addrs(&["198.18.0.9"]).into_iter(), &[],)
                .unwrap()
                .collect::<Vec<_>>(),
            addrs(&["198.18.0.9"])
        );
        // IP 字面量仍严格拒绝。
        let literal = reqwest::Url::parse("https://198.18.0.1/a.flv").unwrap();
        assert_eq!(check_host(&literal), Err(Reject::Domain));
    }

    #[test]
    fn learns_proxy_ula_nat64_and_cgnat_prefixes_from_initial_host_only() {
        let cases = [
            ("fc00::10", "fc00:3fff::20", "fc00:4000::1"),
            (
                "fdfe:dcba:9876::10",
                "fdfe:dcba:9876::99",
                "fdfe:dcba:9877::1",
            ),
            ("64:ff9b:1::10", "64:ff9b:1:2::20", "64:ff9b:2::1"),
            ("100.64.0.10", "100.127.255.20", "10.0.0.1"),
            ("10.8.0.10", "10.8.255.20", "10.9.0.1"),
        ];
        for (initial, same_prefix, other_prefix) in cases {
            let dns = PublicDns::for_host(Some("live.site.invalid"));
            assert_eq!(
                dns.filter_addrs("live.site.invalid", addrs(&[initial]).into_iter(), &[])
                    .unwrap()
                    .collect::<Vec<_>>(),
                addrs(&[initial]),
                "initial={initial}"
            );
            assert_eq!(
                dns.filter_addrs("edge.cdn.invalid", addrs(&[same_prefix]).into_iter(), &[])
                    .unwrap()
                    .collect::<Vec<_>>(),
                addrs(&[same_prefix]),
                "same_prefix={same_prefix}"
            );
            for rejected in [
                other_prefix,
                "127.0.0.1",
                "169.254.169.254",
                "192.168.1.1",
                "::1",
                "fe80::1",
            ] {
                assert_eq!(
                    dns.filter_addrs("edge.cdn.invalid", addrs(&[rejected]).into_iter(), &[])
                        .err(),
                    Some(NetError::rejected_address()),
                    "initial={initial} rejected={rejected}"
                );
            }
        }
    }

    #[test]
    fn initial_host_rejects_dangerous_ranges_and_does_not_learn_192_168() {
        let dns = PublicDns::for_host(Some("live.site.invalid"));
        for bad in [
            "127.0.0.1",
            "::1",
            "0.0.0.0",
            "169.254.169.254",
            "fe80::1",
            "224.0.0.1",
        ] {
            let err = dns
                .filter_addrs("live.site.invalid", addrs(&[bad]).into_iter(), &[])
                .err()
                .unwrap();
            assert_eq!(err, NetError::rejected_address(), "bad={bad}");
            assert_eq!(err.kind(), "invalid_input");
            assert_eq!(err.code(), None);
            assert_eq!(err.redirect_reason(), Some("redirect_domain"));
        }
        assert_eq!(
            dns.filter_addrs(
                "live.site.invalid",
                addrs(&["192.168.1.2"]).into_iter(),
                &[]
            )
            .unwrap()
            .collect::<Vec<_>>(),
            addrs(&["192.168.1.2"])
        );
        // 192.168.0.0/16 仅初始已校验站点域名可兜底，不得扩展到跨域跳转主机。
        assert_eq!(
            dns.filter_addrs("edge.cdn.invalid", addrs(&["192.168.1.3"]).into_iter(), &[])
                .err(),
            Some(NetError::rejected_address())
        );
    }
}
