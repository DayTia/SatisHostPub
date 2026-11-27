use super::{Instance, Processes};
#[cfg(not(windows))]
use anyhow::Result;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Protocol {
    Tcp,
    Udp,
}

impl std::fmt::Display for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Tcp => "TCP",
            Self::Udp => "UDP",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Binding {
    pub protocol: Protocol,
    pub address: IpAddr,
    pub port: u16,
    pub pid: u32,
}

impl Binding {
    pub fn covers(self, address: Ipv4Addr) -> bool {
        match self.address {
            IpAddr::V4(ip) => ip.is_unspecified() || ip == address,
            IpAddr::V6(ip) => ip.is_unspecified() || ip.to_ipv4_mapped() == Some(address),
        }
    }

    // An unspecified IPv6 listener might be IPv6-only. Use explicit IPv4
    // evidence for player address candidates and router forwarding.
    pub fn covers_ipv4(self, address: Ipv4Addr) -> bool {
        match self.address {
            IpAddr::V4(ip) => ip.is_unspecified() || ip == address,
            IpAddr::V6(ip) => ip.to_ipv4_mapped() == Some(address),
        }
    }

    pub fn local_only(self) -> bool {
        match self.address {
            IpAddr::V4(ip) => ip.is_loopback(),
            IpAddr::V6(ip) => {
                ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub instance: Instance,
    pub socket: SocketAddrV4,
}

pub fn select_managed(
    bindings: &[Binding],
    processes: &Processes,
    local: &[Ipv4Addr],
    configured: Option<Ipv4Addr>,
    port: u16,
) -> Option<Endpoint> {
    let known = |ip| ip == Ipv4Addr::LOCALHOST || local.contains(&ip);
    // An explicit address which is no longer assigned must not silently become
    // another management target. Wildcard uses loopback preferentially.
    let preferred = configured.unwrap_or(Ipv4Addr::LOCALHOST);
    if !known(preferred) {
        return None;
    }
    let verify = |ip| {
        let mut pids = bindings.iter().filter_map(|binding| {
            (binding.protocol == Protocol::Tcp && binding.port == port && binding.covers(ip))
                .then_some(binding.pid)
        });
        let pid = pids.next()?;
        if pids.any(|candidate| candidate != pid) {
            return None;
        }
        processes
            .exact
            .iter()
            .find(|seen| seen.instance.pid == pid)
            .map(|seen| Endpoint {
                instance: seen.instance,
                socket: SocketAddrV4::new(ip, port),
            })
    };
    if let Some(endpoint) = verify(preferred) {
        return Some(endpoint);
    }
    // Some builds listen separately on loopback when given a non-loopback
    // game bind. Only accept it when that exact configured installation owns it.
    if configured.is_some() && preferred != Ipv4Addr::LOCALHOST {
        return verify(Ipv4Addr::LOCALHOST);
    }
    None
}

#[cfg(windows)]
#[path = "listeners/windows.rs"]
mod windows;
#[cfg(windows)]
pub use windows::{bindings, gateway_route, local_ipv4};

#[cfg(not(windows))]
pub fn bindings() -> Result<Vec<Binding>> {
    anyhow::bail!("Windows TCP listener verification is required")
}

#[cfg(not(windows))]
pub fn local_ipv4() -> Result<Vec<Ipv4Addr>> {
    anyhow::bail!("Windows IPv4 interface inspection is required")
}

#[cfg(not(windows))]
pub fn gateway_route(_preferred: Option<Ipv4Addr>) -> Result<(Ipv4Addr, Ipv4Addr)> {
    anyhow::bail!("Windows IPv4 route inspection is required")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Seen;

    fn tcp(address: Ipv4Addr, pid: u32) -> Binding {
        Binding {
            protocol: Protocol::Tcp,
            address: address.into(),
            port: 7777,
            pid,
        }
    }

    #[test]
    fn only_assigned_address_and_unique_exact_owner_can_be_used() {
        let lan = Ipv4Addr::new(192, 168, 1, 20);
        let wan = Ipv4Addr::new(203, 0, 113, 1);
        let i = Instance {
            pid: 10,
            started: 2,
        };
        let processes = Processes {
            exact: vec![Seen {
                instance: i,
                parent: None,
            }],
            inaccessible: false,
        };
        let select = |bindings: &[Binding], manual| {
            select_managed(bindings, &processes, &[lan], manual, 7777)
        };
        assert_eq!(
            select(&[tcp(lan, 10)], Some(lan)).unwrap().socket.ip(),
            &lan
        );
        assert!(select(&[tcp(wan, 10)], Some(wan)).is_none());
        assert!(select(&[tcp(lan, 11)], Some(lan)).is_none());
        assert!(select(&[tcp(lan, 10), tcp(Ipv4Addr::UNSPECIFIED, 11)], Some(lan)).is_none());
        assert_eq!(
            select(&[tcp(Ipv4Addr::UNSPECIFIED, 10)], None)
                .unwrap()
                .socket
                .ip(),
            &Ipv4Addr::LOCALHOST
        );
        assert_eq!(
            select(&[tcp(Ipv4Addr::LOCALHOST, 10)], Some(lan))
                .unwrap()
                .socket
                .ip(),
            &Ipv4Addr::LOCALHOST
        );
        assert!(select(&[tcp(lan, 10)], Some(Ipv4Addr::LOCALHOST)).is_none());
    }
}
